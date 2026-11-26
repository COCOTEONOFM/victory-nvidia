//! `VICTORY_WARM_PIPELINES=1`: compute pipelines the title has created and
//! no earlier run has used are made into the pipeline library in the
//! background, so that the first visit to a place loads them instead of
//! compiling them while a frame waits.
//!
//! What is known before a draw asks, and what of it the library lacks (run
//! 20261126-112252, ten minutes of play):
//! - The early list (`library`, 3,098 title pipelines used by earlier runs)
//!   was all in the library: 3,113 started at creation, every one loaded,
//!   none made. Nothing recorded was missing, and the run's 27 new ones
//!   were saved within 20 s of being made (8 saves).
//! - The 13 made on the spot in play were all new to every run: 3 compute
//!   (3,229, 3,164 and 326 ms: 85 % of the 7.9 s) and 10 graphics (1,131 ms
//!   together, 340 ms at most). Their shaders were translated at that
//!   moment (0.8 s for the biggest compute program), so the translations
//!   kept on disk could not have helped either: a shader is translated at
//!   its first use, and only the used ones are on disk.
//! - The title creates every pipeline while it loads (19,106 shader
//!   containers, kept in memory for the whole run). A compute pipeline's
//!   host pipeline follows from its one container (the translation and our
//!   root signature from it): known in full at creation. A graphics one also
//!   needs its state, and the title creates some 84,000 of them; of the ten
//!   above only six had shaders translated before (33 ms of the 1,131), and
//!   making all of them in the run ended it inside the driver's compiler
//!   (`VICTORY_EARLY_ALL=1`). So only compute pipelines are warmed.
//!
//! How, so that the title's own work does not suffer:
//! - `VICTORY_WARM_THREADS` threads (2) at the lowest priority, as the
//!   pipeline workers. Each pipeline is translated from a copy of its
//!   container (the translation goes into the shader cache on disk and is
//!   let go, where the title's own is kept for the run: some 56 KB each),
//!   made, stored in the library and let go at once.
//! - They wait while any pipeline the title wants is being made (loading,
//!   a first visit), while the title creates pipelines quickly (loading),
//!   and while less than `VICTORY_WARM_MIN_FREE_MB` (3,072) of memory is
//!   free; and stop once `VICTORY_WARM_MB` (256) of pipelines are stored in
//!   this run (the library holds what is stored in its own memory until the
//!   run ends) or the library would pass `VICTORY_WARM_LIBRARY_MB` (1,024).
//!   The next run goes on from there.
//! - The biggest containers go first: the longest compiles.
//! - The library is saved by its own rules (whole, renamed over the mapped
//!   file with its handle open), at most every two minutes while warming,
//!   and within about 20 s of anything being stored when no pipeline is
//!   being made ([`tick`]); a save used to wait for the next pipeline made.
//! - Those warmed are listed beside the library (`library-warmed.txt`, with
//!   the translator and driver they are for), so the next run skips them
//!   without loading them; the first few listed are loaded anyway, and if
//!   one is not in the library the list is not trusted for the run.
//! - A pipeline being made is named in a file of its thread first: one the
//!   process died making is never warmed again (`library-warm-bad.txt`).
//! - The check: a pipeline the warm-up stored that a draw later makes
//!   instead of loading is counted (`warmed but not loaded`, must be 0).

use std::cmp::Ordering as Order;
use std::collections::{BinaryHeap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::host::HostPipeline;
use super::library;
use super::make::Pending;

/// Title pipeline keys warmed into the library, after the fingerprint line.
pub(super) const DONE_FILE: &str = "library-warmed.txt";
/// Keys the process died while making: never warmed again.
const BAD_FILE: &str = "library-warm-bad.txt";
/// `library-warm-trying-<thread>.txt`: what that thread is making now.
const TRYING: &str = "library-warm-trying-";
/// Listed keys loaded anyway before the list is trusted.
const CHECKS: u32 = 4;

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("VICTORY_WARM_PIPELINES").is_some_and(|v| v == "1");
        if on {
            tracing::info!(
                threads = threads(),
                run_mb = run_cap() >> 20,
                library_mb = library_cap() >> 20,
                min_free_mb = min_free() >> 20,
                "pipeline warm-up on (VICTORY_WARM_PIPELINES=1): compute pipelines no run used yet are made into the library in the background"
            );
        }
        on
    })
}

fn number(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

fn threads() -> usize {
    number("VICTORY_WARM_THREADS", 2).clamp(1, 8) as usize
}

fn run_cap() -> u64 {
    number("VICTORY_WARM_MB", 256) << 20
}

fn library_cap() -> u64 {
    number("VICTORY_WARM_LIBRARY_MB", 1024) << 20
}

fn min_free() -> u64 {
    number("VICTORY_WARM_MIN_FREE_MB", 3072) << 20
}

/// Pipelines waiting to be warmed, the biggest container first, each key
/// once.
struct Queue<T> {
    heap: BinaryHeap<Item<T>>,
    seen: HashSet<String>,
    next: u64,
}

struct Item<T> {
    size: usize,
    seq: u64,
    what: T,
}

impl<T> PartialEq for Item<T> {
    fn eq(&self, other: &Self) -> bool {
        (self.size, self.seq) == (other.size, other.seq)
    }
}
impl<T> Eq for Item<T> {}
impl<T> PartialOrd for Item<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Order> {
        Some(self.cmp(other))
    }
}
impl<T> Ord for Item<T> {
    /// Bigger first; of the same size, the one offered first.
    fn cmp(&self, other: &Self) -> Order {
        self.size.cmp(&other.size).then(other.seq.cmp(&self.seq))
    }
}

impl<T> Queue<T> {
    fn new() -> Self {
        Queue { heap: BinaryHeap::new(), seen: HashSet::new(), next: 0 }
    }

    /// Whether `key` is new (and queued).
    fn push(&mut self, key: &str, size: usize, what: T) -> bool {
        if self.seen.contains(key) {
            return false;
        }
        self.seen.insert(key.to_owned());
        self.next += 1;
        self.heap.push(Item { size, seq: self.next, what });
        true
    }

    fn pop(&mut self) -> Option<T> {
        self.heap.pop().map(|i| i.what)
    }

    fn len(&self) -> usize {
        self.heap.len()
    }
}

static QUEUE: Mutex<Option<Queue<Arc<Pending>>>> = Mutex::new(None);

fn queue() -> std::sync::MutexGuard<'static, Option<Queue<Arc<Pending>>>> {
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    queue.get_or_insert_with(Queue::new);
    queue
}
static AVAILABLE: Condvar = Condvar::new();
/// No more warming in this run (a limit reached, the run ending).
static STOPPED: AtomicBool = AtomicBool::new(false);
/// The title's pipelines created so far (for telling that it is loading).
static CREATED: AtomicU64 = AtomicU64::new(0);

/// Counted by the warm-up: milliseconds making, pipelines skipped as listed
/// by an earlier run, made by the title before the warm-up got to them, not
/// made (no translation, refused), kept out after a crash; milliseconds
/// waited for the title.
static MS: AtomicU64 = AtomicU64::new(0);
static KNOWN: AtomicU64 = AtomicU64::new(0);
static BY_TITLE: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static BAD: AtomicU64 = AtomicU64::new(0);
static PAUSED_MS: AtomicU64 = AtomicU64::new(0);

/// At the title's creation of a pipeline that no earlier run used: a
/// compute one is queued.
pub(super) fn offer(p: &Arc<Pending>) {
    if !on() || STOPPED.load(Ordering::Relaxed) {
        return;
    }
    CREATED.fetch_add(1, Ordering::Relaxed);
    let [shader] = p.shaders() else { return };
    if shader.stage != "compute" || p.graphics.is_some() {
        return;
    }
    let new = queue().as_mut().is_some_and(|q| q.push(p.key(), shader.container.len(), p.clone()));
    if new {
        start();
        AVAILABLE.notify_one();
    }
}

/// Starts the threads on first use.
fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        for n in 0..threads() {
            let spawned = std::thread::Builder::new()
                .name(format!("victory-warm-{n}"))
                .spawn(move || work(n));
            if let Err(e) = spawned {
                tracing::warn!(error = %e, "no pipeline warm-up thread");
            }
        }
    });
}

/// The lists beside the library: what was warmed (by an earlier run, if
/// for this translator and driver, and in this run) and what is kept out.
struct Lists {
    dir: Option<PathBuf>,
    fingerprint: String,
    earlier: HashSet<String>,
    now: HashSet<String>,
    bad: HashSet<String>,
    /// Whether `earlier` is believed, and how many of it are still to be
    /// loaded anyway ([`CHECKS`]).
    trusted: bool,
    checks: u32,
}

static LISTS: Mutex<Option<Lists>> = Mutex::new(None);
/// The list of those warmed changed since it was last written.
static CHANGED: AtomicBool = AtomicBool::new(false);

fn lists() -> std::sync::MutexGuard<'static, Option<Lists>> {
    let mut lists = LISTS.lock().unwrap_or_else(|e| e.into_inner());
    if lists.is_none() {
        let dir = library::folder();
        let fingerprint = super::known::fingerprint();
        let mut bad = HashSet::new();
        let mut earlier = HashSet::new();
        if let Some(dir) = &dir {
            bad = read_bad(dir);
            BAD.store(bad.len() as u64, Ordering::Relaxed);
            // A library that began empty holds none of what was listed.
            if !library::fresh() {
                earlier = read_done(&std::fs::read_to_string(dir.join(DONE_FILE)).unwrap_or_default(), &fingerprint);
            }
        }
        tracing::info!(
            listed = earlier.len(),
            kept_out = bad.len(),
            "pipeline warm-up: compute pipelines warmed by earlier runs, and kept out after a crash"
        );
        *lists = Some(Lists { dir, fingerprint, earlier, now: HashSet::new(), bad, trusted: true, checks: CHECKS });
    }
    lists
}

/// The keys of a list of those warmed, if it is for `fingerprint`.
fn read_done(text: &str, fingerprint: &str) -> HashSet<String> {
    let mut lines = text.lines();
    if lines.next() != Some(fingerprint) {
        return HashSet::new();
    }
    lines.filter(|l| !l.is_empty()).map(str::to_owned).collect()
}

/// The keys kept out, with those a thread was making when the process
/// ended (its file still names one) added to them.
fn read_bad(dir: &Path) -> HashSet<String> {
    let path = dir.join(BAD_FILE);
    let mut bad: HashSet<String> = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split(' ').next())
        .filter(|k| !k.is_empty())
        .map(str::to_owned)
        .collect();
    let mut died = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(TRYING) {
            continue;
        }
        let key = std::fs::read_to_string(entry.path()).unwrap_or_default().trim().to_owned();
        let _ = std::fs::remove_file(entry.path());
        if !key.is_empty() && bad.insert(key.clone()) {
            died.push(key);
        }
    }
    if !died.is_empty() {
        tracing::warn!(
            keys = ?died,
            "pipeline warm-up: the last run ended while these were being made; they are not warmed again ({BAD_FILE})"
        );
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            for key in &died {
                let _ = writeln!(f, "{key} the run ended while it was being made");
            }
        }
    }
    bad
}

/// Whether the list of those warmed waits to be written.
pub(super) fn changed() -> bool {
    CHANGED.load(Ordering::Relaxed)
}

/// The list of those warmed, to be written with the library (taken while
/// no pipeline is being stored): `None` when nothing changed.
pub(super) fn listed() -> Option<String> {
    if !CHANGED.swap(false, Ordering::Relaxed) {
        return None;
    }
    let lists = LISTS.lock().unwrap_or_else(|e| e.into_inner());
    let lists = lists.as_ref()?;
    let mut keys: Vec<&String> = lists.now.iter().collect();
    if lists.trusted {
        keys.extend(lists.earlier.difference(&lists.now));
    }
    keys.sort();
    let mut text = lists.fingerprint.clone();
    for key in keys {
        text.push('\n');
        text.push_str(key);
    }
    Some(text)
}

/// The list taken by [`listed`] was not written: it is written next time.
pub(super) fn not_written() {
    CHANGED.store(true, Ordering::Relaxed);
}

/// The run ends: nothing more is warmed, and a pipeline being made now is
/// not one the process died making.
pub(super) fn at_exit() {
    if !on() {
        return;
    }
    STOPPED.store(true, Ordering::Relaxed);
    AVAILABLE.notify_all();
    if let Some(dir) = library::folder() {
        for n in 0..threads() {
            let _ = std::fs::remove_file(trying(&dir, n));
        }
    }
}

fn trying(dir: &Path, n: usize) -> PathBuf {
    dir.join(format!("{TRYING}{n}.txt"))
}

/// Once a second (the host's sweep): saves what was stored if no save came
/// within 20 s and no pipeline is being made, on a thread of its own.
pub(crate) fn tick() {
    static SAVING: AtomicBool = AtomicBool::new(false);
    if !on()
        || super::make::waiting() > 0
        || !library::unsaved_for(Duration::from_secs(20))
        || SAVING.swap(true, Ordering::Relaxed)
    {
        return;
    }
    let spawned = std::thread::Builder::new().name("victory-library-save".into()).spawn(|| {
        library::save(false);
        SAVING.store(false, Ordering::Relaxed);
    });
    if spawned.is_err() {
        SAVING.store(false, Ordering::Relaxed);
    }
}

/// The counters, logged at each save and when the warm-up runs out of work
/// or stops.
pub(super) fn summary(why: &str) {
    if !on() {
        return;
    }
    let get = |c: &AtomicU64| c.load(Ordering::Relaxed);
    let waiting = queue().as_ref().map_or(0, Queue::len);
    tracing::info!(
        made = get(&library::WARM_MADE),
        made_ms = get(&MS),
        stored_mb = get(&library::WARM_BYTES) as f64 / (1 << 20) as f64,
        present = get(&library::WARM_PRESENT),
        skipped_listed = get(&KNOWN),
        taken_by_the_title_first = get(&BY_TITLE),
        not_made = get(&FAILED),
        kept_out = get(&BAD),
        waiting,
        paused_ms = get(&PAUSED_MS),
        in_play_made_on_the_spot = get(&library::ASKED_MADE),
        in_play_made_ms = get(&library::ASKED_MADE_MS),
        in_play_loaded = get(&library::ASKED_LOADED),
        warmed_but_not_loaded = get(&library::WARM_MISSED),
        library_saves = get(&library::SAVES),
        "pipeline warm-up ({why})"
    );
}

/// Why warming must wait now, if it must: the title wants pipelines made
/// (or did within two seconds), is creating them quickly (loading), or
/// memory is short.
fn busy(state: &mut (Instant, u64, Instant)) -> Option<&'static str> {
    let (last_busy, created, counted_at) = state;
    let now = Instant::now();
    let mut why = None;
    if super::make::waiting() > 0 {
        *last_busy = now;
        why = Some("pipelines the title wants are being made");
    }
    if now.duration_since(*counted_at) >= Duration::from_secs(1) {
        let total = CREATED.load(Ordering::Relaxed);
        if total - *created >= 50 {
            *last_busy = now;
            why = Some("the title is creating pipelines (loading)");
        }
        (*created, *counted_at) = (total, now);
    }
    if crate::host::available_physical_ram().is_some_and(|free| free < min_free()) {
        return Some("memory is short");
    }
    why.or_else(|| (now.duration_since(*last_busy) < Duration::from_secs(2)).then_some("the title was busy just now"))
}

fn work(n: usize) {
    // SAFETY: a plain call on our own thread.
    unsafe {
        use windows::Win32::System::Threading::*;
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
    }
    if !library::available() {
        tracing::warn!("pipeline warm-up: no pipeline library; nothing is warmed");
        STOPPED.store(true, Ordering::Relaxed);
        return;
    }
    drop(lists());
    let mut state = (Instant::now(), CREATED.load(Ordering::Relaxed), Instant::now());
    let mut said_paused = false;
    // What was done when the warm-up last ran out of work.
    static DRAINED_AT: AtomicU64 = AtomicU64::new(u64::MAX);
    loop {
        let p = {
            let mut queue = self::queue();
            loop {
                if STOPPED.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(p) = queue.as_mut().and_then(Queue::pop) {
                    break p;
                }
                queue = AVAILABLE.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        };
        let paused = Instant::now();
        while let Some(why) = busy(&mut state) {
            if !said_paused && n == 0 {
                said_paused = true;
                tracing::info!(why, "pipeline warm-up waits for the title (said once)");
            }
            if STOPPED.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        PAUSED_MS.fetch_add(paused.elapsed().as_millis() as u64, Ordering::Relaxed);
        let stored = library::WARM_BYTES.load(Ordering::Relaxed);
        if stored >= run_cap() || library::BLOB.load(Ordering::Relaxed) + stored >= library_cap() {
            if !STOPPED.swap(true, Ordering::Relaxed) {
                AVAILABLE.notify_all();
                library::save(false);
                summary("stopped at its limit for a run (VICTORY_WARM_MB, VICTORY_WARM_LIBRARY_MB); the next run goes on");
                // What is still queued is let go.
                *queue() = Some(Queue::new());
            }
            return;
        }
        let made_before = library::WARM_MADE.load(Ordering::Relaxed);
        warm(n, &p);
        drop(p);
        let empty = queue().as_ref().is_none_or(|q| q.len() == 0);
        if super::make::waiting() == 0 {
            if empty {
                library::save(false);
                let done = library::WARM_MADE.load(Ordering::Relaxed) + library::WARM_PRESENT.load(Ordering::Relaxed);
                if DRAINED_AT.swap(done, Ordering::Relaxed) != done {
                    summary("ran out of work");
                }
            } else if library::WARM_MADE.load(Ordering::Relaxed) > made_before {
                library::save_within(Duration::from_secs(120));
            }
        }
    }
}

/// Makes `p`'s host pipeline into the library and lets it go.
fn warm(n: usize, p: &Arc<Pending>) {
    let key = p.key().to_owned();
    if p.taken() {
        BY_TITLE.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let (dir, checking) = {
        let mut lists = lists();
        let Some(lists) = lists.as_mut() else { return };
        if lists.bad.contains(&key) || lists.now.contains(&key) {
            return;
        }
        let listed = lists.trusted && lists.earlier.contains(&key);
        if listed && lists.checks == 0 {
            KNOWN.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if listed {
            lists.checks -= 1;
        }
        (lists.dir.clone(), listed)
    };
    let [shader] = p.shaders() else { return };
    // The title's own translation if it has one; else a copy's, let go with
    // the pipeline.
    let shaders = match shader.translated.get() {
        Some(Some(_)) => vec![shader.clone()],
        Some(None) => {
            FAILED.fetch_add(1, Ordering::Relaxed);
            return;
        }
        None => vec![Arc::new(shader.detached())],
    };
    let journal = dir.as_ref().map(|d| trying(d, n));
    if let Some(path) = &journal {
        let _ = std::fs::write(path, &key);
    }
    let began = Instant::now();
    let made = {
        let _role = library::as_role(library::WARM);
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| HostPipeline::new(&shaders, None)))
    };
    let in_library = library::warm_in_library();
    // The host pipeline is let go here: the library keeps it.
    let made = made.map(|m| m.is_some());
    drop(shaders);
    MS.fetch_add(began.elapsed().as_millis() as u64, Ordering::Relaxed);
    if let Some(path) = &journal {
        let _ = std::fs::write(path, "");
    }
    let mut lists = lists();
    let Some(lists) = lists.as_mut() else { return };
    if checking && in_library != library::FOUND && made.as_ref().is_ok_and(|m| *m) {
        // Listed by an earlier run, yet not in the library: the list is
        // not believed for this run (what an earlier run listed is made
        // again; a host-pipeline change renames pipelines, for one).
        lists.trusted = false;
        tracing::warn!("pipeline warm-up: a pipeline an earlier run listed as warmed was not in the library; the list is not trusted for this run");
    }
    match made {
        Err(_) => {
            BAD.fetch_add(1, Ordering::Relaxed);
            lists.bad.insert(key.clone());
            if let Some(dir) = &dir {
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(BAD_FILE)) {
                    let _ = writeln!(f, "{key} panicked while being made");
                }
            }
        }
        Ok(false) => {
            FAILED.fetch_add(1, Ordering::Relaxed);
        }
        Ok(true) if in_library != 0 => {
            lists.now.insert(key);
            CHANGED.store(true, Ordering::Relaxed);
        }
        Ok(true) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_biggest_go_first_and_each_key_once() {
        let mut q = Queue::new();
        assert!(q.push("a", 10, 'a'));
        assert!(q.push("b", 30, 'b'));
        assert!(q.push("c", 20, 'c'));
        assert!(q.push("d", 30, 'd'));
        assert!(!q.push("b", 99, 'x'), "a key queued before");
        assert_eq!(q.len(), 4);
        let order: Vec<char> = std::iter::from_fn(|| q.pop()).collect();
        // Of the same size, the one offered first.
        assert_eq!(order, ['b', 'd', 'c', 'a']);
        assert!(!q.push("a", 1, 'a'), "nor after it was taken");
    }

    #[test]
    fn a_list_for_another_translator_or_driver_is_not_read() {
        let text = "abc\nkey1\n\nkey2\n";
        assert_eq!(read_done(text, "abc"), HashSet::from(["key1".to_owned(), "key2".to_owned()]));
        assert!(read_done(text, "abd").is_empty());
        assert!(read_done("", "abc").is_empty());
    }

    #[test]
    fn what_a_run_died_making_is_kept_out() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(BAD_FILE), "old panicked while being made\n").unwrap();
        std::fs::write(trying(dir.path(), 0), "died").unwrap();
        // A thread that had finished its pipeline.
        std::fs::write(trying(dir.path(), 1), "").unwrap();
        let bad = read_bad(dir.path());
        assert_eq!(bad, HashSet::from(["old".to_owned(), "died".to_owned()]));
        assert!(!trying(dir.path(), 0).exists() && !trying(dir.path(), 1).exists());
        // Written down for the runs after.
        assert_eq!(read_bad(dir.path()), bad);
    }
}
