//! Host pipelines are made by workers, not by the title thread that first
//! records a draw with them. Translating a shader and the host driver's
//! compile take from milliseconds to seconds each (structurisation of the
//! biggest compute programs ~0.4 s, some driver compiles 3.4 s), and
//! the title's first world frame wants over 1,200 new pipelines: made
//! on its recording threads, that frame took more than 30 s and the
//! title's GPU watchdog ended the run (decision 0007, "Pipelines made off
//! the title's threads").
//!
//! A first use queues the pipeline and waits for it within a budget per
//! frame, so the cheap ones (menus, one-off passes such as a colour-grading
//! bake) are there at once as before; past the budget a draw or dispatch
//! whose pipeline is not ready is dropped, as an untranslated one is.
//!
//! The default budget is half a second per title frame. A pass the title
//! runs only once and whose pipeline takes longer is lost. Passes over the
//! screen (no vertex input, no depth) have workers and a longer budget of
//! their own ([`screen_budget`]): the title fills its lighting tables with
//! such draws once, at the world's first frame, and behind a world's worth of
//! pipelines they were dropped; that run had no lamps and no diffuse light to
//! its end (run textures-d2, the first after a new translation; Belobug
//! 18e57db8 found the same).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::Shader;
use super::host::{GraphicsState, HostPipeline};

/// What a host pipeline is made from, and the host pipeline once made.
pub(crate) struct Pending {
    shaders: Vec<Arc<Shader>>,
    pub(crate) graphics: Option<Box<GraphicsState>>,
    queue_state: AtomicU8,
    /// Taken by a worker from [`Queue::slow`].
    was_slow: AtomicBool,
    made: OnceLock<Option<HostPipeline>>,
    /// What identifies it across runs (shader containers and state), and
    /// whether a draw or dispatch has requested it yet.
    key: String,
    used: AtomicBool,
    /// A pass over the screen ([`GraphicsState::screen_pass`]).
    screen: bool,
    /// One of the title's ray-tracing passes that `VICTORY_RT_SKIP` can
    /// leave out ([`RtPass`]), and its name in the container.
    rt: Option<(RtPass, Box<str>)>,
    /// Its last request was left out by `VICTORY_RT_SKIP` (diagnostics:
    /// the reason a dropped dispatch is counted under).
    left_out: AtomicBool,
}

/// `VICTORY_RT_SKIP`: ray-tracing passes left out while the title's rays
/// find no structures (`crate::pipeline::builder_runs` false).
///
/// Ported from codec-d/cool_fox f4b48ad (GPL-3.0), `pipeline/make.rs`
/// `left_out()`: there, with `VICTORY_BVH_BUILDER` unset, the pipelines
/// of `CS_RaytracingResolve_*` (unless `VICTORY_RT_RESOLVE=1`) and of
/// `CS_ScreenProbes_ActivateRays_*` (unless `VICTORY_ACTIVATE_RAYS=1`)
/// are never made and their dispatches are dropped, as an untranslated
/// one is: nothing is cleared in their place. Its reason was the cold
/// compiler queue (~1,000 resolve programs); its effect on the picture
/// was not measured there.
///
/// What the two programs write (translations 29be03ccaa4e353a,
/// `CS_RaytracingResolve_dcbebc34`, and 39f0e9aeb156a61c,
/// `CS_ScreenProbes_ActivateRays_d60186e6`, read with `dxc -dumpbin`):
/// - A resolve shades the hits of one material: a thread works only below
///   that material's count of hits, read from the binning before it; it
///   writes the hit's light into the rays' results (an RWTexture3D or an
///   RWTypedBuffer, at probe << 6 + ray), keeps the nearest per pixel with
///   an atomic minimum and appends a record with an atomic add. Left out,
///   it is as if no hit had that material: the atomics' targets keep what
///   the title reset them to, and a hit ray's result keeps what it held.
/// - ActivateRays is where the rays of the screen probes are traced, and
///   it is also what writes the "no ray" mark (0xffff) into every slot of
///   a probe it does not trace, each frame. Left out, the list of the
///   probes' rays is not written at all and the probes' temporal resolve
///   (`crate::ambient`'s `Role::Resolve`) reads what it held: data the
///   title did not initialise. So it is left out only on request
///   (`all`), as cool_fox does by default.
///
/// Values (unset, `0`, `off`: nothing left out, as before):
/// - `1`, `on`, `resolve`: the resolves.
/// - `all`, `cool`: the resolves and ActivateRays (cool_fox's default).
/// - `activate`: ActivateRays only (for A/B tests).
///
/// The programs the stand-in for the indirect light follows
/// (`crate::ambient`: the temporal resolve, the cache of the screen's
/// light, the air's lamps) are never left out.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RtPass {
    Resolve,
    ActivateRays,
}

impl RtPass {
    const fn name(self) -> &'static [u8] {
        match self {
            RtPass::Resolve => b"CS_RaytracingResolve",
            RtPass::ActivateRays => b"CS_ScreenProbes_ActivateRays",
        }
    }

    const fn bit(self) -> u8 {
        match self {
            RtPass::Resolve => 1,
            RtPass::ActivateRays => 2,
        }
    }
}

/// The ray-tracing pass a compute container is, and its full name
/// (`CS_RaytracingResolve_b1139868`).
fn rt_pass(stage: &str, container: &[u8]) -> Option<(RtPass, Box<str>)> {
    if stage != "compute" {
        return None;
    }
    [RtPass::Resolve, RtPass::ActivateRays].into_iter().find_map(|pass| {
        let name = pass.name();
        let at = container.windows(name.len()).position(|w| w == name)?;
        let full: String = container[at..]
            .iter()
            .take(96)
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
            .map(|&b| char::from(b))
            .collect();
        Some((pass, full.into_boxed_str()))
    })
}

/// Which passes `VICTORY_RT_SKIP=<value>` leaves out (bits of [`RtPass::bit`]).
fn parse_rt_skip(value: &str) -> u8 {
    let mut bits = 0;
    for token in value.split(',').map(|t| t.trim().to_ascii_lowercase()) {
        bits |= match token.as_str() {
            "1" | "on" | "resolve" => RtPass::Resolve.bit(),
            "activate" => RtPass::ActivateRays.bit(),
            "all" | "cool" => RtPass::Resolve.bit() | RtPass::ActivateRays.bit(),
            _ => 0,
        };
    }
    bits
}

fn rt_skip() -> u8 {
    static BITS: OnceLock<u8> = OnceLock::new();
    *BITS.get_or_init(|| {
        let value = std::env::var("VICTORY_RT_SKIP").unwrap_or_default();
        let bits = parse_rt_skip(&value);
        if bits & RtPass::Resolve.bit() != 0 {
            tracing::info!(
                value,
                "VICTORY_RT_SKIP: CS_RaytracingResolve dispatches are left out while the ray-tracing structure builder does not run"
            );
        }
        if bits & RtPass::ActivateRays.bit() != 0 {
            tracing::warn!(
                value,
                "VICTORY_RT_SKIP: CS_ScreenProbes_ActivateRays dispatches are left out while the ray-tracing structure builder does not run; the probes' list of rays is then not written (experiment only)"
            );
        }
        bits
    })
}

/// Whether the structure builder may run at all (`VICTORY_BVH_BUILDER=1`):
/// read at a pipeline's creation, where asking `builder_runs` would make
/// the builder's pipelines.
fn builder_allowed() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_BVH_BUILDER").is_some_and(|v| v == "1"))
}

/// Whether a request of a pipeline that is `rt` is left out, with the
/// passes `skip` leaves out; `builder_runs` asked only then.
fn rt_left_out(rt: Option<RtPass>, skip: u8, builder_runs: impl FnOnce() -> bool) -> bool {
    rt.is_some_and(|pass| skip & pass.bit() != 0) && !builder_runs()
}

/// Dispatches left out by `VICTORY_RT_SKIP`, by name, since the last line
/// (every ten seconds), and all of them.
type ByName = std::collections::HashMap<Box<str>, u64>;
static RT_SKIPPED: Mutex<Option<(Instant, ByName)>> = Mutex::new(None);
static RT_SKIPPED_ALL: AtomicU64 = AtomicU64::new(0);

fn note_rt_skip(name: &str) {
    let all = RT_SKIPPED_ALL.fetch_add(1, Ordering::Relaxed) + 1;
    let mut held = RT_SKIPPED.lock().unwrap_or_else(|e| e.into_inner());
    let (since, by_name) = held.get_or_insert_with(|| (Instant::now(), ByName::new()));
    *by_name.entry(name.into()).or_default() += 1;
    if since.elapsed() < Duration::from_secs(10) {
        return;
    }
    let mut named: Vec<(Box<str>, u64)> = std::mem::take(by_name).into_iter().collect();
    *since = Instant::now();
    drop(held);
    named.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let period: u64 = named.iter().map(|n| n.1).sum();
    let top: Vec<String> = named.iter().take(12).map(|(n, c)| format!("{n}={c}")).collect();
    tracing::info!(
        dispatches = period,
        programs = named.len(),
        all,
        top = %top.join(" "),
        "ray-tracing passes left out (VICTORY_RT_SKIP), in the last 10 s"
    );
}

// SAFETY: D3D12 objects are free-threaded; the graphics state (whose input
// elements point into its own names) is only read after creation.
unsafe impl Send for Pending {}
// SAFETY: as above.
unsafe impl Sync for Pending {}

impl Pending {
    pub(crate) fn new(shaders: Vec<Arc<Shader>>, graphics: Option<Box<GraphicsState>>) -> Pending {
        let mut key = blake3::Hasher::new();
        for s in &shaders {
            key.update(s.stage.as_bytes());
            key.update(s.hash.as_bytes());
        }
        key.update(graphics.as_ref().map(|g| g.describe()).unwrap_or_default().as_bytes());
        // Only looked for with `VICTORY_RT_SKIP` set (off: as before).
        let rt = if rt_skip() != 0 {
            match shaders.as_slice() {
                [s] => rt_pass(s.stage, &s.container),
                _ => None,
            }
        } else {
            None
        };
        Pending {
            screen: graphics.as_ref().is_some_and(|g| g.screen_pass()),
            rt,
            left_out: AtomicBool::new(false),
            shaders,
            graphics,
            queue_state: AtomicU8::new(NOT_QUEUED),
            was_slow: AtomicBool::new(false),
            made: OnceLock::new(),
            key: key.finalize().to_hex()[..32].to_owned(),
            used: AtomicBool::new(false),
        }
    }

    pub(super) fn key(&self) -> &str {
        &self.key
    }

    pub(super) fn shaders(&self) -> &[Arc<Shader>] {
        &self.shaders
    }

    /// Whether the workers have it (queued at creation or by a draw, or
    /// made).
    pub(super) fn taken(&self) -> bool {
        self.queue_state.load(Ordering::Relaxed) != NOT_QUEUED || self.made.get().is_some()
    }

    fn make(&self) {
        self.made.get_or_init(|| {
            // Counted as made "on the spot" when a draw or dispatch has
            // asked for it already (`library::ASKED_MADE`).
            let _role = super::library::as_role(if self.used.load(Ordering::Relaxed) {
                super::library::ASKED
            } else {
                super::library::OTHER
            });
            let began = Instant::now();
            let made = HostPipeline::new(&self.shaders, self.graphics.as_deref());
            super::library::note_time(&self.key, began.elapsed().as_millis() as u64);
            made
        });
        let (lock, done) = &DONE;
        let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
        done.notify_all();
    }
}

/// Why a pipeline has no host pipeline (diagnostics): its shaders that do
/// not translate, else "refused" or "being made"; `None` if it has one.
#[cfg(feature = "diagnostics")]
pub(crate) fn missing(p: &Pending) -> Option<String> {
    // One reason per pass, not per program: the frame report shows the
    // first 40 reasons, and there are hundreds of resolves (their names
    // are counted in `note_rt_skip`'s line).
    if let Some((pass, _)) = &p.rt
        && p.left_out.load(Ordering::Relaxed)
    {
        return Some(format!("left out without ray-tracing structures (VICTORY_RT_SKIP) {pass:?}"));
    }
    match p.made.get() {
        Some(Some(_)) => None,
        None => Some("being made".into()),
        Some(None) => {
            let failed: Vec<String> = p
                .shaders
                .iter()
                .filter(|s| matches!(s.translated.get(), Some(None)))
                .map(|s| format!("{} {}", s.stage, s.hash))
                .collect();
            Some(if failed.is_empty() {
                format!("refused {:?}", p.shaders)
            } else {
                failed.join(" + ")
            })
        }
    }
}

/// The hashes of the shaders `p` is made of.
pub(crate) fn hashes(p: &Pending) -> String {
    let hashes: Vec<&str> = p.shaders.iter().map(|s| s.hash.as_str()).collect();
    hashes.join("+")
}

/// Signalled whenever a worker has made a pipeline.
static DONE: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());

/// Waiting allowed per title frame, over all threads.
fn wait_budget() -> Duration {
    static BUDGET: OnceLock<Duration> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        let millis = std::env::var("VICTORY_PIPELINE_WAIT_MS")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(500);
        tracing::info!(millis, "host pipeline wait budget per frame");
        Duration::from_millis(millis)
    })
}

/// As [`wait_budget`], for passes over the screen (`VICTORY_SCREEN_WAIT_MS`,
/// 10 s; 0: like the others). Below the title's 30 s watchdog.
fn screen_budget() -> Duration {
    static BUDGET: OnceLock<Duration> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        let millis = std::env::var("VICTORY_SCREEN_WAIT_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(10_000);
        Duration::from_millis(millis)
    })
}

/// Whether passes over the screen go before the others.
fn screens_first() -> bool {
    !screen_budget().is_zero()
}

/// Pipelines queued and not made yet.
static WAITING: AtomicU64 = AtomicU64::new(0);

/// Pipelines queued and not made yet (for the frame line).
pub(crate) fn waiting() -> u64 {
    WAITING.load(Ordering::Relaxed)
}

/// The host pipeline if it is made (or is made within the frame's budget);
/// queues it on first use.
pub(crate) fn ready(p: &Arc<Pending>) -> Option<&HostPipeline> {
    // `VICTORY_RT_SKIP` (off: `rt` is never set): left out, neither made
    // nor noted for the next launch, as cool_fox f4b48ad does.
    if let Some((pass, name)) = &p.rt {
        let out = rt_left_out(Some(*pass), rt_skip(), crate::pipeline::builder_runs);
        p.left_out.store(out, Ordering::Relaxed);
        if out {
            note_rt_skip(name);
            return None;
        }
    }
    // A still-pending pipeline was requested by the title too. Prewarm it
    // on the next launch, even if this run never got to use it.
    if !p.used.load(Ordering::Relaxed) && !p.used.swap(true, Ordering::Relaxed) {
        super::library::note_used(&p.key);
    }
    if p.made.get().is_none() {
        start(p, REQUESTED);
        wait(p, crate::frame::current());
    }
    p.made.get()?.as_ref()
}

/// Makes `p` on this thread if it is not made yet (waiting for a worker
/// that is making it); whether it has a host pipeline.
pub(crate) fn now(p: &Arc<Pending>) -> bool {
    p.make();
    p.made.get().is_some_and(|made| made.is_some())
}

/// At the title's creation of a pipeline: starts it at once if an earlier
/// run drew with it (during loading, so the world's first frames find it).
pub(crate) fn early(p: &Arc<Pending>) {
    // `VICTORY_RT_SKIP` without the builder at all: never asked for, so
    // not made ahead either (cool_fox f4b48ad: they clogged the queue).
    if p.rt.as_ref().is_some_and(|(pass, _)| rt_left_out(Some(*pass), rt_skip(), builder_allowed)) {
        return;
    }
    if !p.shaders.is_empty() && super::library::wanted_early(&p.key) {
        super::library::EARLY.fetch_add(1, Ordering::Relaxed);
        start(p, EARLY);
    } else {
        // `VICTORY_WARM_PIPELINES=1`: one no earlier run used may be made
        // into the library in the background (off: nothing).
        super::warm::offer(p);
    }
}

/// Whether the frame's budget is one for all threads together: a thread
/// that waits takes what is left of it and gives back what it did not
/// use. Counted only when a wait had ended, the budget was one per thread:
/// each of the title's five recording threads began its first wait of a
/// frame with nothing counted yet and waited the whole half second, 2.5 s
/// of waiting in every frame in which pipelines were being made (runs
/// 34-49: "2504 ms waiting for pipelines" in each such frame).
/// On by default; `VICTORY_PIPELINE_WAIT_SHARED=0` counts as before.
fn shared_budget() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_PIPELINE_WAIT_SHARED").is_none_or(|v| v != "0"))
}

/// Waits for `p` while frame `frame` has budget left.
fn wait(p: &Pending, frame: u64) {
    let screen = p.screen && screens_first();
    let budget = if screen { screen_budget() } else { wait_budget() };
    if budget.is_zero() {
        return;
    }
    // The frame the budget belongs to, and what was waited of it (or is
    // taken by a thread waiting now); of the passes over the screen too.
    static SPENT: [Mutex<(u64, Duration)>; 2] = [const { Mutex::new((u64::MAX, Duration::ZERO)) }; 2];
    let spent_of = &SPENT[usize::from(screen)];
    let shared = shared_budget();
    let left = {
        let mut spent = spent_of.lock().unwrap_or_else(|e| e.into_inner());
        if spent.0 != frame {
            *spent = (frame, Duration::ZERO);
        }
        let left = budget.saturating_sub(spent.1);
        if shared {
            spent.1 += left;
        }
        left
    };
    if left.is_zero() {
        return;
    }
    let started = Instant::now();
    let (lock, done) = &DONE;
    let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
    while p.made.get().is_none() {
        let rest = left.saturating_sub(started.elapsed());
        if rest.is_zero() {
            break;
        }
        held = done.wait_timeout(held, rest).unwrap_or_else(|e| e.into_inner()).0;
    }
    drop(held);
    let waited = started.elapsed().min(left);
    if screen && waited > Duration::from_millis(500) {
        tracing::info!(
            ms = waited.as_millis() as u64,
            made = p.made.get().is_some(),
            shaders = ?p.shaders,
            "a pass over the screen was waited for (VICTORY_SCREEN_WAIT_MS=0: dropped past half a second a frame)"
        );
    }
    {
        let mut spent = spent_of.lock().unwrap_or_else(|e| e.into_inner());
        // A frame that began meanwhile has its own budget.
        if spent.0 == frame {
            if shared {
                spent.1 = spent.1.saturating_sub(left - waited);
            } else {
                spent.1 += waited;
            }
        }
    }
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(
        crate::copystat::C::PipelineWaitUs,
        started.elapsed().as_micros() as u64,
    );
}

const NOT_QUEUED: u8 = 0;
const EARLY: u8 = 1;
const REQUESTED: u8 = 2;
const MAKING: u8 = 3;

/// How many workers may make pipelines at once that are known to take long
/// and that no draw has asked for: a quarter of them. On a fresh cache (a
/// change of the translator or the driver) the early list begins with
/// programs that take tens of seconds each: all 16 workers were in them
/// through the whole of the title's loading, 97 pipelines made in 20 s, and
/// the first minute and a half of the world ran at 0.5 to 1.6 s a frame,
/// dropping up to 2,900 draws a frame (run shaders-1).
/// `VICTORY_PIPELINE_SLOW=0`: in the order the title creates them, as before.
fn slow_limit() -> usize {
    static LIMIT: OnceLock<usize> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        if std::env::var_os("VICTORY_PIPELINE_SLOW").is_some_and(|v| v == "0") {
            usize::MAX
        } else {
            (worker_count(None, std::thread::available_parallelism().map_or(2, |n| n.get())) / 4).max(1)
        }
    })
}

struct Queue {
    /// Requested passes over the screen: before all others, and the only ones
    /// [`SCREEN_WORKERS`] take.
    screen: VecDeque<Arc<Pending>>,
    early: VecDeque<Arc<Pending>>,
    /// Those of the early ones known to take long, and how many of them are
    /// being made ([`slow_limit`]).
    slow: VecDeque<Arc<Pending>>,
    slow_now: usize,
    requested: VecDeque<Arc<Pending>>,
}

impl Queue {
    const fn new() -> Self {
        Self {
            screen: VecDeque::new(),
            early: VecDeque::new(),
            slow: VecDeque::new(),
            slow_now: 0,
            requested: VecDeque::new(),
        }
    }

    /// Queues an unrequested pipeline or promotes one queued at creation.
    /// Returns whether it is new to the queue, or `None` if nothing changed.
    fn push(&mut self, p: &Arc<Pending>, priority: u8) -> Option<bool> {
        self.push_as(p, priority, slow_limit() != usize::MAX && super::library::slow(&p.key))
    }

    fn push_as(&mut self, p: &Arc<Pending>, priority: u8, slow: bool) -> Option<bool> {
        let prev = p.queue_state.load(Ordering::Relaxed);
        if prev >= priority {
            return None;
        }
        p.queue_state.store(priority, Ordering::Relaxed);
        if priority == REQUESTED && p.screen && screens_first() {
            self.screen.push_back(p.clone());
        } else if priority == REQUESTED {
            self.requested.push_back(p.clone());
        } else if slow {
            self.slow.push_back(p.clone());
        } else {
            self.early.push_back(p.clone());
        }
        Some(prev == NOT_QUEUED)
    }

    fn pop(&mut self, screens_only: bool, slow_limit: usize) -> Option<Arc<Pending>> {
        // An early entry can have been promoted and claimed already.
        let unclaimed = |list: &mut VecDeque<Arc<Pending>>| {
            std::iter::from_fn(|| list.pop_front()).find(|p| p.queue_state.load(Ordering::Relaxed) == EARLY)
        };
        let mut p = self.screen.pop_front();
        if p.is_none() && !screens_only {
            p = self.requested.pop_front().or_else(|| unclaimed(&mut self.early));
            if p.is_none() && self.slow_now < slow_limit {
                p = unclaimed(&mut self.slow);
                if let Some(p) = &p {
                    p.was_slow.store(true, Ordering::Relaxed);
                    self.slow_now += 1;
                }
            }
        }
        let p = p?;
        p.queue_state.store(MAKING, Ordering::Relaxed);
        Some(p)
    }
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue::new());
static AVAILABLE: Condvar = Condvar::new();

/// Start or promote work for a draw without waiting behind the entire early
/// list. Queue changes and worker claims happen under the same lock.
fn start(p: &Arc<Pending>, priority: u8) {
    if p.queue_state.load(Ordering::Relaxed) >= priority {
        return;
    }
    if !workers() {
        if p.queue_state.swap(MAKING, Ordering::Relaxed) == NOT_QUEUED {
            p.make();
        }
        return;
    }
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(new) = queue.push(p, priority) {
        if new {
            PEAK.fetch_max(WAITING.fetch_add(1, Ordering::Relaxed) + 1, Ordering::Relaxed);
        }
        // (One woken could be a worker that takes passes over the screen
        // alone: it would leave the pipeline to nobody.)
        AVAILABLE.notify_all();
    }
}

/// Workers that make passes over the screen alone, besides the others.
const SCREEN_WORKERS: usize = 2;

fn next(screens_only: bool) -> Arc<Pending> {
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if let Some(p) = queue.pop(screens_only, slow_limit()) {
            return p;
        }
        queue = AVAILABLE.wait(queue).unwrap_or_else(|e| e.into_inner());
    }
}

/// How many workers make pipelines: `asked` (`VICTORY_PIPELINE_WORKERS`, 1 to
/// 64), else two thirds of the logical processors, 2 to 16. They run below the
/// title's own threads, and a cold cache queues hundreds at once.
fn worker_count(asked: Option<usize>, processors: usize) -> usize {
    worker_count_for(asked, processors, false)
}

/// [`worker_count`], and on a PC of 32 GiB or less (`limited_ram`,
/// `crate::residency::limited_host_ram`: false with `VICTORY_RESIDENCY`
/// off) three quarters of the processors, 2 to 8: each worker's driver
/// compile holds memory of its own. Ported from codec-d/cool_fox f4b48ad.
fn worker_count_for(asked: Option<usize>, processors: usize, limited_ram: bool) -> usize {
    match asked {
        Some(n) => n.clamp(1, 64),
        None if limited_ram => (processors * 3 / 4).clamp(2, 8),
        None => (processors * 2 / 3).clamp(2, 16),
    }
}

/// Starts the workers ([`worker_count`]) on first use.
fn workers() -> bool {
    static RUNNING: OnceLock<bool> = OnceLock::new();
    *RUNNING.get_or_init(|| {
        let mut running = false;
        let workers = worker_count_for(
            std::env::var("VICTORY_PIPELINE_WORKERS")
                .ok()
                .and_then(|v| v.trim().parse().ok()),
            std::thread::available_parallelism().map_or(2, |n| n.get()),
            crate::residency::limited_host_ram(),
        );
        tracing::info!(workers, "pipeline workers");
        let screens = if screens_first() { SCREEN_WORKERS } else { 0 };
        for i in 0..workers + screens {
            let screens_only = i >= workers;
            let spawned = std::thread::Builder::new()
                .name(format!("victory-pipelines-{i}"))
                .spawn(move || {
                    // Below the title's own threads (loading, recording),
                    // and the streaming one, which is below normal itself
                    // (`VICTORY_PIPELINE_LOWEST=0`: level with it, as before).
                    let lowest = !screens_only && std::env::var_os("VICTORY_PIPELINE_LOWEST").is_none_or(|v| v != "0");
                    // SAFETY: a plain call on our own thread.
                    unsafe {
                        use windows::Win32::System::Threading::*;
                        let priority = if lowest { THREAD_PRIORITY_LOWEST } else { THREAD_PRIORITY_BELOW_NORMAL };
                        let _ = SetThreadPriority(GetCurrentThread(), priority);
                    }
                    loop {
                        let p = next(screens_only);
                        p.make();
                        if p.was_slow.load(Ordering::Relaxed) {
                            let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
                            queue.slow_now -= 1;
                            AVAILABLE.notify_all();
                        }
                        if WAITING.fetch_sub(1, Ordering::Relaxed) == 1 {
                            drained();
                        } else {
                            super::library::save(false);
                        }
                    }
                });
            if let Err(e) = spawned {
                tracing::warn!(error = %e, "no pipeline worker");
            } else {
                running = true;
            }
        }
        running
    })
}

/// The most pipelines waiting at once since the workers last ran out.
static PEAK: AtomicU64 = AtomicU64::new(0);

/// The workers ran out of work: logged after a batch of 10 or more, and
/// the cache saved (at most every 20 s).
fn drained() {
    use super::library::{EARLY, LOADED, MADE};
    if PEAK.swap(0, Ordering::Relaxed) >= 10 {
        tracing::info!(
            made = MADE.load(Ordering::Relaxed),
            loaded = LOADED.load(Ordering::Relaxed),
            started_early = EARLY.load(Ordering::Relaxed),
            "host pipelines all made"
        );
    }
    super::library::save(false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_count_follows_the_processors_and_the_switch() {
        assert_eq!(worker_count(None, 1), 2);
        assert_eq!(worker_count(None, 24), 16);
        assert_eq!(worker_count(None, 64), 16);
        assert_eq!(worker_count(Some(0), 24), 1);
        assert_eq!(worker_count(Some(20), 24), 20);
        // Ported from codec-d/cool_fox f4b48ad.
        assert_eq!(worker_count_for(None, 8, true), 6);
        assert_eq!(worker_count_for(None, 16, true), 8);
        assert_eq!(worker_count_for(None, 24, true), 8);
        assert_eq!(worker_count_for(Some(12), 8, true), 12);
        assert_eq!(worker_count_for(None, 24, false), worker_count(None, 24));
    }

    /// A first use queues the pipeline and, within the budget, gets the
    /// worker's answer (here: no host pipeline for no shaders).
    #[test]
    fn first_use_is_made_by_a_worker() {
        let p = Arc::new(Pending::new(Vec::new(), None));
        assert!(ready(&p).is_none());
        assert_ne!(p.queue_state.load(Ordering::Relaxed), NOT_QUEUED);
        let started = Instant::now();
        while p.made.get().is_none() && started.elapsed() < Duration::from_secs(10) {
            std::thread::yield_now();
        }
        assert!(matches!(p.made.get(), Some(None)));
    }

    #[test]
    fn pending_pipeline_is_recorded_for_the_next_launch() {
        let mut p = Pending::new(Vec::new(), None);
        p.key = "pending-pipeline-test".to_owned();
        // Simulate a worker that has taken the job but cannot finish it yet.
        p.queue_state.store(MAKING, Ordering::Relaxed);
        let p = Arc::new(p);

        assert!(!super::super::library::wanted_early(&p.key));
        assert!(ready(&p).is_none());
        assert!(p.made.get().is_none());
        assert!(super::super::library::wanted_early(&p.key));
    }

    #[test]
    fn draws_promote_early_pipelines_without_claiming_them_twice() {
        let earlier = Arc::new(Pending::new(Vec::new(), None));
        let promoted = Arc::new(Pending::new(Vec::new(), None));
        let requested = Arc::new(Pending::new(Vec::new(), None));
        let mut queue = Queue::new();

        assert_eq!(queue.push(&earlier, EARLY), Some(true));
        assert_eq!(queue.push(&promoted, EARLY), Some(true));
        assert_eq!(queue.push(&requested, REQUESTED), Some(true));
        assert_eq!(queue.push(&promoted, REQUESTED), Some(false));
        assert_eq!(queue.push(&promoted, REQUESTED), None);

        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &requested));
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &promoted));
        assert_eq!(queue.push(&promoted, REQUESTED), None);
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &earlier));
        assert!(queue.pop(false, 1).is_none());
    }

    #[test]
    fn pipelines_known_to_take_long_leave_workers_for_the_others() {
        let new = || Arc::new(Pending::new(Vec::new(), None));
        let (long, longer, asked, quick) = (new(), new(), new(), new());
        let mut queue = Queue::new();
        for p in [&long, &longer, &asked] {
            assert_eq!(queue.push_as(p, EARLY, true), Some(true));
        }
        assert_eq!(queue.push_as(&quick, EARLY, false), Some(true));
        // The quick one first, then one long one at a time; one a draw asks
        // for waits for nobody.
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &quick));
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &long));
        assert!(queue.pop(false, 1).is_none());
        assert_eq!(queue.push_as(&asked, REQUESTED, true), Some(false));
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &asked));
        assert!(!asked.was_slow.load(Ordering::Relaxed));
        assert!(queue.pop(false, 1).is_none());
        queue.slow_now -= 1;
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &longer));
        assert!(queue.pop(false, 1).is_none());
    }

    #[test]
    fn rt_skip_values() {
        let (resolve, activate) = (RtPass::Resolve.bit(), RtPass::ActivateRays.bit());
        for off in ["", "0", "off", "no", " "] {
            assert_eq!(parse_rt_skip(off), 0, "{off:?}");
        }
        for value in ["1", "on", "resolve", " Resolve "] {
            assert_eq!(parse_rt_skip(value), resolve, "{value:?}");
        }
        assert_eq!(parse_rt_skip("activate"), activate);
        assert_eq!(parse_rt_skip("all"), resolve | activate);
        assert_eq!(parse_rt_skip("cool"), resolve | activate);
        assert_eq!(parse_rt_skip("resolve,activate"), resolve | activate);
    }

    #[test]
    fn rt_passes_are_found_by_their_names() {
        let container = |name: &str| [b"DXBC..ILDN..".as_slice(), name.as_bytes(), b"\0..rest"].concat();
        assert_eq!(
            rt_pass("compute", &container("CS_RaytracingResolve_b1139868")),
            Some((RtPass::Resolve, "CS_RaytracingResolve_b1139868".into()))
        );
        assert_eq!(
            rt_pass("compute", &container("CS_ScreenProbes_ActivateRays_d60186e6")),
            Some((RtPass::ActivateRays, "CS_ScreenProbes_ActivateRays_d60186e6".into()))
        );
        assert_eq!(rt_pass("pixel", &container("CS_RaytracingResolve_b1139868")), None);
        // What the stand-in for the indirect light follows is never left
        // out, and a pass left out is none of its programs.
        for kept in [
            "CS_ScreenProbes_TemporalResolve_1",
            "CS_CacheScreenSpaceRadiance_eed2fc35",
            "CS_AccumulateLocalLightInscatteringVolume_2",
        ] {
            assert_eq!(rt_pass("compute", &container(kept)), None, "{kept}");
            assert!(crate::ambient::role(&container(kept)).is_some(), "{kept}");
        }
        for left in ["CS_RaytracingResolve_b1139868", "CS_ScreenProbes_ActivateRays_d60186e6"] {
            assert_eq!(crate::ambient::role(&container(left)), None, "{left}");
        }
    }

    #[test]
    fn rt_passes_are_left_out_only_when_asked_and_without_the_builder() {
        let all = parse_rt_skip("all");
        let resolve = parse_rt_skip("1");
        assert!(rt_left_out(Some(RtPass::Resolve), resolve, || false));
        assert!(!rt_left_out(Some(RtPass::Resolve), resolve, || true));
        assert!(rt_left_out(Some(RtPass::ActivateRays), all, || false));
        // Not asked for: the builder is not even looked at.
        let unasked = || -> bool { panic!("builder looked at") };
        assert!(!rt_left_out(Some(RtPass::ActivateRays), resolve, unasked));
        assert!(!rt_left_out(Some(RtPass::Resolve), 0, unasked));
        assert!(!rt_left_out(None, all, unasked));
    }

    /// Without `VICTORY_RT_SKIP` (as in the tests) a ray-tracing pass is
    /// requested and made as any other.
    #[test]
    fn rt_passes_are_unchanged_when_the_switch_is_off() {
        assert_eq!(rt_skip(), 0);
        let mut p = Pending::new(Vec::new(), None);
        p.key = "rt-skip-off-test".to_owned();
        p.rt = Some((RtPass::Resolve, "CS_RaytracingResolve_test".into()));
        let p = Arc::new(p);
        let before = RT_SKIPPED_ALL.load(Ordering::Relaxed);
        let _ = ready(&p);
        assert!(!p.left_out.load(Ordering::Relaxed));
        assert_ne!(p.queue_state.load(Ordering::Relaxed), NOT_QUEUED);
        assert_eq!(RT_SKIPPED_ALL.load(Ordering::Relaxed), before);
    }

    /// Passes over the screen go before all others, and workers of their own
    /// take nothing else.
    #[test]
    fn passes_over_the_screen_go_first() {
        let of = |screen| {
            let mut p = Pending::new(Vec::new(), None);
            p.screen = screen;
            Arc::new(p)
        };
        let (world, screen) = (of(false), of(true));
        let mut queue = Queue::new();
        assert_eq!(queue.push(&world, REQUESTED), Some(true));
        assert_eq!(queue.push(&screen, REQUESTED), Some(true));
        assert!(Arc::ptr_eq(&queue.pop(true, 1).unwrap(), &screen));
        assert!(queue.pop(true, 1).is_none());
        assert!(Arc::ptr_eq(&queue.pop(false, 1).unwrap(), &world));
    }
}
