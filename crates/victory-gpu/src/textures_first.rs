//! Textures the title needs get the card's memory before our optional copies
//! (`VICTORY_TEXTURES_FIRST=1`; `=count`: decided and counted only; off by
//! default).
//!
//! Why (benchmark runs 20261126-125131-atracoA-resbake and -131605-atracoZ-d16,
//! diagnostics builds): the pass over textures picked by index found the card
//! without room 134 to 203 times in the window measured ("the card has no room
//! for more; they wait"), and the captures show the ground black and surfaces
//! missing or poor. Meanwhile copies that only make shaders faster held several
//! GB of it: 3,439 card copies of title buffers, 2,871 MB
//! (`VICTORY_CARD_BUFFERS_MB=3072`), BAR windows up to `VICTORY_WINDOWS_BAR_MB`.
//! Their bytes have a valid place in the PC's memory; a texture's do not (a
//! texture without a host copy is not drawn at all).
//!
//! `VICTORY_VRAM_BUDGET=1` gave those copies back whenever the card's use was
//! over its budget less a margin, all the time, and halved the frame rate. Here
//! the same machinery (`shadow::give_back_coldest`: a card copy goes back to its
//! CPU side, which becomes what shaders read, kept up to date for whatever still
//! reads the card side; a BAR window nothing holds is let go; the slots that
//! still show what was given back are made again) runs only on demand:
//! - only when the texture pass turned textures down for want of room within the
//!   last [`HOLD_MS`] ([`turned_down`], from `draw.rs` `heap_textures`) and the
//!   card is still short of the queue's line now (`resource::room_short`);
//! - just enough bytes for that: what the card is short of the line, plus the
//!   bytes of the textures turned down since the last look (summed up to
//!   [`PASS_BYTES`] a pass), less what was given back and is not freed yet;
//! - at most [`cap`] bytes a second (256 MB unless `VICTORY_TEXTURES_FIRST_MB`
//!   says otherwise), and only the coldest: copies no draw read within
//!   [`IDLE_MS`] and [`hot_frames`] frames (30 unless
//!   `VICTORY_TEXTURES_FIRST_HOT_FRAMES` says otherwise), least recently drawn
//!   first. A copy drawn lately is never given back;
//! - while textures wait, no new optional copy is made on the card
//!   ([`refuses`], asked by `vram::admit` at every such gate: card copies of
//!   title buffers, BAR windows, card windows, copies by address; not send
//!   buffers), so they do not race the textures for the room given back, and
//!   the buffer pool keeps no empty block (`buffer_pool::tick`).
//! It stops by itself: once the card has room again the pass makes the textures
//! (the slots it held back are due as soon as it has room), and no texture
//! turned down means nothing is given back.
//!
//! Off (unset or anything else): [`on`] is false, nothing here runs and every
//! caller does what it did before.
#![cfg_attr(not(feature = "diagnostics"), allow(dead_code))]

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const MIB: u64 = 1 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Off,
    /// Decided and counted; nothing given back, nothing refused.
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
    *MODE.get_or_init(|| mode_of(std::env::var("VICTORY_TEXTURES_FIRST").ok().as_deref()))
}

/// `VICTORY_TEXTURES_FIRST=1` or `=count`: decisions are taken (and counted).
pub(crate) fn on() -> bool {
    mode() != Mode::Off
}

/// `VICTORY_TEXTURES_FIRST=1`: decisions are acted on.
pub(crate) fn acts() -> bool {
    mode() == Mode::On
}

/// A setting in MB or a count, with its default.
fn number_of(setting: Option<&str>, default: u64) -> u64 {
    setting.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(default)
}

/// Bytes given back a second at most (`VICTORY_TEXTURES_FIRST_MB`, 256).
pub(crate) fn cap() -> u64 {
    static CAP: OnceLock<u64> = OnceLock::new();
    *CAP.get_or_init(|| number_of(std::env::var("VICTORY_TEXTURES_FIRST_MB").ok().as_deref(), 256).saturating_mul(MIB))
}

/// Frames within which a copy a draw read is not given back
/// (`VICTORY_TEXTURES_FIRST_HOT_FRAMES`, 30; at least 4, the budget switch's).
pub(crate) fn hot_frames() -> u64 {
    static FRAMES: OnceLock<u64> = OnceLock::new();
    *FRAMES.get_or_init(|| number_of(std::env::var("VICTORY_TEXTURES_FIRST_HOT_FRAMES").ok().as_deref(), 30).max(4))
}

/// Milliseconds within which a copy a draw read is not given back.
pub(crate) const IDLE_MS: u64 = 1000;
/// How long after the last texture turned down for want of room textures
/// count as waiting: longer than the about four seconds a slot held back on
/// a full card waits for its next look (`draw.rs` `heap_textures`, `most`).
pub(crate) const HOLD_MS: u64 = 5000;
/// The bytes of the textures turned down a pass sums, at most.
pub(crate) const PASS_BYTES: u64 = 256 << 20;
/// For how long after a give-back the heap's buffer pass makes again slots
/// that show another copy than the one it brings up to date (the slots of
/// what was given back are looked for 30 times, once a second, `shadow::unhook`).
const REMAKE_MS: u64 = 60_000;

/// Whether textures are waiting for room: one was turned down within
/// [`HOLD_MS`] of `now`. `last`: the moment (ms + 1) of the last one, 0 none.
pub(crate) fn waiting(last: u64, now: u64) -> bool {
    last != 0 && now.saturating_add(1) < last.saturating_add(HOLD_MS)
}

/// Bytes to give back now: none unless textures wait and the card is short
/// of the queue's line now (`short`, `resource::room_short`); then what it is
/// short of, plus the bytes of the textures turned down since the last look
/// (`fresh`), less what was given back and is not freed yet (`freeing`),
/// within what is left of this second's bytes (`allowance`).
pub(crate) fn to_give(waiting: bool, short: u64, fresh: u64, freeing: u64, allowance: u64) -> u64 {
    if !waiting || short == 0 {
        return 0;
    }
    short.saturating_add(fresh).saturating_sub(freeing).min(allowance)
}

/// Bytes given back within a second.
#[derive(Default)]
pub(crate) struct Window {
    began: u64,
    spent: u64,
}

impl Window {
    /// What may still be given back at `now` (ms) of `cap` bytes a second.
    pub(crate) fn allowance(&mut self, now: u64, cap: u64) -> u64 {
        if self.began == 0 || now >= self.began.saturating_add(1000) {
            self.began = now.max(1);
            self.spent = 0;
        }
        cap.saturating_sub(self.spent)
    }

    pub(crate) fn spend(&mut self, bytes: u64) {
        self.spent = self.spent.saturating_add(bytes);
    }
}

static WINDOW: Mutex<Window> = Mutex::new(Window { began: 0, spent: 0 });

/// Since the last look ([`tick`]): textures turned down for want of room and
/// their bytes.
static FRESH: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// The moment (`crate::host::now_ms` + 1) the last texture was turned down; 0:
/// none yet.
static LAST_WAIT: AtomicU64 = AtomicU64::new(0);
/// The moment (ms) of the last look, and of the last give-back.
static LAST_TICK: AtomicU64 = AtomicU64::new(0);
static LAST_GIVEN: AtomicU64 = AtomicU64::new(0);
/// [`remaking`], as the last look found it.
static REMAKE: AtomicBool = AtomicBool::new(false);

/// What the counters hold.
#[derive(Clone, Copy)]
enum Count {
    /// Passes that began with no room.
    Passes,
    /// Textures turned down for want of room, and their bytes.
    Turned,
    TurnedBytes,
    /// Optional copies given back for textures, their bytes, and the looks
    /// that gave some.
    Given,
    GivenBytes,
    GivingLooks,
    /// New optional copies refused while textures waited, and their bytes.
    Refused,
    RefusedBytes,
    /// Milliseconds textures waited (by looks), and microseconds spent giving back.
    WaitedMs,
    GivingUs,
    /// `=count`: bytes that would have been given back.
    WouldBytes,
    /// The last look: textures turned down since the one before, their
    /// bytes, what the card was short of the line, and what was to be given.
    LastTurned,
    LastTurnedBytes,
    LastShort,
    LastWant,
}

const COUNTS: usize = Count::LastWant as usize + 1;
static COUNTERS: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

fn add(c: Count, n: u64) {
    COUNTERS[c as usize].fetch_add(n, Ordering::Relaxed);
}

fn set(c: Count, n: u64) {
    COUNTERS[c as usize].store(n, Ordering::Relaxed);
}

fn get(c: Count) -> u64 {
    COUNTERS[c as usize].load(Ordering::Relaxed)
}

/// A pass over textures picked by index began with no room on the card.
pub(crate) fn no_room() {
    if on() {
        add(Count::Passes, 1);
    }
}

/// A pass turned down `count` textures for want of room, of about `bytes`.
pub(crate) fn turned_down(count: u64, bytes: u64) {
    if !on() || count == 0 {
        return;
    }
    FRESH[0].fetch_add(count, Ordering::Relaxed);
    FRESH[1].fetch_add(bytes, Ordering::Relaxed);
    add(Count::Turned, count);
    add(Count::TurnedBytes, bytes);
    LAST_WAIT.store(crate::host::now_ms() + 1, Ordering::Relaxed);
}

/// Whether textures wait for room now.
pub(crate) fn waiting_now() -> bool {
    on() && waiting(LAST_WAIT.load(Ordering::Relaxed), crate::host::now_ms())
}

/// Whether a new optional copy of `kind` and `size` bytes is refused a place
/// on the card: textures wait for room (`=count`: counted, not refused).
/// Send buffers are not asked about.
pub(crate) fn refuses(kind: crate::vram::Kind, size: u64) -> bool {
    if !on() || matches!(kind, crate::vram::Kind::Send) || !waiting_now() {
        return false;
    }
    add(Count::Refused, 1);
    add(Count::RefusedBytes, size);
    acts()
}

/// Whether the buffer pool keeps no empty block now (textures wait).
pub(crate) fn squeeze() -> bool {
    acts() && waiting_now()
}

/// Whether the heap's buffer pass makes again slots that show another copy
/// than the one it brings up to date: copies were given back lately.
pub(crate) fn remaking() -> bool {
    acts() && REMAKE.load(Ordering::Relaxed)
}

/// Once a second, before a submission starts (`crate::host::sweep`): gives
/// back what the waiting textures need ([`to_give`]).
pub(crate) fn tick() {
    if !on() {
        return;
    }
    let now = crate::host::now_ms();
    let fresh = [FRESH[0].swap(0, Ordering::Relaxed), FRESH[1].swap(0, Ordering::Relaxed)];
    let waiting = waiting(LAST_WAIT.load(Ordering::Relaxed), now);
    let last = LAST_TICK.swap(now, Ordering::Relaxed);
    if waiting && last != 0 {
        add(Count::WaitedMs, now.saturating_sub(last).min(5000));
    }
    let short = if waiting { crate::resource::room_short(crate::host::host().and_then(|h| h.video_memory())) } else { 0 };
    let freeing = if acts() { crate::shadow::given_back_freeing() } else { 0 };
    let mut window = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    let want = to_give(waiting, short, fresh[1], freeing, window.allowance(now, cap()));
    set(Count::LastTurned, fresh[0]);
    set(Count::LastTurnedBytes, fresh[1]);
    set(Count::LastShort, short);
    set(Count::LastWant, want);
    if !acts() {
        add(Count::WouldBytes, want);
        return;
    }
    let started = std::time::Instant::now();
    // (With nothing to give: the slots that still show copies given back are
    // looked for all the same.)
    let [n, bytes] = crate::shadow::give_back_coldest(
        want,
        IDLE_MS,
        hot_frames(),
        "textures picked by index wait for room on the card",
        "VICTORY_TEXTURES_FIRST=1",
    );
    window.spend(bytes);
    drop(window);
    if want > 0 {
        add(Count::GivingUs, started.elapsed().as_micros() as u64);
    }
    if n > 0 {
        add(Count::Given, n);
        add(Count::GivenBytes, bytes);
        add(Count::GivingLooks, 1);
        LAST_GIVEN.store(now, Ordering::Relaxed);
    }
    let given = LAST_GIVEN.load(Ordering::Relaxed);
    REMAKE.store(given != 0 && now < given + REMAKE_MS, Ordering::Relaxed);
}

/// The line, with the memory lines (`copystat`), with the switch.
#[cfg(feature = "diagnostics")]
pub(crate) fn log() {
    if !on() {
        return;
    }
    let mb = |v: u64| v >> 20;
    let (freeing_n, freeing) = crate::shadow::given_back_waiting();
    tracing::info!(
        "textures first (VICTORY_TEXTURES_FIRST={}, at most {} MB a second, copies drawn within {} frames or {} ms kept): \
         passes with no room {}; textures turned down for room {} ({} MB) since the start, {} ({} MB) at the last look, \
         the card {} MB short of the queue's line then, waiting now {}; textures waited {:.1} s in all; optional copies \
         given back for them {} ({} MB) in {} looks, {:.1} ms spent; given back and not freed yet {} ({} MB); new optional \
         copies refused while they waited {} ({} MB); {} MB to be given back at the last look{}",
        if acts() { "1" } else { "count" },
        mb(cap()),
        hot_frames(),
        IDLE_MS,
        get(Count::Passes),
        get(Count::Turned),
        mb(get(Count::TurnedBytes)),
        get(Count::LastTurned),
        mb(get(Count::LastTurnedBytes)),
        mb(get(Count::LastShort)),
        if waiting_now() { "yes" } else { "no" },
        get(Count::WaitedMs) as f64 / 1e3,
        get(Count::Given),
        mb(get(Count::GivenBytes)),
        get(Count::GivingLooks),
        get(Count::GivingUs) as f64 / 1e3,
        freeing_n,
        mb(freeing),
        get(Count::Refused),
        mb(get(Count::RefusedBytes)),
        mb(get(Count::LastWant)),
        if acts() {
            String::new()
        } else {
            format!(" (count: nothing given back or refused; {} MB would have been given back)", mb(get(Count::WouldBytes)))
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = MIB;

    #[test]
    fn the_settings() {
        assert_eq!(mode_of(None), Mode::Off);
        assert_eq!(mode_of(Some("1")), Mode::On);
        assert_eq!(mode_of(Some(" count ")), Mode::Count);
        assert_eq!(mode_of(Some("0")), Mode::Off);
        assert_eq!(mode_of(Some("yes")), Mode::Off);
        assert_eq!(number_of(None, 256), 256);
        assert_eq!(number_of(Some(" 512 "), 256), 512);
        assert_eq!(number_of(Some("x"), 30), 30);
    }

    #[test]
    fn waiting_lasts_a_hold_after_the_last_texture_turned_down() {
        // None turned down yet: not waiting.
        assert!(!waiting(0, 10_000));
        // Turned down at 10,000 ms (noted as 10,001).
        assert!(waiting(10_001, 10_000));
        assert!(waiting(10_001, 10_000 + HOLD_MS - 1));
        assert!(!waiting(10_001, 10_000 + HOLD_MS));
        assert!(!waiting(10_001, 60_000));
    }

    #[test]
    fn nothing_is_given_back_unless_textures_wait_and_the_card_is_short() {
        let cap = 256 * MB;
        // Over the line with no texture waiting (what the budget switch gave
        // back for, all the time): nothing.
        assert_eq!(to_give(false, 900 * MB, 0, 0, cap), 0);
        assert_eq!(to_give(false, 900 * MB, 64 * MB, 0, cap), 0);
        // Textures turned down, but the card has room again now (the pass
        // makes them): nothing.
        assert_eq!(to_give(true, 0, 64 * MB, 0, cap), 0);
        // Textures wait and the card is short: what it is short of and what
        // they need.
        assert_eq!(to_give(true, 10 * MB, 40 * MB, 0, cap), 50 * MB);
        // Held slots are not turned down again until their next look: the
        // shortfall alone.
        assert_eq!(to_give(true, 10 * MB, 0, 0, cap), 10 * MB);
    }

    #[test]
    fn what_is_freeing_is_not_given_back_twice_and_the_cap_holds() {
        let cap = 256 * MB;
        assert_eq!(to_give(true, 100 * MB, 50 * MB, 120 * MB, cap), 30 * MB);
        assert_eq!(to_give(true, 100 * MB, 50 * MB, 400 * MB, cap), 0);
        // Much more needed than a second's bytes: the second's bytes.
        assert_eq!(to_give(true, 3_000 * MB, 256 * MB, 0, cap), cap);
        // Of a second partly spent: what is left of it.
        assert_eq!(to_give(true, 3_000 * MB, 0, 0, 56 * MB), 56 * MB);
        assert_eq!(to_give(true, 3_000 * MB, 0, 0, 0), 0);
    }

    #[test]
    fn a_second_gives_at_most_the_cap() {
        let cap = 256 * MB;
        let mut w = Window::default();
        assert_eq!(w.allowance(5_000, cap), cap);
        w.spend(200 * MB);
        // Within the same second: what is left.
        assert_eq!(w.allowance(5_400, cap), 56 * MB);
        w.spend(100 * MB);
        assert_eq!(w.allowance(5_999, cap), 0);
        // The next second: all of it again.
        assert_eq!(w.allowance(6_000, cap), cap);
        assert_eq!(w.allowance(6_500, cap), cap);
    }

    #[test]
    fn it_stops_once_the_textures_are_served() {
        // A run of looks once a second: textures turned down at the first
        // two, the card short by what it lacks; giving back moves it under
        // the line, and from then on no texture is turned down.
        let cap = 256 * MB;
        let mut w = Window::default();
        let mut last_wait = 0;
        let mut given_all = 0;
        let looks: [(u64, u64, u64); 6] = [
            // (now ms, bytes turned down since the last look, short now)
            (1_000, 300 * MB, 200 * MB),
            (2_000, 0, 0),
            (3_000, 100 * MB, 50 * MB),
            (4_000, 0, 0),
            (5_000, 0, 0),
            (9_000, 0, 0),
        ];
        let mut gave = Vec::new();
        for (now, fresh, short) in looks {
            if fresh > 0 {
                last_wait = now + 1;
            }
            let want = to_give(waiting(last_wait, now), short, fresh, 0, w.allowance(now, cap));
            w.spend(want);
            given_all += want;
            gave.push(want / MB);
        }
        assert_eq!(gave, [256, 0, 150, 0, 0, 0]);
        assert_eq!(given_all, 406 * MB);
        // Long after: not waiting, so new optional copies are made again.
        assert!(!waiting(last_wait, 9_000));
    }
}
