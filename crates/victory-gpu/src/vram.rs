//! The layer's optional copies in the card's own memory follow the budget
//! the system gives the process (`VICTORY_VRAM_BUDGET=1`; off by default).
//!
//! Optional means: they only make shaders faster, and the same bytes have a
//! valid place in the PC's memory. They are
//! - the card sides of title buffers' copies (`VICTORY_CARD_BUFFERS_*`,
//!   `shadow::card_room_for`),
//! - windows outside buffers in card memory the CPU maps
//!   (`VICTORY_WINDOWS_BAR_MB`, `shadow::window_mapped_for`),
//! - the card sides of two-sided windows (`VICTORY_CARD_WINDOWS_MB`),
//! - the card sides of copies of memory by address (`shadow::by_address`),
//! - the send buffers in card memory (`VICTORY_SEND_BAR`).
//!
//! Each was capped by a fixed number of MB and a share of the budget seen when
//! it was made, so once made they stayed whatever the budget did. In session
//! 20261126-101326 the budget fell from 14,594 to 14,273 MB with 16,000 MB of
//! the card in use and the PC's RAM full (150-1,000 MB free), and the device
//! was removed: the system could neither keep everything on the card nor page
//! it out. 3,294 MB of it were such copies.
//!
//! With the switch:
//! - no new optional copy while in use + its size + the margin
//!   (`VICTORY_VRAM_MARGIN_MB`, 512 by default) is over the budget
//!   ([`room_for`]); the old rules (shares of the budget) still apply;
//! - when in use goes over the budget, idle optional copies are given back,
//!   least recently drawn first, until in use is under the budget less the
//!   margin ([`decide`]: hysteresis, so nothing is made again until there is
//!   room for it and the margin). A card copy of a title buffer goes back to
//!   its CPU side, which becomes the copy shaders read (`shadow::give_back_optional`):
//!   no new memory, no bytes lost; a BAR window nothing holds is let go, and
//!   the next ask makes it in the PC's memory.
//!
//! Off, every gate here answers "yes" and nothing is given back: callers
//! behave as before.
#![cfg_attr(not(feature = "diagnostics"), allow(dead_code))]

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const MIB: u64 = 1 << 20;

/// `VICTORY_VRAM_BUDGET=1`. Off by default.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_VRAM_BUDGET").is_some_and(|v| v == "1"))
}

/// The margin under the budget, in bytes (`VICTORY_VRAM_MARGIN_MB`, 512 by
/// default).
pub(crate) fn margin() -> u64 {
    static MARGIN: OnceLock<u64> = OnceLock::new();
    *MARGIN.get_or_init(|| margin_of(std::env::var("VICTORY_VRAM_MARGIN_MB").ok().as_deref()))
}

/// [`margin`] for a setting.
fn margin_of(setting: Option<&str>) -> u64 {
    setting.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(512).saturating_mul(MIB)
}

/// Whether an optional copy of `size` bytes may be made on the card: in use,
/// its size and the margin stay within the budget. With no budget known
/// (WARP, no adapter), yes.
pub(crate) fn room_for(budget: u64, used: u64, size: u64, margin: u64) -> bool {
    budget == 0 || used.saturating_add(size).saturating_add(margin) <= budget
}

/// What [`decide`] says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Decision {
    /// Optional copies are being given back.
    pub(crate) giving: bool,
    /// Bytes to give back now (beyond those given back and not freed yet).
    pub(crate) to_give: u64,
}

/// Whether optional copies are to be given back, and how many bytes now.
/// `giving`: they were at the last look; `freeing`: bytes given back that the
/// system does not count as freed yet (still held by lists in the air).
///
/// Giving back starts when in use goes over the budget and stops once it is
/// at or under the budget less the margin, so a copy given back is not made
/// again on the card the next moment (new ones need room for themselves and
/// the margin besides, [`room_for`]).
pub(crate) fn decide(giving: bool, budget: u64, used: u64, margin: u64, freeing: u64) -> Decision {
    if budget == 0 {
        return Decision { giving: false, to_give: 0 };
    }
    let low = budget.saturating_sub(margin);
    let giving = if giving { used > low } else { used > budget };
    let to_give = if giving { used.saturating_sub(low).saturating_sub(freeing) } else { 0 };
    Decision { giving, to_give }
}

/// Of candidates (when each was last drawn, `crate::host::moment`; bytes),
/// the ones to give back for `to_give` bytes: least recently drawn first,
/// the larger first among those drawn at the same moment, until the bytes
/// are reached. Their indices.
pub(crate) fn pick(candidates: &[(u64, u64)], to_give: u64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..candidates.len()).collect();
    order.sort_by_key(|&i| (candidates[i].0, std::cmp::Reverse(candidates[i].1)));
    let mut taken = 0u64;
    let mut out = Vec::new();
    for i in order {
        if taken >= to_give {
            break;
        }
        taken = taken.saturating_add(candidates[i].1);
        out.push(i);
    }
    out
}

/// The kinds of optional copies.
#[derive(Clone, Copy)]
pub(crate) enum Kind {
    /// Card sides of title buffers' copies.
    Card = 0,
    /// Windows outside buffers in card memory the CPU maps.
    Bar = 1,
    /// Card sides of two-sided windows.
    CardWindow = 2,
    /// Card sides of copies of memory by address.
    ByAddress = 3,
    /// Send buffers in card memory.
    Send = 4,
}

const KINDS: usize = 5;

/// Since the start, per kind: copies turned down and their bytes.
static REFUSED: [[AtomicU64; 2]; KINDS] = [const { [const { AtomicU64::new(0) }; 2] }; KINDS];
/// Since the start, per kind: copies given back and their bytes.
static GIVEN: [[AtomicU64; 2]; KINDS] = [const { [const { AtomicU64::new(0) }; 2] }; KINDS];
/// Since the start: slots of the heap made again by its pass because they
/// showed another copy than the one it brings up to date
/// (`crate::draw::heap_buffer_pass`).
pub(crate) static SHOWN_AGAIN: AtomicU64 = AtomicU64::new(0);
/// Whether copies are being given back ([`decide`]).
static GIVING: AtomicBool = AtomicBool::new(false);
/// The last budget and use seen by [`tick`], and the times giving back began.
static SEEN: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Whether an optional copy of `kind` and `size` bytes may be made on the
/// card now. Counted when not. With the switch off: yes.
pub(crate) fn admit(kind: Kind, size: u64) -> bool {
    // `VICTORY_TEXTURES_FIRST=1`: none while textures picked by index wait
    // for room on the card (`crate::textures_first`; off: never refused).
    if crate::textures_first::refuses(kind, size) {
        return false;
    }
    if !on() {
        return true;
    }
    let Some([budget, used, ..]) = crate::host::host().and_then(|h| h.video_memory()) else {
        return true;
    };
    if room_for(budget, used, size, margin()) {
        return true;
    }
    let k = kind as usize;
    REFUSED[k][0].fetch_add(1, Ordering::Relaxed);
    REFUSED[k][1].fetch_add(size, Ordering::Relaxed);
    false
}

/// Whether draws note when they last read copies in the card's memory, so
/// that the least recently drawn can be given back: this switch, or
/// `VICTORY_TEXTURES_FIRST` (`crate::textures_first`). Both off: no.
pub(crate) fn tracks_use() -> bool {
    on() || crate::textures_first::on()
}

/// Whether the heap's buffer pass makes again a slot that shows another copy
/// than the one it brings up to date: this switch, or copies given back
/// lately for textures (`crate::textures_first::remaking`). Both off: no.
pub(crate) fn remakes_slots() -> bool {
    on() || crate::textures_first::remaking()
}

/// A copy of `kind` and `size` bytes was given back.
pub(crate) fn given(kind: Kind, size: u64) {
    let k = kind as usize;
    GIVEN[k][0].fetch_add(1, Ordering::Relaxed);
    GIVEN[k][1].fetch_add(size, Ordering::Relaxed);
}

/// Once a second, before a submission starts (`crate::host::sweep`): the
/// copies given back earlier are let go of where slots still show them, and
/// more are given back if the card is over its budget.
pub(crate) fn tick() {
    if !on() {
        return;
    }
    let Some([budget, used, ..]) = crate::host::host().and_then(|h| h.video_memory()) else {
        return;
    };
    SEEN[0].store(budget, Ordering::Relaxed);
    SEEN[1].store(used, Ordering::Relaxed);
    let freeing = crate::shadow::given_back_freeing();
    let was = GIVING.load(Ordering::Relaxed);
    let decision = decide(was, budget, used, margin(), freeing);
    GIVING.store(decision.giving, Ordering::Relaxed);
    if decision.giving && !was {
        SEEN[2].fetch_add(1, Ordering::Relaxed);
        tracing::info!(
            "the card is over its budget ({} MB in use of {} MB): optional copies in its memory are given back until {} MB are in use \
             (VICTORY_VRAM_BUDGET=1, margin {} MB)",
            used >> 20,
            budget >> 20,
            budget.saturating_sub(margin()) >> 20,
            margin() >> 20
        );
    }
    // At most 2 GiB a look: what is given back is freed once the lists that
    // hold it have run, and the next look counts it as freeing meanwhile.
    crate::shadow::give_back_optional(decision.to_give.min(2 << 30));
}

/// The VRAM line of the memory lines (`copystat`), with the switch on.
#[cfg(feature = "diagnostics")]
pub(crate) fn log() {
    if !on() {
        return;
    }
    let mb = |v: u64| v >> 20;
    let r = |k: Kind, i: usize| REFUSED[k as usize][i].load(Ordering::Relaxed);
    let g = |k: Kind, i: usize| GIVEN[k as usize][i].load(Ordering::Relaxed);
    let [budget, used, ..] = crate::host::host().and_then(|h| h.video_memory()).unwrap_or_default();
    let held = crate::shadow::optional_held();
    let slots = crate::shadow::give_back_slots();
    let (freeing_n, freeing) = crate::shadow::given_back_waiting();
    let w = crate::shadow::window_holders();
    tracing::info!(
        "VRAM budget (VICTORY_VRAM_BUDGET=1, margin {} MB): budget {} MB, in use {} MB, giving back {} (began {} times); \
         optional copies on the card: card copies {} MB, BAR windows {} MB, card windows and copies by address {} MB; \
         turned down since the start: card copies {} ({} MB), BAR windows {} ({} MB), card windows {} ({} MB), by address {} ({} MB), \
         send buffers {} ({} MB); given back since the start: card copies {} ({} MB), card windows {} ({} MB), BAR windows {} ({} MB); \
         given back and not freed yet: {} ({} MB); slots made again on the CPU side {}, free list slots let go {}, \
         slots of lists that still held one {}; heap slots made again that showed another copy than the one brought up to date {}; windows outside buffers: {} alive, held by a descriptor slot {} ({} MB; of them also \
         by a list {}), by a list and no slot {} ({} MB), by the heap pass alone {} ({} MB), by nothing {} ({} MB); \
         {} windows ({} MB) lie over title memory that is no longer committed",
        mb(margin()),
        mb(budget),
        mb(used),
        if GIVING.load(Ordering::Relaxed) { "yes" } else { "no" },
        SEEN[2].load(Ordering::Relaxed),
        mb(held[0]),
        mb(held[1]),
        mb(held[2]),
        r(Kind::Card, 0),
        mb(r(Kind::Card, 1)),
        r(Kind::Bar, 0),
        mb(r(Kind::Bar, 1)),
        r(Kind::CardWindow, 0),
        mb(r(Kind::CardWindow, 1)),
        r(Kind::ByAddress, 0),
        mb(r(Kind::ByAddress, 1)),
        r(Kind::Send, 0),
        mb(r(Kind::Send, 1)),
        g(Kind::Card, 0),
        mb(g(Kind::Card, 1)),
        g(Kind::CardWindow, 0),
        mb(g(Kind::CardWindow, 1)),
        g(Kind::Bar, 0),
        mb(g(Kind::Bar, 1)),
        freeing_n,
        mb(freeing),
        slots[0],
        slots[1],
        slots[2],
        SHOWN_AGAIN.load(Ordering::Relaxed),
        w.alive,
        w.slot[0],
        mb(w.slot[1]),
        w.slot_and_list,
        w.list[0],
        mb(w.list[1]),
        w.pass[0],
        mb(w.pass[1]),
        w.nothing[0],
        mb(w.nothing[1]),
        w.freed[0],
        mb(w.freed[1]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = MIB;

    #[test]
    fn room_needs_size_and_margin_under_the_budget() {
        let budget = 14_273 * MB;
        assert!(room_for(budget, 13_000 * MB, 64 * MB, 512 * MB));
        assert!(!room_for(budget, 13_800 * MB, 64 * MB, 512 * MB));
        // Exactly at the line: yes.
        assert!(room_for(budget, budget - 576 * MB, 64 * MB, 512 * MB));
        assert!(!room_for(budget, budget - 575 * MB, 64 * MB, 512 * MB));
        // The crash's numbers: 16,000 MB in use, nothing more.
        assert!(!room_for(budget, 16_000 * MB, 1, 512 * MB));
        // No budget known: no gate.
        assert!(room_for(0, u64::MAX, u64::MAX, 512 * MB));
    }

    #[test]
    fn giving_back_starts_over_the_budget_and_stops_under_it_less_the_margin() {
        let (budget, margin) = (14_273 * MB, 512 * MB);
        // Under the budget, not giving: nothing.
        assert_eq!(decide(false, budget, budget - MB, margin, 0), Decision { giving: false, to_give: 0 });
        // At the budget: not yet.
        assert!(!decide(false, budget, budget, margin, 0).giving);
        // Over it: down to the budget less the margin.
        let d = decide(false, budget, 16_000 * MB, margin, 0);
        assert!(d.giving);
        assert_eq!(d.to_give, (16_000 - 14_273 + 512) * MB);
        // Giving and between the two lines: goes on (hysteresis).
        let d = decide(true, budget, budget - 100 * MB, margin, 0);
        assert!(d.giving);
        assert_eq!(d.to_give, 412 * MB);
        // Not giving and between the two lines: does not start.
        assert!(!decide(false, budget, budget - 100 * MB, margin, 0).giving);
        // Giving and at the lower line: stops.
        assert_eq!(decide(true, budget, budget - margin, margin, 0), Decision { giving: false, to_give: 0 });
    }

    #[test]
    fn what_is_freeing_is_not_given_back_twice() {
        let (budget, margin) = (14_000 * MB, 512 * MB);
        let d = decide(true, budget, 15_000 * MB, margin, 1_000 * MB);
        assert!(d.giving);
        assert_eq!(d.to_give, 512 * MB);
        let d = decide(true, budget, 15_000 * MB, margin, 3_000 * MB);
        assert!(d.giving);
        assert_eq!(d.to_give, 0);
    }

    #[test]
    fn a_budget_that_moves_does_not_make_it_thrash() {
        // The budget falls under the use, recovers a little, falls again: the
        // state goes on while in use is above the lower line, and new copies
        // stay out until there is room with the margin.
        let margin = 512 * MB;
        let used = 14_000 * MB;
        let mut giving = false;
        for budget in [13_900, 14_100, 14_400, 13_950, 14_500].map(|b| b * MB) {
            giving = decide(giving, budget, used, margin, 0).giving;
            assert!(giving, "budget {} MB", budget / MB);
            assert!(!room_for(budget, used, 4 * MB, margin));
        }
        // Use falls under the lower line: stops, and a copy fits again only
        // with room for itself too.
        let budget = 14_600 * MB;
        giving = decide(giving, budget, 14_000 * MB, margin, 0).giving;
        assert!(!giving);
        assert!(room_for(budget, 14_000 * MB, 88 * MB, margin));
        assert!(!room_for(budget, 14_000 * MB, 89 * MB, margin));
    }

    #[test]
    fn least_recently_drawn_go_first_and_only_as_many_as_needed() {
        let c = [(30, 10 * MB), (10, 4 * MB), (10, 8 * MB), (20, 64 * MB)];
        assert_eq!(pick(&c, 0), Vec::<usize>::new());
        assert_eq!(pick(&c, 1), [2]);
        assert_eq!(pick(&c, 12 * MB), [2, 1]);
        assert_eq!(pick(&c, 13 * MB), [2, 1, 3]);
        assert_eq!(pick(&c, u64::MAX), [2, 1, 3, 0]);
    }

    #[test]
    fn the_margin_setting() {
        assert_eq!(margin_of(None), 512 * MB);
        assert_eq!(margin_of(Some(" 1024 ")), 1024 * MB);
        assert_eq!(margin_of(Some("0")), 0);
        assert_eq!(margin_of(Some("x")), 512 * MB);
    }
}
