//! Unordered-access buffers of the card's memory placed in blocks made
//! resident once (`VICTORY_BUFFER_POOL=1`; off by default).
//!
//! Why (plan `externos\cool_fox\planes\buffer-pool.md`, measured
//! 2026-11-26, run cafeC-batch with `VICTORY_ALLOC_BATCH=1`): once new
//! textures were made resident together, the first cost of residency left
//! was `host::HostDevice::uav_buffer`: a committed buffer of its own each
//! time, made not resident, then one `MakeResident` and one wait for its
//! mapping (`host::mapped`). 160-650 calls and 30-300 ms a frame while the
//! world loads, about 160 calls and 32-45 ms a frame in play: the card
//! copies of title buffers (`VICTORY_CARD_BUFFERS_MIN_KB=64`: 3,436 alive),
//! their hash buffers, the indirect scratch. The cost is per object.
//!
//! With the switch a buffer of up to [`limit`] bytes (16 MiB unless
//! `VICTORY_BUFFER_POOL_MAX_MB` says otherwise) is a placed resource in a
//! block of [`BLOCK`] bytes (a heap of buffers alone, in the card's memory),
//! which was made resident and waited for once when it was made: placing
//! one costs no residency call and no wait. Larger ones, and any the pool
//! cannot place (no block could be made, or the PC's commit is critical
//! with `VICTORY_RESIDENCY=1`, where a new block would charge 64 MiB for a
//! small buffer), are made as before.
//!
//! What the callers see is the same: the buffer's description (width as
//! asked, unordered access, 64 KiB alignment), the common state it starts
//! in, a GPU address, its name in the diagnostics' book, its contents (all
//! zeros, as a new committed buffer: see below), and its reference count
//! (`host::references`, which `shadow` and the descriptor heaps read to know
//! a buffer idle): the pool holds no reference to what it hands out. It
//! knows that the last reference went from an object of its own the buffer
//! holds (the way `pool` knows it of textures), which is released when the
//! buffer is.
//!
//! Its range is used again only when (a) every submission begun before the
//! last reference went, and every one the title had queued then, has
//! finished (`host::submissions`, as `host::retire` waits), (b) a rest of
//! [`rest_ms`] (2.5 s, the texture pool's rule) has passed since, and (c)
//! the card has zeroed it: a copy on a queue of the pool's own from a
//! buffer of zeros, into a placed buffer over that free range alone,
//! which the pool sees finished (its fence) before the range is free
//! again. So no work the card still runs can read or write a range given
//! to someone else, live ranges never overlap (the allocator's free list
//! holds each byte once; [`line`] counts any overlap, which must stay 0),
//! and no aliasing barrier is needed: a new placed buffer over memory whose
//! previous resource is gone and whose last access finished. Never-used
//! memory of a block is zero as made (heaps are made zeroed).
//! `VICTORY_BUFFER_POOL_ZERO=0` skips the zeroing (reused memory then holds
//! old bytes): for a measurement only.
//!
//! Empty blocks kept: [`SPARE`]; one under `VICTORY_RESIDENCY` pressure,
//! none at critical commit (on NVIDIA the card's memory is charged as
//! commit too). Asked once a second (`host::sweep`, [`tick`]).
//!
//! Off (unset or anything but `1`): [`on`] is false, `uav_buffer` makes
//! committed buffers exactly as before and nothing here runs.
#![cfg_attr(not(feature = "diagnostics"), allow(dead_code))]

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// Bytes of a block.
pub(crate) const BLOCK: u64 = 64 << 20;
/// Placement alignment of buffers (and the step of every range).
pub(crate) const ALIGN: u64 = 64 << 10;
/// Empty blocks kept while nothing presses.
pub(crate) const SPARE: usize = 2;
/// Milliseconds a block that could not be made is not asked for again.
const GROWTH_BACKOFF_MS: u64 = 500;

/// `VICTORY_BUFFER_POOL=1`.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| switch_of(std::env::var("VICTORY_BUFFER_POOL").ok().as_deref()))
}

fn switch_of(setting: Option<&str>) -> bool {
    setting.map(str::trim) == Some("1")
}

/// The largest buffer placed in a block (`VICTORY_BUFFER_POOL_MAX_MB`,
/// 16; at most a block).
pub(crate) fn limit() -> u64 {
    static LIMIT: OnceLock<u64> = OnceLock::new();
    *LIMIT.get_or_init(|| limit_of(std::env::var("VICTORY_BUFFER_POOL_MAX_MB").ok().as_deref()))
}

fn limit_of(setting: Option<&str>) -> u64 {
    let mb = setting.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(16);
    (mb << 20).min(BLOCK)
}

/// How long a range rests after its last reference went
/// (`VICTORY_BUFFER_POOL_REST_MS`, 2500; at least 100).
pub(crate) fn rest_ms() -> u64 {
    static REST: OnceLock<u64> = OnceLock::new();
    *REST.get_or_init(|| {
        std::env::var("VICTORY_BUFFER_POOL_REST_MS").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(2500).max(100)
    })
}

/// Whether reused ranges are zeroed first (`VICTORY_BUFFER_POOL_ZERO=0`:
/// not, for a measurement).
fn zeroing() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_BUFFER_POOL_ZERO").is_none_or(|v| v != "0"))
}

/// Empty blocks to keep: none at critical commit, one under pressure.
pub(crate) fn spare_for(pressured: bool, critical: bool) -> usize {
    if critical {
        0
    } else if pressured {
        1
    } else {
        SPARE
    }
}

/// The bytes a buffer of `size` takes of a block.
pub(crate) fn footprint(size: u64) -> u64 {
    size.max(1).next_multiple_of(ALIGN)
}

/// The free ranges of a block: start and length, never two that touch.
struct Free(BTreeMap<u64, u64>);

impl Free {
    fn new(size: u64) -> Free {
        Free(BTreeMap::from([(0, size)]))
    }

    /// The lowest place for `len` bytes (first fit; every start and length
    /// is a multiple of [`ALIGN`]).
    fn take(&mut self, len: u64) -> Option<u64> {
        let (start, size) = self.0.iter().find(|&(_, &size)| size >= len).map(|(&s, &z)| (s, z))?;
        self.0.remove(&start);
        if size > len {
            self.0.insert(start + len, size - len);
        }
        Some(start)
    }

    /// Gives `[start, start + len)` back, joined with the free ranges it
    /// touches. Returns false (and changes nothing) if any of it is free
    /// already: a range given twice.
    fn give(&mut self, mut start: u64, mut len: u64) -> bool {
        let end = start + len;
        if self.0.range(..end).next_back().is_some_and(|(&s, &z)| s + z > start) {
            return false;
        }
        if let Some((&before, &size)) = self.0.range(..start).next_back()
            && before + size == start
        {
            self.0.remove(&before);
            (start, len) = (before, len + size);
        }
        if let Some(size) = self.0.remove(&end) {
            len += size;
        }
        self.0.insert(start, len);
        true
    }

    fn whole(&self, size: u64) -> bool {
        self.0.get(&0) == Some(&size)
    }

    #[cfg(test)]
    fn bytes(&self) -> u64 {
        self.0.values().sum()
    }
}

/// A part of a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Range {
    pub(crate) block: usize,
    pub(crate) start: u64,
    pub(crate) len: u64,
}

struct Slab<B> {
    memory: B,
    free: Free,
}

/// A range whose buffer is gone, waiting for the card: free once
/// submission `after` has finished and the clock passed `ready`.
#[derive(Clone, Copy, Debug)]
struct Waiting {
    range: Range,
    after: u64,
    ready: u64,
}

/// The allocator: blocks, their free ranges, the ranges handed out and
/// those waiting for the card. Generic over a block's memory for the tests.
pub(crate) struct Arena<B> {
    /// `None`: a block let go, its place to be used again.
    blocks: Vec<Option<Slab<B>>>,
    /// Ranges handed out (block, start) and their lengths.
    live: BTreeMap<(usize, u64), u64>,
    waiting: VecDeque<Waiting>,
    /// Bytes of the ranges [`Arena::due`] returned that are not given back
    /// yet (being zeroed).
    cleaning: u64,
    /// Until when (ms) no block is asked for after one could not be made.
    retry_growth_at: u64,
    /// Ranges that overlapped a live one or were given twice (must stay 0).
    overlaps: u64,
}

impl<B: Clone> Arena<B> {
    pub(crate) const fn new() -> Arena<B> {
        Arena {
            blocks: Vec::new(),
            live: BTreeMap::new(),
            waiting: VecDeque::new(),
            cleaning: 0,
            retry_growth_at: 0,
            overlaps: 0,
        }
    }

    /// `len` bytes (a multiple of [`ALIGN`], at most a block) from the
    /// blocks there are, and the memory they lie in; `None`: no room.
    pub(crate) fn take(&mut self, len: u64) -> Option<(Range, B)> {
        if len == 0 || len > BLOCK || !len.is_multiple_of(ALIGN) {
            return None;
        }
        let (block, start) =
            self.blocks.iter_mut().enumerate().find_map(|(i, b)| Some((i, b.as_mut()?.free.take(len)?)))?;
        let range = Range { block, start, len };
        if self.overlaps_live(range) {
            // Never so by construction: the range stays taken, not handed out.
            self.overlaps += 1;
            return None;
        }
        self.live.insert((block, start), len);
        Some((range, self.blocks[block].as_ref()?.memory.clone()))
    }

    fn overlaps_live(&self, r: Range) -> bool {
        let before = self.live.range(..(r.block, r.start + r.len)).next_back();
        before.is_some_and(|(&(b, s), &l)| b == r.block && s + l > r.start)
    }

    /// Whether a block may be asked for now ([`Arena::grow_failed`]).
    pub(crate) fn may_grow(&self, now: u64) -> bool {
        now >= self.retry_growth_at
    }

    pub(crate) fn grow_failed(&mut self, now: u64) {
        self.retry_growth_at = now.saturating_add(GROWTH_BACKOFF_MS);
    }

    /// A new block, all free.
    pub(crate) fn add(&mut self, memory: B) -> usize {
        let slab = Some(Slab { memory, free: Free::new(BLOCK) });
        match self.blocks.iter().position(Option::is_none) {
            Some(i) => {
                self.blocks[i] = slab;
                i
            }
            None => {
                self.blocks.push(slab);
                self.blocks.len() - 1
            }
        }
    }

    /// The memory of block `i`.
    pub(crate) fn memory(&self, i: usize) -> Option<B> {
        Some(self.blocks.get(i)?.as_ref()?.memory.clone())
    }

    /// The buffer of `range` is gone: its range waits until submission
    /// `after` finished and the clock passed `ready` ([`Arena::due`]).
    pub(crate) fn release(&mut self, range: Range, after: u64, ready: u64) {
        if self.live.remove(&(range.block, range.start)) != Some(range.len) {
            self.overlaps += 1;
            return;
        }
        self.waiting.push_back(Waiting { range, after, ready });
    }

    /// A range handed out by [`Arena::take`] that never had a buffer (its
    /// placing failed): free again at once, as it was.
    pub(crate) fn unused(&mut self, range: Range) {
        if self.live.remove(&(range.block, range.start)) == Some(range.len) {
            self.free(range);
        } else {
            self.overlaps += 1;
        }
    }

    /// The waiting ranges the card is done with: submission `finished` has
    /// finished and it is `now`. They are free only once given back
    /// ([`Arena::give`]), after their zeroing.
    pub(crate) fn due(&mut self, finished: u64, now: u64) -> Vec<Range> {
        let mut out = Vec::new();
        self.waiting.retain(|w| {
            let done = w.after <= finished && w.ready <= now;
            if done {
                out.push(w.range);
            }
            !done
        });
        self.cleaning += out.iter().map(|r| r.len).sum::<u64>();
        out
    }

    /// Ranges [`Arena::due`] returned, zeroed: free again.
    pub(crate) fn give(&mut self, range: Range) {
        self.cleaning = self.cleaning.saturating_sub(range.len);
        self.free(range);
    }

    /// Ranges [`Arena::due`] returned that could not be zeroed now: they
    /// wait again (for the next try).
    pub(crate) fn again(&mut self, range: Range, now: u64) {
        self.cleaning = self.cleaning.saturating_sub(range.len);
        self.waiting.push_back(Waiting { range, after: 0, ready: now });
    }

    fn free(&mut self, range: Range) {
        let given = self.blocks.get_mut(range.block).and_then(Option::as_mut).is_some_and(|b| b.free.give(range.start, range.len));
        if !given {
            self.overlaps += 1;
        }
    }

    /// Lets go of the empty blocks past `keep`; returns their memory (drop
    /// it with no lock held).
    pub(crate) fn trim(&mut self, keep: usize) -> Vec<B> {
        let mut spare = 0;
        let mut gone = Vec::new();
        for block in &mut self.blocks {
            if block.as_ref().is_some_and(|b| b.free.whole(BLOCK)) {
                spare += 1;
                if spare > keep
                    && let Some(b) = block.take()
                {
                    gone.push(b.memory);
                }
            }
        }
        gone
    }

    pub(crate) fn blocks(&self) -> usize {
        self.blocks.iter().flatten().count()
    }

    pub(crate) fn spare(&self) -> usize {
        self.blocks.iter().flatten().filter(|b| b.free.whole(BLOCK)).count()
    }

    /// Ranges handed out and their bytes.
    pub(crate) fn live(&self) -> (usize, u64) {
        (self.live.len(), self.live.values().sum())
    }

    /// Ranges waiting for the card (zeroing included) and their bytes.
    pub(crate) fn waiting(&self) -> (usize, u64) {
        (self.waiting.len(), self.waiting.iter().map(|w| w.range.len).sum::<u64>() + self.cleaning)
    }

    #[cfg(test)]
    pub(crate) fn free_bytes(&self) -> u64 {
        self.blocks.iter().flatten().map(|b| b.free.bytes()).sum()
    }

    pub(crate) fn overlaps(&self) -> u64 {
        self.overlaps
    }
}

/// `ranges` sorted, those that touch joined (one copy each to zero).
pub(crate) fn join(mut ranges: Vec<Range>) -> Vec<Range> {
    ranges.sort_unstable();
    let mut out: Vec<Range> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match out.last_mut() {
            Some(last) if last.block == r.block && last.start + last.len == r.start => last.len += r.len,
            _ => out.push(r),
        }
    }
    out
}

/// What [`line`] counts since the last one: buffers placed and their bytes,
/// buffers made as before (larger than the limit, or not placed), blocks
/// made and let go, ranges whose buffer went, ranges free again, bytes
/// zeroed and the batches that did it, microseconds placing buffers.
static COUNTS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
const PLACED: usize = 0;
const PLACED_BYTES: usize = 1;
const AS_BEFORE: usize = 2;
const BLOCKS_MADE: usize = 3;
const BLOCKS_GONE: usize = 4;
const RELEASED: usize = 5;
const FREED: usize = 6;
const ZEROED_BYTES: usize = 7;
const ZERO_BATCHES: usize = 8;
const PLACED_US: usize = 9;

fn add(at: usize, n: u64) {
    COUNTS[at].fetch_add(n, Ordering::Relaxed);
}

/// Buffers placed by caller of `uav_buffer`: where, how many, bytes.
static CALLERS: Mutex<Vec<(&'static std::panic::Location<'static>, u64, u64)>> = Mutex::new(Vec::new());

fn note_caller(site: &'static std::panic::Location<'static>, bytes: u64) {
    let mut callers = CALLERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, n, all)) = callers.iter_mut().find(|(s, ..)| s.file() == site.file() && s.line() == site.line()) {
        *n += 1;
        *all += bytes;
    } else if callers.len() < 64 {
        callers.push((site, 1, bytes));
    }
}

#[cfg(windows)]
mod card {
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::AtomicU32;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    use windows::core::{GUID, HRESULT, IUnknown, Interface};

    pub(super) static ARENA: Mutex<Arena<ID3D12Heap>> = Mutex::new(Arena::new());

    pub(super) fn arena() -> std::sync::MutexGuard<'static, Arena<ID3D12Heap>> {
        ARENA.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Bytes of the buffer of zeros reused ranges are copied from.
    const ZEROS: u64 = 4 << 20;

    /// The pool's queue that zeroes reused ranges, and the batch on it.
    struct Zeroer {
        queue: ID3D12CommandQueue,
        allocator: ID3D12CommandAllocator,
        list: ID3D12GraphicsCommandList,
        fence: ID3D12Fence,
        value: u64,
        zeros: ID3D12Resource,
        /// The batch sent: its fence value, its ranges, and the placed
        /// buffers over them it copied into.
        sent: Option<(u64, Vec<Range>, Vec<ID3D12Resource>)>,
    }
    // SAFETY: D3D12 objects are free-threaded; one user at a time (the lock).
    unsafe impl Send for Zeroer {}

    /// Lock order: this, then [`ARENA`].
    static ZEROER: Mutex<Option<Zeroer>> = Mutex::new(None);

    fn make_zeroer(device: &ID3D12Device) -> windows::core::Result<Zeroer> {
        // SAFETY: plain object creation.
        unsafe {
            let queue: ID3D12CommandQueue =
                device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_COPY, ..Default::default() })?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None)?;
            list.Close()?;
            let mut zeros: Option<ID3D12Resource> = None;
            // Made zeroed (no `CREATE_NOT_ZEROED`) and resident.
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &buffer_desc(ZEROS, D3D12_RESOURCE_FLAG_NONE),
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut zeros,
            )?;
            let zeros = zeros.ok_or_else(windows::core::Error::empty)?;
            crate::host::name(&zeros, || "zeros for reused ranges of pooled buffers".into());
            Ok(Zeroer { queue, allocator, list, fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?, value: 0, zeros, sent: None })
        }
    }

    pub(super) fn buffer_desc(width: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: width.max(1),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: flags,
            ..Default::default()
        }
    }

    /// Frees the ranges of a batch the card finished zeroing; with `start`,
    /// sends the next of those the card is done with (one batch on the card
    /// at a time). `wait`: take the lock (the sweep); else try it.
    pub(super) fn advance(device: &ID3D12Device, start: bool, wait: bool) {
        let mut guard = if wait {
            ZEROER.lock().unwrap_or_else(|e| e.into_inner())
        } else {
            match ZEROER.try_lock() {
                Ok(g) => g,
                Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => return,
            }
        };
        // Done with the last batch?
        let done = guard.as_ref().is_some_and(|z| {
            // SAFETY: a plain query (all ones once the device is lost).
            z.sent.as_ref().is_some_and(|(value, ..)| unsafe { z.fence.GetCompletedValue() } >= *value)
        });
        if done && let Some((_, ranges, placed)) = guard.as_mut().and_then(|z| z.sent.take()) {
            // The placed buffers over them go before their ranges are free.
            drop(placed);
            let mut arena = arena();
            for r in &ranges {
                arena.give(*r);
            }
            drop(arena);
            add(FREED, ranges.len() as u64);
        }
        if !start || guard.as_ref().is_some_and(|z| z.sent.is_some()) {
            return;
        }
        let finished = crate::host::submissions().1;
        let now = crate::host::now_ms();
        let due = arena().due(finished, now);
        if due.is_empty() {
            return;
        }
        if !zeroing() {
            let mut arena = arena();
            for r in &due {
                arena.give(*r);
            }
            drop(arena);
            add(FREED, due.len() as u64);
            return;
        }
        if guard.is_none() {
            match make_zeroer(device) {
                Ok(z) => *guard = Some(z),
                Err(e) => {
                    static SAID: AtomicU64 = AtomicU64::new(0);
                    if SAID.fetch_add(1, Ordering::Relaxed) < 5 {
                        tracing::warn!(error = %e, "no queue to zero reused ranges of pooled buffers: they wait (VICTORY_BUFFER_POOL=1)");
                    }
                    let mut arena = arena();
                    for r in due {
                        arena.again(r, now);
                    }
                    return;
                }
            }
        }
        let Some(z) = guard.as_mut() else { return };
        let joined = join(due);
        let heaps: Vec<Option<ID3D12Heap>> = {
            let arena = arena();
            joined.iter().map(|r| arena.memory(r.block)).collect()
        };
        let mut placed = Vec::new();
        let mut sent = Vec::new();
        let mut back = Vec::new();
        let mut bytes = 0;
        // SAFETY: the allocator's last batch finished (above); the ranges are
        // free of any buffer and of any work (`due`); the placed buffers lie
        // in them alone and are kept until the batch finishes.
        let recorded = unsafe {
            z.allocator.Reset().and_then(|()| z.list.Reset(&z.allocator, None)).map(|()| {
                for (r, heap) in joined.iter().zip(heaps) {
                    let mut over: Option<ID3D12Resource> = None;
                    let made = heap.ok_or_else(windows::core::Error::empty).and_then(|heap| {
                        device.CreatePlacedResource(
                            &heap,
                            r.start,
                            &buffer_desc(r.len, D3D12_RESOURCE_FLAG_NONE),
                            D3D12_RESOURCE_STATE_COMMON,
                            None,
                            &mut over,
                        )
                    });
                    match (made, over) {
                        (Ok(()), Some(over)) => {
                            let mut at = 0;
                            while at < r.len {
                                let n = (r.len - at).min(ZEROS);
                                // Both buffers are promoted from common (and
                                // decay back when the batch ends).
                                z.list.CopyBufferRegion(&over, at, &z.zeros, 0, n);
                                at += n;
                            }
                            bytes += r.len;
                            placed.push(over);
                            sent.push(*r);
                        }
                        _ => back.push(*r),
                    }
                }
                z.list.Close()
            })
        };
        let ok = matches!(recorded, Ok(Ok(())));
        if !ok {
            back.append(&mut sent);
            placed.clear();
        }
        let list = z.list.cast::<ID3D12CommandList>();
        if list.is_err() {
            back.append(&mut sent);
            placed.clear();
        }
        if let Ok(list) = list
            && !sent.is_empty()
        {
            z.value += 1;
            // SAFETY: a closed list of this queue's type.
            let signalled = unsafe {
                z.queue.ExecuteCommandLists(&[Some(list)]);
                z.queue.Signal(&z.fence, z.value)
            };
            if signalled.is_ok() {
                add(ZEROED_BYTES, bytes);
                add(ZERO_BATCHES, 1);
                z.sent = Some((z.value, sent, placed));
            } else {
                // The fence never comes: the ranges stay out (never reused
                // while the copy may run).
                tracing::warn!("a zeroing batch of pooled buffers could not be signalled: its ranges stay taken");
            }
        }
        if !back.is_empty() {
            let mut arena = arena();
            for r in back {
                arena.again(r, now);
            }
        }
    }

    /// A new block, resident and mapped.
    fn make_block(device: &ID3D12Device) -> Option<ID3D12Heap> {
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: BLOCK,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | crate::host::not_resident(),
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        if let Err(e) = unsafe { device.CreateHeap(&desc, &mut heap) } {
            tracing::warn!(error = %e, "no block of buffer memory (VICTORY_BUFFER_POOL=1): buffers are made as before");
            crate::residency::allocation_error(&e);
            return None;
        }
        let heap = heap?;
        if let Err(e) = crate::host::resident(device, &heap).and_then(|()| crate::host::mapped(device)) {
            tracing::warn!(error = %e, "a block of buffer memory is not resident (VICTORY_BUFFER_POOL=1)");
            return None;
        }
        add(BLOCKS_MADE, 1);
        Some(heap)
    }

    /// An object the buffer holds and releases when it goes: its range
    /// waits for the card then.
    #[repr(C)]
    struct Reclaim {
        methods: &'static [*const (); 3],
        references: AtomicU32,
        range: Range,
    }

    struct Methods([*const (); 3]);
    // SAFETY: function addresses only.
    unsafe impl Sync for Methods {}

    static RECLAIM: Methods = Methods([query as *const (), add_ref as *const (), release as *const ()]);

    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        const E_NOINTERFACE: HRESULT = HRESULT(0x8000_4002_u32 as i32);
        // SAFETY: COM's arguments.
        unsafe {
            if out.is_null() {
                return HRESULT(0x8000_4003_u32 as i32);
            }
            if iid.as_ref().is_some_and(|iid| *iid == IUnknown::IID) {
                add_ref(this);
                *out = this;
                return HRESULT(0);
            }
            *out = std::ptr::null_mut();
        }
        E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: one of ours, alive while a reference to it is.
        unsafe { (*this.cast::<Reclaim>()).references.fetch_add(1, Ordering::Relaxed) + 1 }
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: as above; the last reference frees the box it was made as.
        unsafe {
            let left = (*this.cast::<Reclaim>()).references.fetch_sub(1, Ordering::AcqRel) - 1;
            if left == 0 {
                let gone = Box::from_raw(this.cast::<Reclaim>());
                // Every submission begun, and every one the title queued,
                // finishes before the range is used again (as `host::retire`).
                let after = crate::host::submissions().0 + crate::queue::queued();
                let ready = crate::host::now_ms().saturating_add(rest_ms());
                arena().release(gone.range, after, ready);
                add(RELEASED, 1);
            }
            left
        }
    }

    /// Makes `buffer` tell the pool when it goes; false: it could not.
    fn give_back_with(buffer: &ID3D12Resource, range: Range) -> bool {
        const KEY: GUID = GUID::from_u128(0x2b7c_1d4e_8f30_4a6b_b1c5_93e0_7d2f_4a18);
        let made = Box::into_raw(Box::new(Reclaim { methods: &RECLAIM.0, references: AtomicU32::new(1), range }));
        // SAFETY: a COM object of ours with one reference, which this takes
        // and drops at the end; the buffer takes its own.
        unsafe {
            let object = IUnknown::from_raw(made.cast());
            if buffer.SetPrivateDataInterface(&KEY, &object).is_err() {
                // Never given back: the range stays taken, nothing is
                // placed under a buffer that may be alive.
                std::mem::forget(object);
                return false;
            }
        }
        true
    }

    /// A buffer of `size` bytes placed in a block; `None`: made as before.
    pub(super) fn place(device: &ID3D12Device, size: u64, caller: &'static std::panic::Location<'static>) -> Option<ID3D12Resource> {
        let started = std::time::Instant::now();
        let size = size.max(1);
        if size > limit() {
            add(AS_BEFORE, 1);
            return None;
        }
        // Ranges the card finished zeroing are free first; a new batch at
        // most every 100 ms from here (and once a second from the sweep).
        static LAST: AtomicU64 = AtomicU64::new(0);
        let now = crate::host::now_ms();
        let start = now >= LAST.load(Ordering::Relaxed) + 100;
        if start {
            LAST.store(now, Ordering::Relaxed);
        }
        advance(device, start, false);
        let len = footprint(size);
        let taken = arena().take(len);
        let (range, heap) = match taken {
            Some(t) => t,
            None => {
                // A new block, made with no lock held. Not at critical
                // commit: 64 MiB for one buffer; it is made as before then.
                let may = !crate::residency::critical_commit() && arena().may_grow(now);
                let heap = if may { make_block(device) } else { None };
                let mut arena = arena();
                match heap {
                    Some(heap) => {
                        arena.add(heap);
                    }
                    None => {
                        if may {
                            arena.grow_failed(now);
                        }
                        drop(arena);
                        add(AS_BEFORE, 1);
                        return None;
                    }
                }
                match arena.take(len) {
                    Some(t) => t,
                    None => {
                        drop(arena);
                        add(AS_BEFORE, 1);
                        return None;
                    }
                }
            }
        };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: the range is no one else's and no work's (the allocator);
        // the heap lives while a range of it is taken.
        let result = unsafe {
            device.CreatePlacedResource(
                &heap,
                range.start,
                &buffer_desc(size, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS),
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut made,
            )
        };
        let Some(made) = made.filter(|_| result.is_ok()) else {
            arena().unused(range);
            add(AS_BEFORE, 1);
            return None;
        };
        let _ = give_back_with(&made, range);
        #[cfg(feature = "diagnostics")]
        {
            crate::book::made(&made, || "an unordered access buffer".into());
            crate::book::note(made.as_raw() as usize, || {
                format!(
                    "; pooled: {:#x}+{:#x} of buffer block {} {:#x}",
                    range.start,
                    range.len,
                    range.block,
                    heap.as_raw() as usize
                )
            });
        }
        add(PLACED, 1);
        add(PLACED_BYTES, size);
        note_caller(caller, size);
        add(PLACED_US, started.elapsed().as_micros() as u64);
        Some(made)
    }

    /// Once a second: frees what the card finished with and lets go of the
    /// empty blocks past those kept.
    pub(super) fn tick(device: &ID3D12Device) {
        advance(device, true, true);
        // `VICTORY_TEXTURES_FIRST=1`: no empty block kept while textures
        // picked by index wait for room on the card (off: as before).
        let keep = if crate::textures_first::squeeze() {
            0
        } else {
            spare_for(crate::residency::pressured(), crate::residency::critical_commit())
        };
        let gone = arena().trim(keep);
        add(BLOCKS_GONE, gone.len() as u64);
        drop(gone);
    }
}

/// `uav_buffer`'s buffer of `size` bytes from the pool (with the switch);
/// `None`: made as before.
#[cfg(windows)]
pub(crate) fn buffer(
    device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
    size: u64,
    caller: &'static std::panic::Location<'static>,
) -> Option<windows::Win32::Graphics::Direct3D12::ID3D12Resource> {
    if !on() {
        return None;
    }
    card::place(device, size, caller)
}

/// The once-a-second sweep (`host::sweep`); nothing with the switch off.
#[cfg(windows)]
pub(crate) fn tick() {
    if !on() {
        return;
    }
    if let Some(host) = crate::host::host() {
        card::tick(&host.device);
    }
}

/// The line, next to that of `alloc_batch` (with the switch): per frame
/// over the `frames` since the last one.
#[cfg(windows)]
pub(crate) fn line(frames: f64) {
    if !on() {
        return;
    }
    let frames = frames.max(1.0);
    let [placed, placed_bytes, as_before, made, gone, released, freed, zeroed, batches, placed_us] =
        COUNTS.each_ref().map(|c| c.swap(0, Ordering::Relaxed));
    let (blocks, spare, (live, live_bytes), (waiting, waiting_bytes), overlaps) = {
        let arena = card::arena();
        (arena.blocks(), arena.spare(), arena.live(), arena.waiting(), arena.overlaps())
    };
    let per = |n: u64| n as f64 / frames;
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    let mut callers = std::mem::take(&mut *CALLERS.lock().unwrap_or_else(|e| e.into_inner()));
    callers.sort_by(|a, b| b.1.cmp(&a.1));
    let by_caller: Vec<String> = callers
        .iter()
        .take(10)
        .map(|(site, n, bytes)| {
            let file = site.file().rsplit(['/', '\\']).next().unwrap_or(site.file());
            format!("{file}:{} {:.1}x {:.2} MB", site.line(), per(*n), mb(*bytes) / frames)
        })
        .collect();
    tracing::info!(
        "pooled unordered-access buffers per frame (VICTORY_BUFFER_POOL=1, up to {} MiB): {:.1} from the pool, {:.2} MB, \
         {:.3} ms placing them; {:.1} made as before (larger or not placed); residency calls avoided {:.1}; blocks of 64 MiB \
         {blocks} ({spare} spare; since the last line {made} made, 2 residency calls each, {gone} let go); {live} live ({:.0} MB); \
         {:.1} ranges freed, {:.1} let go by their owners; {waiting} waiting for the card ({:.0} MB; since the last line {:.1} MB \
         zeroed in {batches} batches); overlapping or twice-given ranges since the start: {overlaps} (must be 0); by caller: {}",
        limit() >> 20,
        per(placed),
        mb(placed_bytes) / frames,
        placed_us as f64 / 1e3 / frames,
        per(as_before),
        per(2 * placed),
        mb(live_bytes),
        per(freed),
        per(released),
        mb(waiting_bytes),
        mb(zeroed),
        by_caller.join(", ")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(n: &std::cell::Cell<u32>) -> u32 {
        n.set(n.get() + 1);
        n.get()
    }

    #[test]
    fn the_switch_reads_one_alone_and_the_limit_a_block_at_most() {
        assert!(!switch_of(None));
        assert!(!switch_of(Some("0")));
        assert!(!switch_of(Some("count")));
        assert!(switch_of(Some("1")));
        assert!(switch_of(Some(" 1 ")));
        assert_eq!(limit_of(None), 16 << 20);
        assert_eq!(limit_of(Some("4")), 4 << 20);
        assert_eq!(limit_of(Some("1000")), BLOCK);
        assert_eq!(limit_of(Some("x")), 16 << 20);
    }

    #[test]
    fn ranges_are_aligned_to_64_kib() {
        assert_eq!(footprint(0), ALIGN);
        assert_eq!(footprint(1), ALIGN);
        assert_eq!(footprint(ALIGN), ALIGN);
        assert_eq!(footprint(ALIGN + 1), 2 * ALIGN);
        let mut arena: Arena<u32> = Arena::new();
        arena.add(1);
        for size in [1, 256, 70_000, 1 << 20, 3 << 20 | 5, 65_536] {
            let (r, _) = arena.take(footprint(size)).unwrap();
            assert!(r.start.is_multiple_of(ALIGN), "{size}: {r:?}");
            assert!(r.len.is_multiple_of(ALIGN) && r.len >= size);
        }
        // Not a multiple, none, or more than a block: refused.
        assert!(arena.take(100).is_none());
        assert!(arena.take(0).is_none());
        assert!(arena.take(BLOCK + ALIGN).is_none());
    }

    #[test]
    fn freed_ranges_join_again() {
        let mut arena: Arena<u32> = Arena::new();
        arena.add(1);
        let (a, _) = arena.take(ALIGN).unwrap();
        let (b, _) = arena.take(2 * ALIGN).unwrap();
        let (c, _) = arena.take(ALIGN).unwrap();
        assert_eq!((a.start, b.start, c.start), (0, ALIGN, 3 * ALIGN));
        for r in [b, a, c] {
            arena.release(r, 0, 0);
        }
        let due = arena.due(0, 0);
        assert_eq!(join(due.clone()), vec![Range { block: 0, start: 0, len: 4 * ALIGN }]);
        for r in due {
            arena.give(r);
        }
        assert_eq!(arena.spare(), 1, "the block is whole again");
        assert_eq!(arena.free_bytes(), BLOCK);
        // A whole block's worth fits again at the start.
        assert_eq!(arena.take(BLOCK).unwrap().0.start, 0);
        // Only touching ranges of one block are joined.
        let r = |block, start, len| Range { block, start, len };
        assert_eq!(
            join(vec![r(1, 0, ALIGN), r(0, ALIGN, ALIGN), r(0, 3 * ALIGN, ALIGN), r(0, 0, ALIGN)]),
            vec![r(0, 0, 2 * ALIGN), r(0, 3 * ALIGN, ALIGN), r(1, 0, ALIGN)]
        );
    }

    #[test]
    fn a_range_is_reused_only_after_its_release_and_the_card() {
        let mut arena: Arena<u32> = Arena::new();
        arena.add(1);
        let (a, _) = arena.take(ALIGN).unwrap();
        // Live: never handed out again.
        let (b, _) = arena.take(ALIGN).unwrap();
        assert_ne!(a.start, b.start);
        // Released while submission 7 may run, resting until 1000.
        arena.release(a, 7, 1000);
        assert_eq!(arena.waiting(), (1, ALIGN));
        let (c, _) = arena.take(ALIGN).unwrap();
        assert_ne!(c.start, a.start, "not reused while waiting");
        assert!(arena.due(6, 5000).is_empty(), "submission 7 has not finished");
        assert!(arena.due(7, 999).is_empty(), "the rest has not passed");
        let due = arena.due(7, 1000);
        assert_eq!(due, vec![a]);
        // Due, being zeroed: still not reused.
        assert_eq!(arena.waiting(), (0, ALIGN));
        let (d, _) = arena.take(ALIGN).unwrap();
        assert_ne!(d.start, a.start, "not reused before it is zeroed");
        arena.give(a);
        assert_eq!(arena.waiting(), (0, 0));
        assert_eq!(arena.take(ALIGN).unwrap().0.start, a.start, "first fit: the lowest free range");
        // One that could not be zeroed waits again.
        arena.release(b, 0, 0);
        let due = arena.due(0, 0);
        arena.again(due[0], 50);
        assert!(arena.take(ALIGN).is_some_and(|(r, _)| r.start != b.start));
        assert_eq!(arena.due(0, 50), vec![b]);
        assert_eq!(arena.overlaps(), 0);
    }

    #[test]
    fn live_ranges_never_overlap() {
        let mut arena: Arena<u32> = Arena::new();
        let n = std::cell::Cell::new(0);
        let mut live: Vec<Range> = Vec::new();
        let mut seed = 12345u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed >> 33
        };
        for step in 0..4000u64 {
            if live.is_empty() || next() % 3 != 0 {
                let len = footprint(next() % (8 << 20));
                let r = match arena.take(len) {
                    Some((r, _)) => r,
                    None => {
                        arena.add(make(&n));
                        arena.take(len).unwrap().0
                    }
                };
                assert!(
                    live.iter().all(|q| q.block != r.block || r.start + r.len <= q.start || q.start + q.len <= r.start),
                    "{r:?} overlaps a live range"
                );
                assert!(r.start + r.len <= BLOCK);
                live.push(r);
            } else {
                let r = live.swap_remove((next() % live.len() as u64) as usize);
                arena.release(r, step, step);
            }
            for r in arena.due(step.saturating_sub(10), step) {
                arena.give(r);
            }
            // Every byte is in one place: free, live or waiting.
            let (_, live_bytes) = arena.live();
            let (_, waiting_bytes) = arena.waiting();
            assert_eq!(arena.free_bytes() + live_bytes + waiting_bytes, arena.blocks() as u64 * BLOCK);
        }
        assert_eq!(arena.overlaps(), 0);
        // A range given twice is counted, not freed twice.
        let r = live.pop().unwrap();
        arena.release(r, 0, 0);
        arena.release(r, 0, 0);
        assert_eq!(arena.overlaps(), 1);
    }

    #[test]
    fn few_empty_blocks_stay() {
        assert_eq!(spare_for(false, false), SPARE);
        assert_eq!(spare_for(true, false), 1);
        assert_eq!(spare_for(true, true), 0);
        assert_eq!(spare_for(false, true), 0);
        let mut arena: Arena<u32> = Arena::new();
        for i in 0..5 {
            arena.add(i);
        }
        // Block 0 holds live ranges, block 1 one waiting for the card.
        let (held, _) = arena.take(ALIGN).unwrap();
        let (also, _) = arena.take(BLOCK / 2).unwrap();
        let (waiting, memory) = arena.take(BLOCK / 2).unwrap();
        assert_eq!((held.block, also.block, waiting.block, memory), (0, 0, 1, 1));
        arena.release(waiting, 9, 9);
        assert_eq!(arena.trim(SPARE), vec![4], "past the spare ones");
        assert_eq!(arena.blocks(), 4);
        assert_eq!(arena.trim(0), vec![2, 3], "none spare: only empty blocks go");
        assert_eq!(arena.blocks(), 2, "never one with a live or waiting range");
        assert_eq!(arena.spare(), 0);
        for r in arena.due(9, 9) {
            arena.give(r);
        }
        assert_eq!(arena.trim(0), vec![1]);
        // A freed place is used again by the next block.
        assert_eq!(arena.add(7), 1);
        assert_eq!(arena.memory(1), Some(7));
    }

    #[test]
    fn a_failed_block_is_not_asked_for_at_once_again() {
        let mut arena: Arena<u32> = Arena::new();
        assert!(arena.may_grow(0));
        arena.grow_failed(100);
        assert!(!arena.may_grow(100 + GROWTH_BACKOFF_MS - 1));
        assert!(arena.may_grow(100 + GROWTH_BACKOFF_MS));
    }

    /// On the host: a placed buffer looks as a committed one did (width,
    /// flags, state for copies, an address), holds no reference of the
    /// pool's, and its range waits for the card when it goes; a reused
    /// range is zeroed before it is handed out again.
    #[cfg(windows)]
    #[test]
    fn a_placed_buffer_is_as_before_and_its_range_comes_back() {
        use windows::Win32::Graphics::Direct3D12::*;
        let Some(host) = crate::host::host() else { return };
        let here = std::panic::Location::caller();
        let Some(b) = card::place(&host.device, 1000, here) else { return };
        // SAFETY: plain queries of a live buffer.
        unsafe {
            let d = b.GetDesc();
            assert_eq!(d.Width, 1000);
            assert_eq!(d.Flags, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
            assert_eq!(d.Dimension, D3D12_RESOURCE_DIMENSION_BUFFER);
            assert_ne!(b.GetGPUVirtualAddress(), 0);
            assert!(b.GetGPUVirtualAddress().is_multiple_of(ALIGN));
        }
        assert_eq!(crate::host::references(&b), 1, "the pool holds no reference");
        let waiting = || card::arena().waiting().0;
        let before = waiting();
        let other = b.clone();
        drop(b);
        assert_eq!(waiting(), before);
        drop(other);
        assert_eq!(waiting(), before + 1);
        // Too large: as before.
        assert!(card::place(&host.device, limit() + 1, here).is_none());
        // SAFETY: plain query.
        assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
    }
}
