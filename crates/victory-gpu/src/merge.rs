//! Consecutive indirect executions merged into one host `ExecuteIndirect`
//! (`VICTORY_INDIRECT_MERGE=1`; off by default, and then nothing here is used
//! but one test of a flag before each use of a host list).
//!
//! Why (measured 2026-11-26, per-command card time of a gameplay frame): the
//! title's 4,794 indirect executions a frame, each one record and one host
//! `ExecuteIndirect`, took 6.2 microseconds each, 29.6 ms of the 46.7 ms of
//! card time the title's commands had. Most are mesh dispatches the title
//! issues one record a call, from the next slot of one argument buffer.
//!
//! What is merged, and why it is the same work: executions of one record
//! without a count buffer, clamped in one batch (`crate::indirect::batch`),
//! whose records lie in consecutive places of the batch's scratch buffer, of
//! the same kind and host pipeline, with nothing recorded into the host list
//! between them. That last condition is kept by construction: an execution
//! is not recorded when it is made but kept back ([`Pending`]) in the host
//! list's [`Recorder`], and any use of the host list (every command, of the
//! title's or ours, goes through [`Recorder`]'s `Deref`) records it first.
//! Only the binding of the next execution sets nothing on the list while it
//! may join: what it would set again with the same value is left out (it is
//! set already), and the root words of the translated shaders (the user
//! data, `crate::draw::State::bind`) are held back. If they agree with the
//! first execution's, the record joins as it is; if they differ in at most
//! [`crate::indirect::batch::TAIL_MOST`] words, the batch's pass writes those
//! words just before each record (its "tail", in the unused end of the slot
//! before) and the merged execution's command signature sets them before
//! each record (`D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT`). Anything else that
//! would be set ends the merge before it is set. The records are the clamped
//! ones: the batch's pass runs before all of them, as before.
//!
//! `VICTORY_INDIRECT_MERGE=2`: only executions whose root words agree are
//! merged (no words in the signature; the batch's pass is the usual one).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

macro_rules! once {
    ($($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::warn!($($arg)*));
    }};
}

/// 0: off; 1: merged, with differing root words carried per record; 2:
/// merged where the root words agree.
pub(crate) fn mode() -> u8 {
    static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("VICTORY_INDIRECT_MERGE").as_deref().map(str::trim) {
        Ok("1") => 1,
        Ok("2") => 2,
        _ => 0,
    })
}

/// Whether executions are merged.
pub(crate) fn on() -> bool {
    mode() != 0
}

/// Whether merged executions may carry differing root words, so batches are
/// made with room for tails (`crate::indirect::open_batch`).
pub(crate) fn tails() -> bool {
    mode() == 1
}

/// The most root words a record may carry.
pub(crate) fn words_most() -> u32 {
    if tails() { crate::indirect::batch::TAIL_MOST } else { 0 }
}

/// The most records in one merged execution (a batch has no more jobs).
pub(crate) const MOST: u32 = crate::indirect::batch::JOBS;

/// Root words each record of a merged execution sets: root parameter, first
/// word, words.
pub(crate) type Range = (u32, u32, u32);

/// Another number for each execution kept back.
pub(crate) fn next_token() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// An execution kept back, and those merged into it.
pub(crate) struct Pending {
    pub(crate) token: u64,
    /// The signature of the first record alone (as recorded without merging).
    pub(crate) single: ID3D12CommandSignature,
    /// The batch's scratch buffer, and the place of the first record in it.
    pub(crate) scratch: ID3D12Resource,
    pub(crate) first: u64,
    pub(crate) count: u32,
    /// From two records on: the merged signature (records
    /// [`crate::indirect::batch::SLOT`] bytes apart) and the root words it
    /// reads before each record.
    pub(crate) merged: Option<(ID3D12CommandSignature, u32)>,
}

/// A host command list, through which every use of it goes: a use first
/// records the indirect execution kept back ([`Pending`]), if there is one.
pub(crate) struct Recorder {
    list: ID3D12GraphicsCommandList,
    waiting: AtomicBool,
    pending: Mutex<Option<Pending>>,
}

impl std::ops::Deref for Recorder {
    type Target = ID3D12GraphicsCommandList;

    fn deref(&self) -> &ID3D12GraphicsCommandList {
        if self.waiting.load(Ordering::Relaxed) {
            self.flush_merged();
        }
        &self.list
    }
}

impl Recorder {
    pub(crate) fn new(list: ID3D12GraphicsCommandList) -> Recorder {
        Recorder { list, waiting: AtomicBool::new(false), pending: Mutex::new(None) }
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Option<Pending>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Records the execution kept back, if any.
    pub(crate) fn flush_merged(&self) {
        let Some(p) = self.pending().take() else {
            self.waiting.store(false, Ordering::Relaxed);
            return;
        };
        self.waiting.store(false, Ordering::Relaxed);
        issue(&self.list, &p);
    }

    /// Keeps `p` back, after recording the one kept back before.
    pub(crate) fn defer(&self, p: Pending) {
        self.flush_merged();
        *self.pending() = Some(p);
        self.waiting.store(true, Ordering::Relaxed);
    }

    /// The token of the execution kept back.
    pub(crate) fn pending_token(&self) -> Option<u64> {
        if !self.waiting.load(Ordering::Relaxed) {
            return None;
        }
        self.pending().as_ref().map(|p| p.token)
    }

    /// One more record for the execution kept back as `token` (the next
    /// place after its last one); `merged` is its signature, given with the
    /// second record. False if it is not kept back any more.
    pub(crate) fn join(&self, token: u64, merged: Option<(ID3D12CommandSignature, u32)>) -> bool {
        let mut pending = self.pending();
        let Some(p) = pending.as_mut().filter(|p| p.token == token && p.count < MOST) else {
            return false;
        };
        if p.count == 1 {
            let Some(m) = merged else { return false };
            p.merged = Some(m);
        }
        p.count += 1;
        true
    }

    /// Whether an execution is kept back.
    pub(crate) fn waiting(&self) -> bool {
        self.waiting.load(Ordering::Relaxed)
    }

    /// Forgets the execution kept back (the list is reset).
    pub(crate) fn discard(&self) {
        if self.pending().take().is_some() {
            once!("an indirect execution kept back to be merged was still there when its list was reset: dropped");
        }
        self.waiting.store(false, Ordering::Relaxed);
    }
}

/// Records `p` into `list`.
fn issue(list: &ID3D12GraphicsCommandList, p: &Pending) {
    // SAFETY: an open list (executions are kept back only while it is
    // recorded, and recorded before it closes); the scratch buffer is the
    // list's and readable as arguments, as when the execution was kept back
    // (whatever moves it records this first); signatures live in caches.
    unsafe {
        match &p.merged {
            Some((signature, words)) if p.count > 1 => {
                list.ExecuteIndirect(signature, p.count, &p.scratch, p.first - 4 * u64::from(*words), None, 0);
            }
            _ => list.ExecuteIndirect(&p.single, 1, &p.scratch, p.first, None, 0),
        }
    }
    #[cfg(feature = "diagnostics")]
    {
        let records = if p.merged.is_some() { p.count } else { 1 };
        COUNTS[CALLS].fetch_add(1, Ordering::Relaxed);
        COUNTS[RECORDS].fetch_add(u64::from(records), Ordering::Relaxed);
    }
}

/// The ranges of root words in which `mine` differs from `base` (root
/// parameter and its words, in the same order), one per parameter. `None`
/// if they are not words of the same parameters.
pub(crate) fn ranges(base: &[(u32, &[u32])], mine: &[(u32, &[u32])]) -> Option<Vec<Range>> {
    if base.len() != mine.len() {
        return None;
    }
    let mut out = Vec::new();
    for (i, ((p, a), (q, b))) in base.iter().zip(mine).enumerate() {
        if p != q || a.len() != b.len() || base[..i].iter().any(|(r, _)| r == p) {
            return None;
        }
        let mut differ = (0..a.len()).filter(|&k| a[k] != b[k]);
        if let Some(lo) = differ.next() {
            let hi = differ.last().unwrap_or(lo);
            out.push((*p, lo as u32, (hi - lo + 1) as u32));
        }
    }
    Some(out)
}

/// Whether `mine` differs from `base` only inside `ranges`.
pub(crate) fn within(ranges: &[Range], base: &[(u32, &[u32])], mine: &[(u32, &[u32])]) -> bool {
    let Some(needed) = self::ranges(base, mine) else {
        return false;
    };
    needed.iter().all(|&(p, lo, n)| {
        ranges.iter().any(|&(q, from, m)| q == p && from <= lo && lo + n <= from + m)
    })
}

/// The words of `ranges`, in order, as `values` has them.
pub(crate) fn tail_words(ranges: &[Range], values: &[(u32, &[u32])]) -> Vec<u32> {
    let mut out = Vec::new();
    for &(p, lo, n) in ranges {
        if let Some((_, v)) = values.iter().find(|(q, _)| *q == p) {
            out.extend_from_slice(&v[lo as usize..(lo + n) as usize]);
        }
    }
    out
}

/// The words `ranges` set.
pub(crate) fn words(ranges: &[Range]) -> u32 {
    ranges.iter().map(|r| r.2).sum()
}

/// The command signature of records of `kind` (PC numbering)
/// [`crate::indirect::batch::SLOT`] bytes apart, each set the root words of
/// `ranges` before it (then under `root`), made once.
pub(crate) fn signature(kind: u32, root: &ID3D12RootSignature, ranges: &[Range]) -> Option<ID3D12CommandSignature> {
    type Key = (u32, usize, Vec<Range>);
    static MADE: Mutex<Vec<(Key, Option<ID3D12RootSignature>, ID3D12CommandSignature)>> = Mutex::new(Vec::new());
    // Kept with it: a root signature at the same address is the same one.
    let root = (!ranges.is_empty()).then(|| root.clone());
    let key = (kind, root.as_ref().map_or(0, |r| r.as_raw() as usize), ranges.to_vec());
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, _, s)) = made.iter().find(|(k, _, _)| *k == key) {
        return Some(s.clone());
    }
    let device = &crate::host::host()?.device;
    match signature_on(device, kind, root.as_ref(), ranges) {
        Ok(s) => {
            made.push((key, root, s.clone()));
            Some(s)
        }
        Err(e) => {
            once!(error = %e, kind, ?ranges, "merged indirect signature refused: such executions are not merged");
            None
        }
    }
}

/// [`signature`] on `device`, not kept.
pub(crate) fn signature_on(
    device: &ID3D12Device,
    kind: u32,
    root: Option<&ID3D12RootSignature>,
    ranges: &[Range],
) -> windows::core::Result<ID3D12CommandSignature> {
    let mut arguments: Vec<D3D12_INDIRECT_ARGUMENT_DESC> = ranges
        .iter()
        .map(|&(param, first, n)| D3D12_INDIRECT_ARGUMENT_DESC {
            Type: D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT,
            Anonymous: D3D12_INDIRECT_ARGUMENT_DESC_0 {
                Constant: D3D12_INDIRECT_ARGUMENT_DESC_0_1 {
                    RootParameterIndex: param,
                    DestOffsetIn32BitValues: first,
                    Num32BitValuesToSet: n,
                },
            },
        })
        .collect();
    arguments.push(D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE(kind as i32), ..Default::default() });
    let desc = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: crate::indirect::batch::SLOT,
        NumArgumentDescs: arguments.len() as u32,
        pArgumentDescs: arguments.as_ptr(),
        NodeMask: 0,
    };
    let mut signature: Option<ID3D12CommandSignature> = None;
    // SAFETY: the description and its arguments live through the call; a
    // root signature where the signature sets root words.
    unsafe { device.CreateCommandSignature(&desc, root.filter(|_| !ranges.is_empty()), &mut signature)? };
    signature.ok_or_else(windows::core::Error::empty)
}

/// Why an execution did not join the one before it (diagnostics).
#[derive(Clone, Copy)]
pub(crate) enum Why {
    /// Something was recorded between, or there was none to join.
    Between = 0,
    /// Another kind, pipeline or batch.
    Other = 1,
    /// Its record is not in the next place.
    NotNext = 2,
    /// Its root words differ in more words than a record may carry.
    Words = 3,
    /// A tail could not be written (the record's place has another one,
    /// or is the first of its buffer).
    Tail = 4,
    /// The merged execution has [`MOST`] records.
    Full = 5,
}

#[cfg(feature = "diagnostics")]
const SEEN: usize = 0;
#[cfg(feature = "diagnostics")]
const MERGED: usize = 1;
#[cfg(feature = "diagnostics")]
const CALLS: usize = 2;
#[cfg(feature = "diagnostics")]
const RECORDS: usize = 3;
/// Executions seen, merged into the one before, host calls, the records of
/// those calls; then why executions did not join ([`Why`]).
#[cfg(feature = "diagnostics")]
static COUNTS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// An indirect execution that ran on the host while merging is on
/// (`merged`: it joined the one before it).
pub(crate) fn seen(_merged: bool) {
    #[cfg(feature = "diagnostics")]
    {
        COUNTS[SEEN].fetch_add(1, Ordering::Relaxed);
        if _merged {
            COUNTS[MERGED].fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// An execution recorded as before (not one that may be merged), while
/// merging is on: one call of one record.
pub(crate) fn direct() {
    #[cfg(feature = "diagnostics")]
    {
        COUNTS[CALLS].fetch_add(1, Ordering::Relaxed);
        COUNTS[RECORDS].fetch_add(1, Ordering::Relaxed);
    }
}

/// Why an execution did not join the one before it.
pub(crate) fn why(_why: Why) {
    #[cfg(feature = "diagnostics")]
    COUNTS[4 + _why as usize].fetch_add(1, Ordering::Relaxed);
}

/// The five-second line (diagnostics): per frame since the last one.
#[cfg(feature = "diagnostics")]
pub(crate) fn line() {
    if !on() {
        return;
    }
    static FRAME: AtomicU64 = AtomicU64::new(0);
    let now = crate::frame::current();
    let frames = now.saturating_sub(FRAME.swap(now, Ordering::Relaxed)).max(1) as f64;
    let c: [u64; 10] = std::array::from_fn(|i| COUNTS[i].swap(0, Ordering::Relaxed));
    let per = |n: u64| n as f64 / frames;
    tracing::info!(
        "indirect executions merged (VICTORY_INDIRECT_MERGE={}), per frame: {:.0} seen, {:.0} merged into the one before, \
         {:.0} host ExecuteIndirect calls for them, {:.2} records a call; not merged: {:.0} something recorded between \
         (or none before), {:.0} other kind, pipeline or batch, {:.0} not the next record, {:.0} root words differ in \
         more than {} words, {:.0} tail taken, {:.0} full",
        mode(),
        per(c[SEEN]),
        per(c[MERGED]),
        per(c[CALLS]),
        c[RECORDS] as f64 / c[CALLS].max(1) as f64,
        per(c[4]),
        per(c[5]),
        per(c[6]),
        per(c[7]),
        words_most(),
        per(c[8]),
        per(c[9]),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_words_that_differ() {
        let (a, b, c) = ([1u32, 2, 3, 4], [9u32, 9], [1u32, 7, 3, 8]);
        let base: [(u32, &[u32]); 2] = [(2, &a), (5, &b)];
        assert_eq!(ranges(&base, &base), Some(vec![]));
        let mine: [(u32, &[u32]); 2] = [(2, &c), (5, &b)];
        assert_eq!(ranges(&base, &mine), Some(vec![(2, 1, 3)]));
        assert_eq!(tail_words(&[(2, 1, 3)], &mine), vec![7, 3, 8]);
        assert_eq!(tail_words(&[(2, 1, 3)], &base), vec![2, 3, 4]);
        assert!(within(&[(2, 1, 3)], &base, &mine));
        assert!(within(&[(2, 0, 4)], &base, &mine));
        assert!(!within(&[(2, 1, 2)], &base, &mine));
        assert!(!within(&[(5, 0, 2)], &base, &mine));
        // Other parameters, other lengths, a parameter twice: not comparable.
        let other: [(u32, &[u32]); 2] = [(3, &c), (5, &b)];
        assert_eq!(ranges(&base, &other), None);
        let shorter: [(u32, &[u32]); 1] = [(2, &c)];
        assert_eq!(ranges(&base, &shorter), None);
        let twice: [(u32, &[u32]); 2] = [(2, &a), (2, &a)];
        assert_eq!(ranges(&twice, &twice), None);
        assert_eq!(words(&[(2, 1, 3), (5, 0, 1)]), 4);
    }
}
