//! Descriptor slots over title memory the title gave up stop holding host
//! copies of it (`VICTORY_STALE_SLOTS=1`; off by default).
//!
//! Why (sessions 20261126-101326 and -112252, measured): the PC's RAM ran
//! out with the card over its budget, and the biggest thing of ours in it
//! was the copies of windows outside buffers (6,744 MB of 7,876 MB of host
//! copies at the 11:33 crash, BAR windows in the card's memory among them),
//! still growing with the world. A window is let go only when no descriptor
//! slot shows it (`shadow::let_go_idle`: a slot keeps the buffer it views),
//! and nearly all of them were shown by slots (1,596 of 1,598). In the
//! diner run with the census on (cafeB-todo) 711 of 796 windows (2,872 of
//! 3,268 MB) lay over title memory that was not committed any more, every
//! one of them still shown by a slot. The title streams: it unmaps or frees
//! the memory of what it streams out and leaves the slot of its view as it
//! was (its own allocator hands the slot out again later). Our pass over the
//! heap's buffer views (`draw::heap_buffer_pass`) then found that view's
//! window again at every round, refreshed it into every list, and the slot
//! kept it, for as long as the title did not write that slot.
//!
//! The truth used is the title's own memory map: the runtime tells us when it
//! unmaps views of physical pages and when the title frees memory
//! (`watch::title_memory_unmapping`, `title_memory_freed`: [`gone`]), and
//! when it maps or commits memory (`title_memory_remapped`,
//! `title_memory_allocated`: [`back`]). With the switch:
//! - a slot the pass recorded over memory that went becomes a candidate;
//! - after [`away_ms`] (3 s, as for textures streamed out,
//!   `HostHeap::texture_slot_gone`: the title unmaps memory before it maps
//!   it again when it moves things), if the slot is still made from the same
//!   record and nothing at all of its view's bytes is mapped or committed
//!   now ([`nothing_there`]), its host slot is made null, as the slot of a
//!   texture streamed out is, and the pass keeps no copy for it;
//! - while the record stays the same and nothing is mapped there, the pass
//!   leaves the slot null (it reads zeros, as the window's copy of unmapped
//!   pages did, and as the console's unmapped pages read);
//! - memory mapped or committed there again, or the title writing the slot,
//!   makes it from its record again at the next pass, as before.
//! A view any byte of which is mapped is never touched: only views wholly
//! over memory that is not there, which no draw can read on the console.
//! Then the window, held by no slot, no list and no pass, goes as before
//! (`shadow::let_go_idle`).
//!
//! Also (moved here from `VICTORY_VRAM_BUDGET`, which keeps it too): a slot
//! of the heap that shows another copy than the one the pass brings up to
//! date (a buffer registered over a window since the slot was made) is made
//! again, so that it shows the copy that is refreshed and lets the other go
//! (`draw::heap_buffer_pass`).
//!
//! `VICTORY_STALE_SLOTS=count`: nothing changes; the same decisions are
//! taken and counted (the line, [`log`]): what `=1` would do, for an A/B.
//!
//! Not done (`VICTORY_NO_TWIN_HOST`): the CPU sides of copies with a card
//! side. They are not a spare copy: they are where every refresh writes the
//! title's bytes (the card side is filled from them), the baseline of the
//! three-way merge of what shaders wrote (`Shadow::card_merge`: card bytes
//! against what was sent, against the title's), and, for copies by address,
//! the only record of what was last taken. Dropping them would mean reading
//! the card back to merge, or a second baseline on the card. BAR windows
//! have one side only. Their bytes are in the line.
//!
//! Off (unset or anything else): [`on`] and [`active`] are false, every
//! caller asks first and does what it did before.
#![cfg_attr(not(feature = "diagnostics"), allow(dead_code))]

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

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
    *MODE.get_or_init(|| mode_of(std::env::var("VICTORY_STALE_SLOTS").ok().as_deref()))
}

/// `VICTORY_STALE_SLOTS=1`: slots are made null and made again.
pub(crate) fn on() -> bool {
    mode() == Mode::On
}

/// `=1` or `=count`: the decisions are taken (and counted).
pub(crate) fn active() -> bool {
    mode() != Mode::Off
}

/// How long the memory under a slot's view stays away before the slot is
/// made null (`VICTORY_STALE_SLOTS_MS`, 3000 by default).
fn away_ms() -> u64 {
    static MS: OnceLock<u64> = OnceLock::new();
    *MS.get_or_init(|| away_ms_of(std::env::var("VICTORY_STALE_SLOTS_MS").ok().as_deref()))
}

fn away_ms_of(setting: Option<&str>) -> u64 {
    setting.and_then(|v| v.trim().parse().ok()).unwrap_or(3000)
}

/// The pass looks for candidates and ripe ones at most this often.
const SCAN_MS: u64 = 500;
/// And, in its rounds over every slot, looks again at what lies under the
/// slots made null at most this often (for memory filled with nobody
/// telling, which no title we know does: `watch::look_at_holes`).
const RECHECK_MS: u64 = 1000;
/// Events kept for the passes at most; older ones are dropped (counted).
const EVENTS_MOST: usize = 1 << 16;

/// The runtime's word on a range of title memory: gone (unmapped, freed) or
/// back (mapped, committed), numbered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Event {
    seq: u64,
    start: u64,
    end: u64,
    gone: bool,
}

/// The events not yet dropped, for every heap's pass (each with its cursor).
struct Events {
    /// The number of the last event.
    next: u64,
    /// The highest number a pass has taken: events up to it are not
    /// joined with new ones any more.
    taken: u64,
    list: VecDeque<Event>,
}

/// What a pass takes of the events.
#[derive(Debug, Default, PartialEq, Eq)]
struct Taken {
    gone: Vec<(u64, u64)>,
    back: Vec<(u64, u64)>,
    /// Events were dropped before this pass took them.
    lost: bool,
}

impl Events {
    const fn new() -> Self {
        Events { next: 0, taken: 0, list: VecDeque::new() }
    }

    /// A range went or came back. Joined with the last event if it is of the
    /// same kind, ends where this starts and no pass has taken it yet
    /// (pages are mapped and unmapped one after the other).
    fn push(&mut self, start: u64, end: u64, gone: bool, most: usize) {
        if end <= start {
            return;
        }
        if let Some(last) = self.list.back_mut()
            && last.seq > self.taken
            && last.gone == gone
            && last.end == start
        {
            last.end = end;
            return;
        }
        if self.list.len() >= most {
            self.list.pop_front();
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
        self.next += 1;
        self.list.push_back(Event { seq: self.next, start, end, gone });
    }

    /// The events after `cursor`, which moves to the last. No cursor yet (a
    /// heap's first pass): it starts at the last event, as what went before
    /// the heap had slots is nothing of its slots'.
    fn take(&mut self, cursor: &mut Option<u64>) -> Taken {
        let mut out = Taken::default();
        let Some(cursor) = cursor else {
            *cursor = Some(self.next);
            self.taken = self.taken.max(self.next);
            return out;
        };
        if self.next <= *cursor {
            return out;
        }
        out.lost = self.list.front().is_none_or(|e| e.seq > *cursor + 1);
        for e in self.list.iter().filter(|e| e.seq > *cursor) {
            if e.gone {
                out.gone.push((e.start, e.end));
            } else {
                out.back.push((e.start, e.end));
            }
        }
        *cursor = self.next;
        self.taken = self.taken.max(self.next);
        out
    }
}

static EVENTS: Mutex<Events> = Mutex::new(Events::new());

/// Since the start: ranges told gone and back, events dropped before a
/// pass took them.
static TOLD: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// The title unmaps or frees `[at, at + len)` (`crate::watch`). Called with
/// the runtime's own locks held: locks one mutex of its own, calls nothing.
pub(crate) fn gone(at: usize, len: usize) {
    tell(at, len, true);
}

/// The runtime maps or commits `[at, at + len)` for the title.
pub(crate) fn back(at: usize, len: usize) {
    tell(at, len, false);
}

fn tell(at: usize, len: usize, gone: bool) {
    if !active() || len == 0 {
        return;
    }
    TOLD[usize::from(!gone)].fetch_add(1, Ordering::Relaxed);
    let (start, end) = (at as u64, at.saturating_add(len) as u64);
    EVENTS.lock().unwrap_or_else(|e| e.into_inner()).push(start, end, gone, EVENTS_MOST);
}

/// Sorts `ranges` and joins those that overlap or touch.
fn join(ranges: &mut Vec<(u64, u64)>) {
    ranges.retain(|r| r.0 < r.1);
    ranges.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for &(from, to) in ranges.iter() {
        match out.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => out.push((from, to)),
        }
    }
    *ranges = out;
}

/// Whether `[from, to)` overlaps one of `joined` ([`join`]).
fn overlaps(joined: &[(u64, u64)], from: u64, to: u64) -> bool {
    // The first range that ends after `from`.
    let i = joined.partition_point(|r| r.1 <= from);
    joined.get(i).is_some_and(|r| r.0 < to)
}

/// A slot the pass recorded: the range its view reads, the copy (a window
/// outside buffers that is a copy, not memory in place) and its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Record {
    pub(crate) from: u64,
    pub(crate) to: u64,
    pub(crate) copy: u64,
    pub(crate) bytes: u64,
}

/// A slot whose memory went: what it was made from (the record's key), its
/// range, since when, and whether it is null now (or would be, counting).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Away {
    key: u64,
    from: u64,
    to: u64,
    since: u64,
    null: bool,
}

/// What the pass needs of a heap and of memory (tests stand in for them).
pub(crate) trait Slots {
    /// The record key slot `index` is made from (0: not made).
    fn made_key(&self, index: u32) -> u64;
    /// Makes slot `index` null if it is still made from `key`.
    fn unmake(&self, index: u32, key: u64) -> bool;
    /// Whether nothing of `[from, to)` is mapped or committed now.
    fn nothing_there(&self, from: u64, to: u64) -> bool;
}

/// What the pass over a view heap's buffer views keeps of it for this
/// switch (`HostHeap::stale_slots`).
#[derive(Default)]
pub(crate) struct HeapStale {
    cursor: Option<u64>,
    /// Ranges gone not yet looked for in the records.
    pending: Vec<(u64, u64)>,
    scanned: u64,
    rechecked: u64,
    away: HashMap<u32, Away>,
}

/// Since the start: slots made null (or, counting, that would be); slots
/// made again because memory came back under them; slots made again that
/// showed another copy than the one brought up to date (or would be);
/// windows let go after their slots were made null, and their bytes;
/// nanoseconds the pass spent here.
static NULLED: AtomicU64 = AtomicU64::new(0);
static REVIVED: AtomicU64 = AtomicU64::new(0);
static SHOWN_OTHER: AtomicU64 = AtomicU64::new(0);
static LET_GO: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static SPENT_NS: AtomicU64 = AtomicU64::new(0);
/// Now (the last pass of any heap): candidates waiting, slots null.
static NOW: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// The copies shown by slots made null (number, bytes), until they go.
static UNHOOKED: Mutex<Option<HashMap<u64, u64>>> = Mutex::new(None);

impl HeapStale {
    /// Before the pass looks at slots. Takes the runtime's events: a
    /// candidate or null slot over memory that came back leaves the set,
    /// and a null one is returned to be looked at (made again) in this
    /// pass. Ranges gone wait for [`HeapStale::after`]. In a round over
    /// every slot (`all`), what lies under null slots is looked at again
    /// now and then, and those with something there are returned too.
    pub(crate) fn before(&mut self, now: u64, all: bool, slots: &impl Slots) -> Vec<u32> {
        let taken = EVENTS.lock().unwrap_or_else(|e| e.into_inner()).take(&mut self.cursor);
        self.before_with(taken, now, all, slots)
    }

    /// [`HeapStale::before`] with the events taken.
    fn before_with(&mut self, taken: Taken, now: u64, all: bool, slots: &impl Slots) -> Vec<u32> {
        self.pending.extend(taken.gone);
        if self.pending.len() > EVENTS_MOST {
            join(&mut self.pending);
        }
        let mut again = Vec::new();
        if !self.away.is_empty() && !taken.back.is_empty() {
            let mut back = taken.back;
            join(&mut back);
            self.away.retain(|&index, a| {
                if !overlaps(&back, a.from, a.to) {
                    return true;
                }
                if a.null {
                    again.push(index);
                }
                false
            });
        }
        let recheck = (taken.lost || all) && now >= self.rechecked + RECHECK_MS;
        if recheck && self.away.values().any(|a| a.null) {
            self.rechecked = now;
            self.away.retain(|&index, a| {
                if !a.null || slots.nothing_there(a.from, a.to) {
                    return true;
                }
                again.push(index);
                false
            });
        }
        REVIVED.fetch_add(again.len() as u64, Ordering::Relaxed);
        again
    }

    /// Whether the pass leaves slot `index` null (with `=1`): we made it
    /// null, the title's record is the same (`record`), and nothing made
    /// it again since (`shows_none`).
    pub(crate) fn skip(&self, index: u32, record: u64, shows_none: bool) -> bool {
        shows_none && self.away.get(&index).is_some_and(|a| a.null && a.key == record && record != 0)
    }

    /// After the pass looked at `looked` (slots it found a copy for) and
    /// recorded them. `records`: what the pass records of a slot now, for
    /// windows that are copies. Every [`SCAN_MS`]: the recorded slots over
    /// ranges gone become candidates, and candidates waiting [`away_ms`]
    /// with nothing there and the same record are made null (`=1`; counted
    /// either way). Returns the slots made null, whose records the caller
    /// lets go.
    pub(crate) fn after(
        &mut self,
        now: u64,
        looked: &[u32],
        slots: &impl Slots,
        records: impl Fn(u32) -> Option<Record>,
        all_records: impl FnOnce() -> Vec<(u32, Record)>,
    ) -> Vec<u32> {
        let acting = on();
        // Made again since (a draw through a table, the title's write):
        // no longer ours.
        if !self.away.is_empty() {
            for index in looked {
                if let Some(a) = self.away.get(index)
                    && a.null
                    && (if acting { slots.made_key(*index) != 0 } else { slots.made_key(*index) != a.key })
                {
                    self.away.remove(index);
                }
            }
        }
        let mut nulled = Vec::new();
        if now < self.scanned + SCAN_MS {
            return nulled;
        }
        self.scanned = now;
        if !self.pending.is_empty() {
            let mut gone = std::mem::take(&mut self.pending);
            join(&mut gone);
            for (index, r) in all_records() {
                if self.away.contains_key(&index) || !overlaps(&gone, r.from, r.to) {
                    continue;
                }
                let key = slots.made_key(index);
                if key != 0 {
                    self.away.insert(index, Away { key, from: r.from, to: r.to, since: now, null: false });
                }
            }
        }
        let wait = away_ms();
        let ripe: Vec<u32> =
            self.away.iter().filter(|(_, a)| !a.null && now.saturating_sub(a.since) >= wait).map(|(&index, _)| index).collect();
        for index in ripe {
            let a = self.away[&index];
            let key = slots.made_key(index);
            let verdict = match records(index) {
                Some(r) if key != 0 && key == a.key && slots.nothing_there(r.from, r.to) => Some(r),
                _ => None,
            };
            let Some(r) = verdict else {
                self.away.remove(&index);
                continue;
            };
            if acting && !slots.unmake(index, key) {
                self.away.remove(&index);
                continue;
            }
            self.away.insert(index, Away { key, from: r.from, to: r.to, since: a.since, null: true });
            NULLED.fetch_add(1, Ordering::Relaxed);
            if acting {
                UNHOOKED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(r.copy, r.bytes);
                nulled.push(index);
            }
        }
        self.counted();
        nulled
    }

    fn counted(&self) {
        let null = self.away.values().filter(|a| a.null).count() as u64;
        NOW[0].store(self.away.len() as u64 - null, Ordering::Relaxed);
        NOW[1].store(null, Ordering::Relaxed);
    }
}

/// Time the pass spent on this switch.
pub(crate) fn spent(ns: u64) {
    SPENT_NS.fetch_add(ns, Ordering::Relaxed);
}

/// A slot of the heap showed another copy than the one brought up to date
/// (made again with `=1`; counted).
pub(crate) fn shown_other() {
    SHOWN_OTHER.fetch_add(1, Ordering::Relaxed);
}

/// The window copy numbered `copy` is let go (`shadow::let_go_idle`):
/// counted, with its bytes, if it was shown by slots made null here.
pub(crate) fn let_go(copy: u64) {
    if !on() {
        return;
    }
    let mut unhooked = UNHOOKED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(bytes) = unhooked.as_mut().and_then(|m| m.remove(&copy)) {
        LET_GO[0].fetch_add(1, Ordering::Relaxed);
        LET_GO[1].fetch_add(bytes, Ordering::Relaxed);
    }
}

/// Whether nothing of title memory `[from, to)` is there now: no view of
/// physical pages the runtime mapped shows a byte of it, and no page of it
/// is committed (a placeholder, reserved, or free). Memory of anyone's at
/// the address (ours too) counts as there.
pub(crate) fn nothing_there(from: u64, to: u64) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, VirtualQuery};
    if to <= from {
        return false;
    }
    if crate::inplace::shown_bytes(from as usize, (to - from) as usize).is_some_and(|n| n > 0) {
        return false;
    }
    let mut at = from;
    while at < to {
        // SAFETY: plain data the query fills in.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of the right size.
        let n = unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) };
        if n == 0 || info.RegionSize == 0 || info.State == MEM_COMMIT {
            return false;
        }
        let next = (info.BaseAddress as usize as u64).saturating_add(info.RegionSize as u64);
        if next <= at {
            return false;
        }
        at = next;
    }
    true
}

impl Slots for crate::descriptor::host::HostHeap {
    fn made_key(&self, index: u32) -> u64 {
        crate::descriptor::host::HostHeap::made_key(self, index)
    }

    fn unmake(&self, index: u32, key: u64) -> bool {
        self.buffer_slot_unmake(index, key)
    }

    fn nothing_there(&self, from: u64, to: u64) -> bool {
        nothing_there(from, to)
    }
}

/// The line of the memory lines (`copystat`), with the switch on or
/// counting: windows outside buffers by what holds them, and what this
/// switch did.
#[cfg(feature = "diagnostics")]
pub(crate) fn log() {
    if !active() {
        return;
    }
    let mb = |v: u64| v >> 20;
    let w = crate::shadow::window_holders();
    let (twins, twin_bytes) = crate::shadow::twin_sides();
    let c = |a: &AtomicU64| a.load(Ordering::Relaxed);
    tracing::info!(
        "stale slots (VICTORY_STALE_SLOTS={}): windows outside buffers {} alive: shown by a slot over memory that is there {} ({} MB), \
         shown by a slot over memory the title unmapped or freed {} ({} MB), held by a list and no slot {} ({} MB), \
         by the heap pass alone {} ({} MB), by nothing {} ({} MB); since the start: slots made null over memory gone {}{}, \
         made again when the title mapped there again {}, slots that showed another copy than the one brought up to date {}{}, \
         windows let go after their slots were made null {} ({} MB); now: {} slots waiting {} ms, {} null; ranges told gone {}, \
         back {}, dropped {}; {:.1} ms in the heap passes; CPU sides of copies with a card side (VICTORY_NO_TWIN_HOST: not cut) \
         {} ({} MB)",
        if on() { "1" } else { "count" },
        w.alive,
        w.slot[0].saturating_sub(w.slot_gone[0]),
        mb(w.slot[1].saturating_sub(w.slot_gone[1])),
        w.slot_gone[0],
        mb(w.slot_gone[1]),
        w.list[0],
        mb(w.list[1]),
        w.pass[0],
        mb(w.pass[1]),
        w.nothing[0],
        mb(w.nothing[1]),
        c(&NULLED),
        if on() { "" } else { " (would be)" },
        c(&REVIVED),
        c(&SHOWN_OTHER),
        if on() { " (made again)" } else { " (would be made again)" },
        c(&LET_GO[0]),
        mb(c(&LET_GO[1])),
        c(&NOW[0]),
        away_ms(),
        c(&NOW[1]),
        c(&TOLD[0]),
        c(&TOLD[1]),
        c(&DROPPED),
        c(&SPENT_NS) as f64 / 1e6,
        twins,
        mb(twin_bytes),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};

    #[test]
    fn the_settings() {
        assert_eq!(mode_of(None), Mode::Off);
        assert_eq!(mode_of(Some("0")), Mode::Off);
        assert_eq!(mode_of(Some(" 1 ")), Mode::On);
        assert_eq!(mode_of(Some("count")), Mode::Count);
        assert_eq!(mode_of(Some("yes")), Mode::Off);
        assert_eq!(away_ms_of(None), 3000);
        assert_eq!(away_ms_of(Some("0")), 0);
        assert_eq!(away_ms_of(Some("x")), 3000);
    }

    #[test]
    fn ranges_join_and_overlap() {
        let mut r = vec![(50, 60), (0, 10), (10, 20), (15, 18), (30, 30), (40, 45)];
        join(&mut r);
        assert_eq!(r, [(0, 20), (40, 45), (50, 60)]);
        assert!(overlaps(&r, 19, 21));
        assert!(!overlaps(&r, 20, 40));
        assert!(overlaps(&r, 39, 41));
        assert!(!overlaps(&r, 60, 70));
        assert!(overlaps(&r, 0, 1));
        assert!(!overlaps(&[], 0, 1));
    }

    #[test]
    fn events_join_only_until_a_pass_takes_them() {
        let mut ev = Events::new();
        let mut cursor = None;
        // A heap's first look starts at the last event.
        ev.push(0, 0x10000, true, 8);
        assert_eq!(ev.take(&mut cursor), Taken::default());
        // Pages one after the other: one event.
        ev.push(0x10000, 0x20000, true, 8);
        ev.push(0x20000, 0x30000, true, 8);
        assert_eq!(ev.list.len(), 2);
        let t = ev.take(&mut cursor);
        assert_eq!(t.gone, [(0x10000, 0x30000)]);
        assert!(t.back.is_empty() && !t.lost);
        // Taken: the next page is an event of its own, and nothing is told twice.
        ev.push(0x30000, 0x40000, true, 8);
        ev.push(0x40000, 0x50000, false, 8);
        let t = ev.take(&mut cursor);
        assert_eq!(t.gone, [(0x30000, 0x40000)]);
        assert_eq!(t.back, [(0x40000, 0x50000)]);
        assert_eq!(ev.take(&mut cursor), Taken::default());
    }

    #[test]
    fn events_dropped_are_told_as_lost() {
        let mut ev = Events::new();
        let mut cursor = None;
        ev.push(0, 1, true, 2);
        ev.take(&mut cursor);
        for i in 0..5 {
            ev.push(i * 10, i * 10 + 1, false, 2);
        }
        let t = ev.take(&mut cursor);
        assert!(t.lost);
        assert_eq!(t.back, [(30, 31), (40, 41)]);
    }

    /// A heap and memory for the pass: slots made from keys, ranges not there.
    #[derive(Default)]
    struct Fake {
        made: RefCell<HashMap<u32, u64>>,
        absent: RefCell<Vec<(u64, u64)>>,
        unmade: RefCell<HashSet<u32>>,
    }

    impl Slots for Fake {
        fn made_key(&self, index: u32) -> u64 {
            self.made.borrow().get(&index).copied().unwrap_or(0)
        }
        fn unmake(&self, index: u32, key: u64) -> bool {
            let mut made = self.made.borrow_mut();
            if made.get(&index) != Some(&key) {
                return false;
            }
            made.insert(index, 0);
            self.unmade.borrow_mut().insert(index);
            true
        }
        fn nothing_there(&self, from: u64, to: u64) -> bool {
            self.absent.borrow().iter().any(|&(a, b)| a <= from && to <= b)
        }
    }

    fn record(from: u64, to: u64) -> Record {
        Record { from, to, copy: from, bytes: to - from }
    }

    /// The pass's steps for one heap, `on` or counting: before, the looks
    /// (every slot made from its key unless skipped), after.
    fn pass(stale: &mut HeapStale, fake: &Fake, now: u64, recs: &HashMap<u32, Record>, keys: &HashMap<u32, u64>) -> (Vec<u32>, Vec<u32>) {
        let again = stale.before_with(Taken::default(), now, false, fake);
        let mut looked = Vec::new();
        for (&index, &key) in keys {
            let none = fake.made_key(index) == 0;
            if stale.skip(index, key, none) {
                continue;
            }
            fake.made.borrow_mut().insert(index, key);
            looked.push(index);
        }
        let all: Vec<(u32, Record)> = recs.iter().map(|(&i, &r)| (i, r)).collect();
        let nulled = stale.after(now, &looked, fake, |i| recs.get(&i).copied(), || all);
        (again, nulled)
    }

    // (The switch is read from the process's environment once; these tests
    // drive `HeapStale` through `Slots` and check `skip` and `after`'s
    // decisions, which `on()` alone turns into acts.)

    #[test]
    fn a_slot_over_memory_gone_is_a_candidate_and_ripens_only_if_nothing_is_there() {
        let fake = Fake::default();
        let mut stale = HeapStale::default();
        let recs: HashMap<u32, Record> = [(1, record(0x1000, 0x2000)), (2, record(0x8000, 0x9000))].into();
        let keys: HashMap<u32, u64> = [(1, 11), (2, 22)].into();
        pass(&mut stale, &fake, 1, &recs, &keys);
        // The memory of both goes; slot 2's is there again (not told).
        gone_now(&mut stale, 0x1000, 0x2000);
        gone_now(&mut stale, 0x8000, 0x9000);
        fake.absent.borrow_mut().push((0x1000, 0x2000));
        pass(&mut stale, &fake, 1000, &recs, &keys);
        assert_eq!(stale.away.len(), 2);
        assert!(stale.away.values().all(|a| !a.null));
        // Not ripe yet.
        pass(&mut stale, &fake, 1000 + away_ms() - 1, &recs, &keys);
        assert_eq!(stale.away.len(), 2);
        assert!(stale.away.values().all(|a| !a.null));
        // Ripe, at the next look the pass makes.
        pass(&mut stale, &fake, 1000 + away_ms() + SCAN_MS, &recs, &keys);
        assert!(stale.away.get(&1).is_some_and(|a| a.null && a.key == 11), "slot 1: nothing there, the same record");
        assert!(!stale.away.contains_key(&2), "slot 2: its memory is there");
        // Null, it stays so while the record is the same and nothing made it again.
        assert!(stale.skip(1, 11, true));
    }

    fn gone_now(stale: &mut HeapStale, from: u64, to: u64) {
        stale.pending.push((from, to));
    }

    #[test]
    fn a_slot_written_again_is_never_made_null() {
        let fake = Fake::default();
        let mut stale = HeapStale::default();
        let recs: HashMap<u32, Record> = [(5, record(0x1000, 0x2000))].into();
        let mut keys: HashMap<u32, u64> = [(5, 55)].into();
        pass(&mut stale, &fake, 1, &recs, &keys);
        gone_now(&mut stale, 0, 0x10000);
        fake.absent.borrow_mut().push((0, 0x10000));
        pass(&mut stale, &fake, 1000, &recs, &keys);
        assert!(stale.away.contains_key(&5));
        // The title writes the slot with another view before it ripens.
        keys.insert(5, 56);
        pass(&mut stale, &fake, 1000 + away_ms() + SCAN_MS, &recs, &keys);
        assert!(!stale.away.contains_key(&5));
        assert!(fake.unmade.borrow().is_empty());
    }

    #[test]
    fn a_view_partly_there_stays() {
        let fake = Fake::default();
        let mut stale = HeapStale::default();
        // Half of its range is still mapped.
        let recs: HashMap<u32, Record> = [(3, record(0x1000, 0x3000))].into();
        let keys: HashMap<u32, u64> = [(3, 33)].into();
        pass(&mut stale, &fake, 1, &recs, &keys);
        gone_now(&mut stale, 0x1000, 0x2000);
        fake.absent.borrow_mut().push((0x1000, 0x2000));
        pass(&mut stale, &fake, 1000, &recs, &keys);
        pass(&mut stale, &fake, 1000 + away_ms() + SCAN_MS, &recs, &keys);
        assert!(stale.away.is_empty());
    }

    #[test]
    fn skip_needs_our_null_the_same_record_and_nothing_made_since() {
        let mut stale = HeapStale::default();
        stale.away.insert(7, Away { key: 70, from: 0, to: 1, since: 0, null: true });
        stale.away.insert(8, Away { key: 80, from: 0, to: 1, since: 0, null: false });
        assert!(stale.skip(7, 70, true));
        assert!(!stale.skip(7, 71, true), "the title wrote the slot");
        assert!(!stale.skip(7, 70, false), "a draw made it again");
        assert!(!stale.skip(8, 80, true), "only a candidate");
        assert!(!stale.skip(9, 90, true));
        assert!(!stale.skip(7, 0, true));
    }

    #[test]
    fn memory_back_makes_null_slots_again_and_drops_candidates() {
        let fake = Fake::default();
        let mut stale = HeapStale::default();
        stale.away.insert(1, Away { key: 10, from: 0x1000, to: 0x2000, since: 0, null: true });
        stale.away.insert(2, Away { key: 20, from: 0x5000, to: 0x6000, since: 0, null: false });
        stale.away.insert(3, Away { key: 30, from: 0x9000, to: 0xa000, since: 0, null: true });
        let taken = Taken { back: vec![(0x1800, 0x1900), (0x5000, 0x5100)], ..Taken::default() };
        let again = stale.before_with(taken, 10, false, &fake);
        assert_eq!(again, [1]);
        assert!(!stale.away.contains_key(&2));
        assert!(stale.away.contains_key(&3));
    }

    #[test]
    fn a_round_looks_again_under_null_slots() {
        let fake = Fake::default();
        let mut stale = HeapStale::default();
        fake.absent.borrow_mut().push((0x9000, 0xa000));
        stale.away.insert(1, Away { key: 10, from: 0x1000, to: 0x2000, since: 0, null: true });
        stale.away.insert(3, Away { key: 30, from: 0x9000, to: 0xa000, since: 0, null: true });
        // Not a round: nothing.
        assert!(stale.before_with(Taken::default(), RECHECK_MS, false, &fake).is_empty());
        // A round: slot 1 has memory there again, told or not.
        assert_eq!(stale.before_with(Taken::default(), RECHECK_MS, true, &fake), [1]);
        assert!(stale.away.contains_key(&3));
        // Not again before the interval.
        stale.away.insert(1, Away { key: 10, from: 0x1000, to: 0x2000, since: 0, null: true });
        assert!(stale.before_with(Taken::default(), RECHECK_MS + 1, true, &fake).is_empty());
        // Events dropped count as a round.
        let lost = Taken { lost: true, ..Taken::default() };
        assert_eq!(stale.before_with(lost, 2 * RECHECK_MS, false, &fake), [1]);
    }

    #[test]
    fn what_is_there_is_told_by_the_memory_itself() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        const LEN: usize = 4 << 20;
        // SAFETY: a reservation of our own.
        let at = unsafe { VirtualAlloc(std::ptr::null(), LEN, MEM_RESERVE, PAGE_READWRITE) } as u64;
        assert_ne!(at, 0);
        assert!(nothing_there(at, at + LEN as u64));
        // SAFETY: committing a page of it.
        let page = unsafe { VirtualAlloc((at + 0x20_0000) as *const _, 0x1000, MEM_COMMIT, PAGE_READWRITE) };
        assert!(!page.is_null());
        assert!(!nothing_there(at, at + LEN as u64), "one page is there");
        assert!(nothing_there(at, at + 0x20_0000));
        assert!(!nothing_there(at + 0x20_0000, at + 0x20_0001));
        // SAFETY: ours, let go.
        assert_ne!(unsafe { VirtualFree(at as *mut _, 0, MEM_RELEASE) }, 0);
        assert!(!nothing_there(at, at));
    }
}
