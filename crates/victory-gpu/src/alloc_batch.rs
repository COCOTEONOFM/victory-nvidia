//! New host textures made resident together (`VICTORY_ALLOC_BATCH=1`; off by
//! default).
//!
//! Why (plan `externos\cool_fox\planes\alloc-batch.md`, measured 2026-11-26):
//! with `VICTORY_TEXTURE_POOL=0` every new host copy of a texture the title
//! fills was a committed resource made not resident, then one blocking
//! `MakeResident` and one wait on a copy queue of its own (`host::mapped`),
//! on a thread that records the frame: 2,000 textures of about 18 KB took
//! 1,506 ms (about 4 ms each with the card nearly full, 0.16 ms with room);
//! in ten minutes of play 276,000 `MakeResident` calls took 90.8 s and
//! 191,000 waits 22.3 s. The cost is per object, not per byte.
//!
//! With the switch the texture pass (`draw.rs` `heap_textures`) looks at the
//! next slots due before it reaches them, works out the host texture each
//! will need as `resource::hosted` would make it (`resource::premake_plan`),
//! makes those textures, and makes them resident together: one
//! `MakeResident` for up to [`MAX_OBJECTS`] objects or [`MAX_BYTES`], then one
//! `host::mapped` for all of them. Only then are they put where
//! `resource::host_texture_as` takes them from ([`take`]) instead of making
//! one of its own. The rule of runs n08 and n11 (a slot never names memory
//! not resident and mapped yet: that faulted the card) holds by
//! construction: before its flush an object is in a local list of this
//! module alone, so no title texture holds it, no list records it, no slot
//! names it, no other thread can reach it. Nothing about how or when slots
//! are published changes. A guess that turns out wrong (the slot needs
//! another texture, or the pass stops before it) costs only the texture
//! made for it, let go unused after [`KEPT_MS`]; the slot then makes its own
//! texture as before.
//!
//! Not `ID3D12Device3::EnqueueMakeResident` with a wait on the GPU: the slots
//! of our view heaps are read by lists that already run, which no queue
//! wait orders, so the CPU must know the mapping is done before a slot names
//! the object, and would wait for it all the same (`host::mapped`). Nothing
//! here touches submission, so the relay (`VICTORY_RELAY=2`) is as before.
//!
//! If the one call fails (a full card), each object is made resident on its
//! own (`host::resident`, which also tells `residency` of an out-of-memory);
//! those that fail again are let go before anything sees them, and their
//! slots make their textures the old way, which refuses them as before.
//!
//! The switch also has staging buffers cut from the pool's blocks with
//! `VICTORY_TEXTURE_POOL=0` (`pool::staging`; the PC's memory, at most
//! eight blocks of 64 MiB kept): each had a buffer and a `MakeResident` of
//! its own. And with `VICTORY_ALLOC_BATCH_CATCHUP=bytes` the texture pass's
//! catch-up (`VICTORY_TEXTURE_CATCHUP`, a backlog of 1,024 slots or more)
//! triples its bytes but not its time.
//!
//! `VICTORY_ALLOC_BATCH=count`: nothing changes, the line ([`line`]) is
//! written: the same numbers without the switch, for an A/B.
//!
//! Off (unset or anything else): [`on`] and [`counting`] are false; every
//! caller asks them first and does what it did before.
#![cfg_attr(not(feature = "diagnostics"), allow(dead_code))]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// Objects made resident in one call at most.
pub(crate) const MAX_OBJECTS: usize = 64;
/// Bytes of them at most (a batch has at least one object).
pub(crate) const MAX_BYTES: u64 = 64 << 20;
/// How long a texture made ahead waits for the slot it was made for.
const KEPT_MS: u64 = 2000;
/// How many made ahead wait at most.
const KEPT_OBJECTS: usize = 2 * MAX_OBJECTS;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Off,
    Count,
    On,
}

fn mode_of(setting: Option<&str>) -> Mode {
    match setting.map(str::trim) {
        Some("1") => Mode::On,
        Some("count") => Mode::Count,
        _ => Mode::Off,
    }
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| mode_of(std::env::var("VICTORY_ALLOC_BATCH").ok().as_deref()))
}

/// `VICTORY_ALLOC_BATCH=1`.
pub(crate) fn on() -> bool {
    mode() == Mode::On
}

/// `VICTORY_ALLOC_BATCH=1` or `=count`: the counters count and [`line`] is
/// written.
pub(crate) fn counting() -> bool {
    mode() != Mode::Off
}

/// `VICTORY_ALLOC_BATCH_CATCHUP=bytes` with the switch on: the texture
/// pass's catch-up gives three times the bytes, not three times the time.
pub(crate) fn catchup_bytes() -> bool {
    static BYTES: OnceLock<bool> = OnceLock::new();
    on() && *BYTES.get_or_init(|| std::env::var("VICTORY_ALLOC_BATCH_CATCHUP").is_ok_and(|v| v.trim() == "bytes"))
}

/// What a host texture is made with: the host's description (its words),
/// the state it starts in and its clear value. One made ahead is taken
/// only for an identical key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Key {
    pub(crate) desc: [u64; 11],
    pub(crate) state: i32,
    pub(crate) clear: Option<[u32; 5]>,
}

/// Objects made and not resident yet, in this module's hands alone.
pub(crate) struct Batch<T> {
    items: Vec<(Key, T)>,
    bytes: u64,
}

impl<T> Batch<T> {
    pub(crate) fn new() -> Self {
        Batch { items: Vec::new(), bytes: 0 }
    }

    /// Whether one more of `bytes` goes in: the first always, then up to
    /// [`MAX_OBJECTS`] and [`MAX_BYTES`].
    pub(crate) fn fits(&self, bytes: u64) -> bool {
        self.items.is_empty() || (self.items.len() < MAX_OBJECTS && self.bytes.saturating_add(bytes) <= MAX_BYTES)
    }

    /// Adds one; returns whether the batch is full now (flush it).
    pub(crate) fn push(&mut self, key: Key, item: T, bytes: u64) -> bool {
        self.items.push((key, item));
        self.bytes = self.bytes.saturating_add(bytes);
        self.items.len() >= MAX_OBJECTS || self.bytes >= MAX_BYTES
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    /// The objects, for the diagnostics' check.
    pub(crate) fn objects(&self) -> impl Iterator<Item = &T> {
        self.items.iter().map(|(_, item)| item)
    }
}

/// Objects resident and mapped: only [`settle`] makes these, and only after
/// its wait returned.
pub(crate) struct Flushed<T>(Vec<(Key, T)>);

impl<T> Flushed<T> {
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

/// How a batch was settled.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Settled {
    /// The one call for all of them failed: each was asked on its own.
    pub(crate) fell_back: bool,
    /// Let go: not resident on their own either, or the wait failed.
    pub(crate) dropped: usize,
    /// Resident and mapped.
    pub(crate) ready: usize,
}

/// Makes `batch` resident: `all` once for all of them, or `one` for each if
/// that fails (those that fail again are let go); then `wait` once for their
/// mappings. Nothing comes out before `wait` returned well: if it fails,
/// nothing does.
pub(crate) fn settle<T, E>(
    batch: Batch<T>,
    all: impl FnOnce(&[&T]) -> Result<(), E>,
    mut one: impl FnMut(&T) -> Result<(), E>,
    wait: impl FnOnce() -> Result<(), E>,
) -> (Flushed<T>, Settled) {
    let mut settled = Settled::default();
    let mut items = batch.items;
    if items.is_empty() {
        return (Flushed(items), settled);
    }
    let whole = {
        let objects: Vec<&T> = items.iter().map(|(_, item)| item).collect();
        all(&objects).is_ok()
    };
    if !whole {
        settled.fell_back = true;
        let before = items.len();
        items.retain(|(_, item)| one(item).is_ok());
        settled.dropped = before - items.len();
    }
    if !items.is_empty() && wait().is_err() {
        settled.dropped += items.len();
        items.clear();
    }
    settled.ready = items.len();
    (Flushed(items), settled)
}

/// Objects resident and mapped, waiting to be taken ([`take`]), with when
/// they were made ready.
pub(crate) struct Ready<T> {
    items: VecDeque<(Key, T, u64)>,
}

impl<T> Ready<T> {
    pub(crate) const fn new() -> Self {
        Ready { items: VecDeque::new() }
    }

    pub(crate) fn add(&mut self, flushed: Flushed<T>, now: u64) {
        self.items.extend(flushed.0.into_iter().map(|(key, item)| (key, item, now)));
    }

    /// The oldest of `key`.
    pub(crate) fn take(&mut self, key: &Key) -> Option<T> {
        let at = self.items.iter().position(|(k, ..)| k == key)?;
        self.items.remove(at).map(|(_, item, _)| item)
    }

    /// How many of `key` wait.
    pub(crate) fn count(&self, key: &Key) -> usize {
        self.items.iter().filter(|(k, ..)| k == key).count()
    }

    /// Lets go of those that waited past [`KEPT_MS`] and of the oldest past
    /// [`KEPT_OBJECTS`]; returns them.
    pub(crate) fn expire(&mut self, now: u64) -> Vec<T> {
        let mut gone = Vec::new();
        while self
            .items
            .front()
            .is_some_and(|(_, _, at)| now.saturating_sub(*at) > KEPT_MS || self.items.len() > KEPT_OBJECTS)
        {
            if let Some((_, item, _)) = self.items.pop_front() {
                gone.push(item);
            }
        }
        gone
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }
}

/// What [`line`] tells: textures made by `resource::host_texture_as` (in
/// all, of them taken from those made ahead), microseconds it took them,
/// batches, objects in them, batches that fell back to one call each,
/// objects let go, microseconds of the batches in all, of their
/// `MakeResident`, of their waits, textures made ahead let go unused, and
/// slots that named an object before its batch was flushed (diagnostics;
/// must stay 0: since the start, never reset).
static COUNTS: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];
const MADE: usize = 0;
const TAKEN: usize = 1;
const MADE_US: usize = 2;
const BATCHES: usize = 3;
const OBJECTS: usize = 4;
const FELL_BACK: usize = 5;
const DROPPED: usize = 6;
const BATCH_US: usize = 7;
const RESIDENT_US: usize = 8;
const WAIT_US: usize = 9;
const UNUSED: usize = 10;
/// Slots named an object before its flush ([`check_named`]).
static EARLY: AtomicU64 = AtomicU64::new(0);

fn add(at: usize, n: u64) {
    COUNTS[at].fetch_add(n, Ordering::Relaxed);
}

/// `resource::host_texture_as` made a committed texture, beginning at
/// `started`; `taken`: one made ahead.
pub(crate) fn made_texture(started: std::time::Instant, taken: bool) {
    add(MADE, 1);
    if taken {
        add(TAKEN, 1);
    }
    add(MADE_US, started.elapsed().as_micros() as u64);
}

/// What the line counts by caller of `host::resident`, `host::resident_all`
/// and `host::mapped`: where, calls, microseconds (since the last line).
static SITES: Mutex<Vec<(&'static std::panic::Location<'static>, u64, u64)>> = Mutex::new(Vec::new());

/// A residency call or wait from `site` took `us` (with [`counting`]).
pub(crate) fn note_site(site: &'static std::panic::Location<'static>, us: u64) {
    if !counting() {
        return;
    }
    let mut sites = SITES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, calls, all)) = sites.iter_mut().find(|(s, ..)| s.file() == site.file() && s.line() == site.line()) {
        *calls += 1;
        *all += us;
    } else if sites.len() < 64 {
        sites.push((site, 1, us));
    }
}

#[cfg(windows)]
mod held {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::*;

    /// A texture made ahead: resident and mapped once in [`READY`].
    pub(crate) struct Texture(pub(crate) ID3D12Resource);
    // SAFETY: D3D12 objects are free-threaded; one owner at a time.
    unsafe impl Send for Texture {}

    pub(crate) static READY: Mutex<Ready<Texture>> = Mutex::new(Ready::new());

    /// Objects of a batch not flushed yet (diagnostics: [`check_named`]).
    #[cfg(feature = "diagnostics")]
    pub(crate) static UNFLUSHED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    #[cfg(feature = "diagnostics")]
    pub(crate) static ANY_UNFLUSHED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
}

/// A host texture as `resource::host_texture_as` would make it (a
/// committed one in the card's memory, made not resident).
#[cfg(windows)]
pub(crate) struct Plan {
    pub(crate) key: Key,
    pub(crate) desc: crate::resource::ResourceDesc,
    pub(crate) state: i32,
    pub(crate) clear: Option<[u32; 5]>,
    /// About what it takes of the card (the console's layout).
    pub(crate) bytes: u64,
}

/// A texture made ahead with `key`, resident and mapped; `None` with the
/// switch off or none waiting.
#[cfg(windows)]
pub(crate) fn take(key: &Key) -> Option<windows::Win32::Graphics::Direct3D12::ID3D12Resource> {
    if !on() {
        return None;
    }
    held::READY.lock().unwrap_or_else(|e| e.into_inner()).take(key).map(|t| t.0)
}

/// Makes the textures of `plans` and makes them resident together, in
/// batches ([`Batch`], [`settle`]); then they wait for `host_texture_as`
/// ([`take`]). With the switch off, with the texture pool (its textures are
/// cut from blocks made resident once) or without waits for residency
/// (`VICTORY_WAIT_RESIDENT=0`): nothing.
#[cfg(windows)]
pub(crate) fn premake(plans: Vec<Plan>) {
    use windows::Win32::Graphics::Direct3D12::*;
    if !on() || plans.is_empty() || crate::pool::on() || !crate::host::wait_resident() {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    let device = &host.device;
    let started = std::time::Instant::now();
    let unused = held::READY.lock().unwrap_or_else(|e| e.into_inner()).expire(crate::host::now_ms());
    add(UNUSED, unused.len() as u64);
    drop(unused);
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut batch = Batch::new();
    // What this call asks for of each key (those waiting already count).
    let mut asked: Vec<(Key, usize)> = Vec::new();
    for plan in plans {
        let wanted = match asked.iter_mut().find(|(k, _)| *k == plan.key) {
            Some((_, n)) => {
                *n += 1;
                *n
            }
            None => {
                asked.push((plan.key, 1));
                1
            }
        };
        if held::READY.lock().unwrap_or_else(|e| e.into_inner()).count(&plan.key) >= wanted {
            continue;
        }
        if !batch.fits(plan.bytes) {
            flush(device, std::mem::replace(&mut batch, Batch::new()));
        }
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: the description has the host layout (as in
        // `resource::host_texture_as`, which worked it out); the out pointer
        // is ours.
        let made = unsafe {
            device.CreateCommittedResource(
                &heap,
                crate::host::not_resident(),
                (&raw const plan.desc).cast(),
                D3D12_RESOURCE_STATES(plan.state),
                plan.clear.as_ref().map(|v| std::ptr::from_ref(v).cast()),
                &mut texture,
            )
        };
        match (made, texture) {
            (Ok(()), Some(texture)) => {
                if batch.push(plan.key, held::Texture(texture), plan.bytes) {
                    flush(device, std::mem::replace(&mut batch, Batch::new()));
                }
            }
            (Err(e), _) => {
                // As `host_texture_as` would: the rest are made there, and
                // refused there as before.
                crate::residency::allocation_error(&e);
                break;
            }
            _ => break,
        }
    }
    flush(device, batch);
    add(BATCH_US, started.elapsed().as_micros() as u64);
}

/// One `MakeResident` for all of `batch` (each on its own if that fails),
/// one wait for the mappings, then they wait in [`held::READY`].
#[cfg(windows)]
fn flush(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device, batch: Batch<held::Texture>) {
    use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
    if batch.len() == 0 {
        return;
    }
    #[cfg(feature = "diagnostics")]
    let raws: Vec<usize> = {
        use windows::core::Interface;
        let raws: Vec<usize> = batch.objects().map(|t| t.0.as_raw() as usize).collect();
        held::UNFLUSHED.lock().unwrap_or_else(|e| e.into_inner()).extend(&raws);
        held::ANY_UNFLUSHED.fetch_add(raws.len(), Ordering::AcqRel);
        raws
    };
    add(BATCHES, 1);
    add(OBJECTS, batch.len() as u64);
    let resident_us = std::cell::Cell::new(0u64);
    let mut wait_us = 0;
    let (flushed, settled) = settle(
        batch,
        |all| {
            let at = std::time::Instant::now();
            let objects: Vec<&ID3D12Resource> = all.iter().map(|t| &t.0).collect();
            let made = crate::host::resident_all(device, &objects);
            resident_us.set(resident_us.get() + at.elapsed().as_micros() as u64);
            made
        },
        |one| {
            let at = std::time::Instant::now();
            let made = crate::host::resident(device, &one.0);
            resident_us.set(resident_us.get() + at.elapsed().as_micros() as u64);
            made
        },
        || {
            let at = std::time::Instant::now();
            let made = crate::host::mapped(device);
            wait_us += at.elapsed().as_micros() as u64;
            made
        },
    );
    #[cfg(feature = "diagnostics")]
    {
        let mut unflushed = held::UNFLUSHED.lock().unwrap_or_else(|e| e.into_inner());
        unflushed.retain(|raw| !raws.contains(raw));
        held::ANY_UNFLUSHED.fetch_sub(raws.len(), Ordering::AcqRel);
    }
    add(RESIDENT_US, resident_us.get());
    add(WAIT_US, wait_us);
    if settled.fell_back {
        add(FELL_BACK, 1);
        static SAID: AtomicU64 = AtomicU64::new(0);
        let n = SAID.fetch_add(1, Ordering::Relaxed);
        if n < 20 || n.is_multiple_of(500) {
            tracing::warn!(
                dropped = settled.dropped,
                ready = settled.ready,
                times = n + 1,
                "new textures made resident together (VICTORY_ALLOC_BATCH=1): the one call failed, each was asked on its own; those refused again are let go before anything names them"
            );
        }
    }
    add(DROPPED, settled.dropped as u64);
    held::READY.lock().unwrap_or_else(|e| e.into_inner()).add(flushed, crate::host::now_ms());
}

/// Diagnostics: a slot is about to name `texture`. Counts it (and says so)
/// if `texture` is in a batch not flushed yet: the rule of runs n08 and n11
/// broken. Never so by construction ([`premake`]); this checks it.
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) fn check_named(texture: &windows::Win32::Graphics::Direct3D12::ID3D12Resource) {
    use windows::core::Interface;
    if held::ANY_UNFLUSHED.load(Ordering::Acquire) == 0 {
        return;
    }
    let raw = texture.as_raw() as usize;
    if held::UNFLUSHED.lock().unwrap_or_else(|e| e.into_inner()).contains(&raw) {
        let n = EARLY.fetch_add(1, Ordering::Relaxed) + 1;
        tracing::error!(
            texture = format_args!("{raw:#x}"),
            times = n,
            "a slot names a new texture before its memory was made resident and mapped (VICTORY_ALLOC_BATCH=1): must never happen"
        );
    }
}

/// The line, every frame line (with [`counting`]): per frame over the
/// `frames` since the last one.
#[cfg(windows)]
pub(crate) fn line(frames: f64) {
    if !counting() {
        return;
    }
    static LAST: Mutex<[u64; 4]> = Mutex::new([0; 4]);
    let frames = frames.max(1.0);
    let [made, taken, made_us, batches, objects, fell_back, dropped, batch_us, resident_us, wait_us, unused] =
        COUNTS.each_ref().map(|c| c.swap(0, Ordering::Relaxed));
    let waits = crate::host::residency_waits();
    let [resident_calls, resident_all_us, mapped_calls, mapped_all_us] = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let delta = [0, 1, 2, 3].map(|i| waits[i].saturating_sub(last[i]));
        *last = waits;
        delta
    };
    let waiting = held::READY.lock().unwrap_or_else(|e| e.into_inner()).len();
    let per = |n: u64| n as f64 / frames;
    let ms = |us: u64| us as f64 / 1e3 / frames;
    // The new textures' own time and that of the batches they came from
    // (those let go unused too), over the textures.
    let each = (made_us + batch_us) as f64 / 1e3 / made.max(1) as f64;
    let mut sites = std::mem::take(&mut *SITES.lock().unwrap_or_else(|e| e.into_inner()));
    sites.sort_by(|a, b| b.2.cmp(&a.2));
    let by_site: Vec<String> = sites
        .iter()
        .take(8)
        .map(|(site, calls, us)| {
            let file = site.file().rsplit(['/', '\\']).next().unwrap_or(site.file());
            format!("{file}:{} {:.1}x {:.2} ms", site.line(), per(*calls), ms(*us))
        })
        .collect();
    tracing::info!(
        "new textures per frame (VICTORY_ALLOC_BATCH={}): {:.1} made, {each:.3} ms each ({:.2} ms making them, {:.2} ms in \
         batches), {:.1} taken from those made ahead; {:.2} batches of {:.1} objects ({:.2} ms MakeResident, {:.2} ms waiting \
         for the mappings), {fell_back} fell back to one call each, {dropped} objects let go, {unused} made ahead let go unused, \
         {waiting} waiting; all residency calls: MakeResident {:.1}x {:.2} ms, mapped {:.1}x {:.2} ms; slots that named an object \
         before its flush since the start: {} (must be 0); staging from blocks without the texture pool: {}; catch-up by bytes \
         alone: {}; by caller: {}",
        if on() { "1" } else { "count: as before" },
        per(made),
        ms(made_us),
        ms(batch_us),
        per(taken),
        per(batches),
        objects as f64 / batches.max(1) as f64,
        ms(resident_us),
        ms(wait_us),
        per(resident_calls),
        ms(resident_all_us),
        per(mapped_calls),
        ms(mapped_all_us),
        EARLY.load(Ordering::Relaxed),
        if on() && !crate::pool::on() { "yes" } else { "no" },
        if catchup_bytes() { "yes" } else { "no" },
        by_site.join(", ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u64) -> Key {
        Key { desc: [n; 11], state: 0, clear: None }
    }

    #[test]
    fn the_switch_reads_one_and_count_alone() {
        assert_eq!(mode_of(None), Mode::Off);
        assert_eq!(mode_of(Some("0")), Mode::Off);
        assert_eq!(mode_of(Some("yes")), Mode::Off);
        assert_eq!(mode_of(Some("1")), Mode::On);
        assert_eq!(mode_of(Some(" 1 ")), Mode::On);
        assert_eq!(mode_of(Some("count")), Mode::Count);
    }

    #[test]
    fn a_batch_is_full_at_sixty_four_objects_or_its_bytes() {
        let mut batch = Batch::new();
        for n in 0..MAX_OBJECTS - 1 {
            assert!(batch.fits(1));
            assert!(!batch.push(key(n as u64), n, 1), "not full at {}", n + 1);
        }
        assert!(batch.fits(1));
        assert!(batch.push(key(99), 99, 1), "full at {MAX_OBJECTS}");
        assert!(!batch.fits(1));
        // By bytes: the first always goes in, however large.
        let mut batch = Batch::new();
        assert!(batch.fits(MAX_BYTES * 4));
        assert!(batch.push(key(0), 0, MAX_BYTES * 4));
        let mut batch = Batch::new();
        assert!(!batch.push(key(0), 0, MAX_BYTES / 2));
        assert!(batch.fits(MAX_BYTES / 2));
        assert!(!batch.fits(MAX_BYTES / 2 + 1));
        assert!(batch.push(key(1), 1, MAX_BYTES / 2));
    }

    #[test]
    fn one_call_and_one_wait_for_a_batch() {
        let mut batch = Batch::new();
        for n in 0..10 {
            batch.push(key(n), n, 1);
        }
        let mut calls = Vec::new();
        let (flushed, settled) = settle(
            batch,
            |all: &[&u64]| {
                calls.push(format!("all {}", all.len()));
                Ok::<(), ()>(())
            },
            |_| panic!("no fallback"),
            || Ok(()),
        );
        assert_eq!(calls, ["all 10"]);
        assert_eq!(settled, Settled { fell_back: false, dropped: 0, ready: 10 });
        assert_eq!(flushed.len(), 10);
    }

    #[test]
    fn a_failed_batch_falls_back_to_each_and_lets_go_of_the_refused() {
        let mut batch = Batch::new();
        for n in 0..6u64 {
            batch.push(key(n), n, 1);
        }
        let mut asked = Vec::new();
        let mut waits = 0;
        let (flushed, settled) = settle(
            batch,
            |_| Err(()),
            |&n: &u64| {
                asked.push(n);
                if n % 2 == 0 { Ok(()) } else { Err(()) }
            },
            || {
                waits += 1;
                Ok(())
            },
        );
        assert_eq!(asked, [0, 1, 2, 3, 4, 5]);
        assert_eq!(waits, 1, "one wait after the fallback too");
        assert_eq!(settled, Settled { fell_back: true, dropped: 3, ready: 3 });
        let mut ready = Ready::new();
        ready.add(flushed, 0);
        for n in [1, 3, 5] {
            assert_eq!(ready.take(&key(n)), None, "refused {n} is never handed out");
        }
        for n in [0, 2, 4] {
            assert_eq!(ready.take(&key(n)), Some(n));
        }
        // All refused: no wait, nothing out.
        let mut batch = Batch::new();
        batch.push(key(7), 7u64, 1);
        let (flushed, settled) = settle(batch, |_| Err(()), |_| Err(()), || panic!("nothing to wait for"));
        assert_eq!(settled, Settled { fell_back: true, dropped: 1, ready: 0 });
        assert_eq!(flushed.len(), 0);
    }

    #[test]
    fn nothing_is_handed_out_before_its_flush() {
        // The ready store is filled from a settled batch alone, and a
        // settled batch exists only once the wait for the mappings returned.
        let mut ready: Ready<u64> = Ready::new();
        let mut batch = Batch::new();
        batch.push(key(1), 1u64, 1);
        batch.push(key(2), 2u64, 1);
        // Made, not flushed: not to be had.
        assert_eq!(ready.take(&key(1)), None);
        let order = std::cell::RefCell::new(Vec::new());
        let (flushed, _) = settle(
            batch,
            |_| {
                order.borrow_mut().push("resident");
                Ok::<(), ()>(())
            },
            |_| Ok(()),
            || {
                order.borrow_mut().push("mapped");
                Ok(())
            },
        );
        assert_eq!(*order.borrow(), ["resident", "mapped"]);
        ready.add(flushed, 0);
        assert_eq!(ready.take(&key(1)), Some(1));
        // A failed wait: nothing out at all.
        let mut batch = Batch::new();
        batch.push(key(3), 3u64, 1);
        let (flushed, settled) = settle(batch, |_| Ok::<(), ()>(()), |_| Ok(()), || Err(()));
        assert_eq!(settled, Settled { fell_back: false, dropped: 1, ready: 0 });
        ready.add(flushed, 0);
        assert_eq!(ready.take(&key(3)), None);
    }

    #[test]
    fn made_ahead_are_taken_by_key_oldest_first_and_let_go_when_old() {
        let mut ready = Ready::new();
        let mut batch = Batch::new();
        batch.push(key(1), 10u64, 1);
        batch.push(key(1), 11u64, 1);
        batch.push(key(2), 20u64, 1);
        let (flushed, _) = settle(batch, |_| Ok::<(), ()>(()), |_| Ok(()), || Ok(()));
        ready.add(flushed, 1000);
        assert_eq!(ready.count(&key(1)), 2);
        assert_eq!(ready.take(&key(1)), Some(10));
        assert_eq!(ready.take(&Key { state: 1, ..key(2) }), None, "another state is another key");
        assert_eq!(ready.take(&Key { clear: Some([0; 5]), ..key(2) }), None, "and another clear value");
        assert!(ready.expire(1000 + KEPT_MS).is_empty());
        assert_eq!(ready.expire(1001 + KEPT_MS), vec![11, 20]);
        assert_eq!(ready.len(), 0);
        // Past the count kept, the oldest go.
        let mut batch = Batch::new();
        for n in 0..KEPT_OBJECTS as u64 + 3 {
            if batch.push(key(n), n, 0) {
                let (flushed, _) = settle(batch, |_| Ok::<(), ()>(()), |_| Ok(()), || Ok(()));
                ready.add(flushed, 5);
                batch = Batch::new();
            }
        }
        let (flushed, _) = settle(batch, |_| Ok::<(), ()>(()), |_| Ok(()), || Ok(()));
        ready.add(flushed, 5);
        assert_eq!(ready.expire(5), vec![0, 1, 2]);
        assert_eq!(ready.len(), KEPT_OBJECTS);
    }
}
