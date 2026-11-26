//! Host-memory admission for speculative texture work and reusable upload
//! storage, by what the PC has left to commit.
//!
//! Ported from codec-d/cool_fox f4b48ad (`crates/victory-gpu/src/residency.rs`,
//! GPL-3.0-or-later, as this crate). Ours adds the switch, the configurable
//! floor and the counters.
//!
//! `VICTORY_RESIDENCY=1` turns it on; off by default. Off means off: every
//! gate here gives the permissive answer then (`admit_*` and `allow_*` true;
//! `upload_refused`, `critical_commit`, `pressured` and `limited_host_ram`
//! false; `refresh` and `allocation_error` do nothing), so no caller behaves
//! differently.
//!
//! Why: on an RTX 4080 SUPER (16 GB) with 32 GB of RAM the device was
//! removed (0x887A0004) when the PC ran out of commit (355-642 MB left at
//! the crashes): NVIDIA charges the card's memory as commit of the process.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;
static PRESSURED: AtomicBool = AtomicBool::new(false);
static HEADROOM: AtomicU64 = AtomicU64::new(u64::MAX);

/// `VICTORY_RESIDENCY=1`: the gates of this module act. Off by default.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_RESIDENCY").is_some_and(|v| v == "1"))
}

/// COOL's floor for an upload (its 512 MiB), kept for its test.
#[cfg(test)]
const COOL_UPLOAD_FLOOR: u64 = 512 * MIB;
/// Ours by default: our crashes left 355-642 MB of commit, so COOL's
/// 512 MiB was marginal.
const UPLOAD_FLOOR: u64 = 1024 * MIB;
/// A new 64 MiB block of upload memory needs at least this much (COOL's).
const GROWTH_FLOOR: u64 = 1024 * MIB;
/// An upload or block for a one-shot bake (COOL's): the bake samples its
/// inputs at once and cannot be retried.
const BAKE_FLOOR: u64 = 256 * MIB;

/// The commit an upload needs left (`VICTORY_RESIDENCY_FLOOR_MB`, MiB;
/// 1024 by default). A new block needs at least as much, and at least
/// [`GROWTH_FLOOR`].
fn upload_floor() -> u64 {
    static FLOOR: OnceLock<u64> = OnceLock::new();
    *FLOOR.get_or_init(|| {
        std::env::var("VICTORY_RESIDENCY_FLOOR_MB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map_or(UPLOAD_FLOOR, |mb| mb.saturating_mul(MIB))
    })
}

fn memory_status() -> Option<MEMORYSTATUSEX> {
    // SAFETY: the API initializes the fields of a correctly sized structure.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a sized structure.
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status)
}

// The texture sweep may run for seconds inside a single submitted frame.
static NEXT_COMMIT_SAMPLE: AtomicU64 = AtomicU64::new(0);
static AVAILABLE_COMMIT: AtomicU64 = AtomicU64::new(u64::MAX);
static RETRY_UPLOAD_AT: AtomicU64 = AtomicU64::new(0);

/// What the counters of the residency line count ([`note`]).
#[derive(Clone, Copy)]
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) enum Count {
    /// `E_OUTOFMEMORY` from the host.
    OutOfMemory,
    /// Texture passes stopped at the gate before a slot is made.
    DeferredGate,
    /// Texture passes stopped because a slot's staging was deferred.
    DeferredStaging,
    /// New staging blocks refused (`pool::staging`).
    RefusedPool,
    /// Staging buffers of their own refused (`texture::staging`).
    RefusedTexture,
    /// Uploads ahead refused (`texture::ahead`).
    RefusedAhead,
    /// Blocks not asked of the host while a failed one backs off (`pool`).
    GrowBackoff,
    /// Empty blocks let go by the once-a-second sweep: textures, staging.
    ReclaimedTextures,
    ReclaimedStaging,
    /// Spare scratch chunks dropped under pressure, and their bytes.
    ChunksTrimmed,
    ChunkBytesTrimmed,
    /// Card copies of title buffers refused at critical commit.
    CardRefused,
}

#[cfg(feature = "diagnostics")]
const COUNTS: usize = Count::CardRefused as usize + 1;
#[cfg(feature = "diagnostics")]
static COUNTED: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
/// When the last `E_OUTOFMEMORY` came (`coarse_ms`; 0: none).
#[cfg(feature = "diagnostics")]
static LAST_OOM_MS: AtomicU64 = AtomicU64::new(0);

/// Counts `n` of `what` for the residency line (diagnostics builds only).
#[cfg_attr(not(feature = "diagnostics"), allow(unused_variables))]
pub(crate) fn note(what: Count, n: u64) {
    #[cfg(feature = "diagnostics")]
    COUNTED[what as usize].fetch_add(n, Ordering::Relaxed);
}

pub(crate) fn allocation_error(error: &windows::core::Error) {
    if !on() {
        return;
    }
    if error.code() == windows::Win32::Foundation::E_OUTOFMEMORY {
        let now = crate::host::coarse_ms();
        RETRY_UPLOAD_AT.fetch_max(now.saturating_add(500), Ordering::Relaxed);
        note(Count::OutOfMemory, 1);
        #[cfg(feature = "diagnostics")]
        LAST_OOM_MS.store(now.max(1), Ordering::Relaxed);
    }
}

thread_local! {
    static STAGING_DEFERRED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A speculative upload found no staging (set only with the switch on).
pub(crate) fn note_staging_deferred() {
    STAGING_DEFERRED.set(true);
}

pub(crate) fn take_staging_deferred() -> bool {
    STAGING_DEFERRED.replace(false)
}

/// Within 500 ms of an `E_OUTOFMEMORY` ([`allocation_error`]).
pub(crate) fn upload_refused() -> bool {
    on() && crate::host::coarse_ms() < RETRY_UPLOAD_AT.load(Ordering::Relaxed)
}

fn sample_commit(now: u64) -> u64 {
    let next = NEXT_COMMIT_SAMPLE.load(Ordering::Relaxed);
    if now >= next
        && NEXT_COMMIT_SAMPLE
            .compare_exchange(next, now.saturating_add(32), Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        && let Some(status) = memory_status()
    {
        AVAILABLE_COMMIT.store(status.ullAvailPageFile, Ordering::Relaxed);
    }
    AVAILABLE_COMMIT.load(Ordering::Relaxed)
}

fn has_upload_reserve(commit: u64, bake: bool, floor: u64) -> bool {
    // Keep a protective floor against Rust/game OOM aborts without starving
    // bindless world textures or one-shot ped decoration bakes when steady-state
    // commit headroom sits in the 1-4 GiB range on 32 GiB hosts.
    commit >= if bake { BAKE_FLOOR } else { floor }
}

fn has_growth_reserve(commit: u64, bake: bool, floor: u64) -> bool {
    // Growing a fresh 64 MiB upload block for speculative bindless prefetch
    // requires more headroom than reusing slices already committed inside the
    // staging pool.
    commit >= if bake { BAKE_FLOOR } else { floor.max(GROWTH_FLOOR) }
}

/// Leave commit for game allocations and submissions already in flight while
/// still letting bindless textures and one-shot material bakes upload.
pub(crate) fn admit_texture_pass(bake: bool) -> bool {
    if !on() {
        return true;
    }
    let now = crate::host::coarse_ms();
    if now < RETRY_UPLOAD_AT.load(Ordering::Relaxed) {
        return false;
    }
    has_upload_reserve(sample_commit(now), bake, upload_floor())
}

/// Whether the staging allocator may commit a brand-new OS upload buffer
/// (reusing existing free ranges in already-committed pool blocks stays open
/// whenever `admit_texture_pass` is true).
pub(crate) fn allow_staging_growth(bake: bool) -> bool {
    if !on() {
        return true;
    }
    let now = crate::host::coarse_ms();
    if now < RETRY_UPLOAD_AT.load(Ordering::Relaxed) {
        return false;
    }
    has_growth_reserve(sample_commit(now), bake, upload_floor())
}

/// A PC with 32 GiB of RAM or less (true on the RTX 4080 SUPER PC).
pub(crate) fn limited_host_ram() -> bool {
    static LIMITED: OnceLock<bool> = OnceLock::new();
    on() && *LIMITED.get_or_init(|| memory_status().is_some_and(|s| s.ullTotalPhys <= 32 * GIB))
}

fn next_pressure(was: bool, physical: u64, commit: u64) -> bool {
    if was {
        physical < 5 * GIB || commit < 6 * GIB
    } else {
        physical <= 3 * GIB || commit <= 4 * GIB
    }
}

/// Called by the once-per-second submission sweep. A failed sample keeps the last good state.
pub(crate) fn refresh() {
    if !on() {
        return;
    }
    let Some(status) = memory_status() else { return };
    let (physical, commit) = (status.ullAvailPhys, status.ullAvailPageFile);
    HEADROOM.store(physical.min(commit), Ordering::Relaxed);
    let was = pressured();
    let pressure = next_pressure(was, physical, commit);
    if pressure != was {
        PRESSURED.store(pressure, Ordering::Relaxed);
        if pressure {
            tracing::warn!(
                pid = std::process::id(),
                frame = crate::frame::current(),
                physical_free_mib = physical >> 20,
                available_commit_mib = commit >> 20,
                buffer_mirror_span_mib = crate::shadow::live_span_bytes() >> 20,
                texture_staging_mib = crate::texture::live_staging_bytes() >> 20,
                spare_scratch_mib = crate::host::ALIVE[4].load(Ordering::Relaxed) >> 20,
                game_filled_gpu_texture_mib = crate::resource::KINDS[1].load(Ordering::Relaxed) >> 20,
                "host memory pressure: limiting texture prefetch and idle upload storage"
            );
        } else {
            tracing::info!(physical_free_mib = physical >> 20, available_commit_mib = commit >> 20, "host memory pressure cleared");
        }
    }
}

/// The less of free physical memory and commit left, as the last
/// [`refresh`] found it.
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) fn headroom() -> Option<u64> {
    let bytes = HEADROOM.load(Ordering::Relaxed);
    (bytes != u64::MAX).then_some(bytes)
}

pub(crate) fn pressured() -> bool {
    on() && PRESSURED.load(Ordering::Relaxed)
}

/// True when OS commit headroom is critically low (< 1.5 GiB) or an allocation
/// just failed with `E_OUTOFMEMORY`, requiring emergency throttling.
pub(crate) fn critical_commit() -> bool {
    if !on() {
        return false;
    }
    let now = crate::host::coarse_ms();
    now < RETRY_UPLOAD_AT.load(Ordering::Relaxed) || sample_commit(now) < 1536 * MIB
}

/// A soft per-frame admission limit. A single texture can cross it. The
/// queue retains unserved slots so they can be retried on later frames.
pub(crate) fn prefetch_limit(bytes: u64, pressure: bool, critical: bool, limited: bool, staging: u64) -> u64 {
    if critical {
        bytes.min(16 << 20)
    } else if pressure || (limited && staging >= GIB) {
        bytes.min(64 << 20)
    } else {
        bytes
    }
}

/// The residency line of the memory lines (`copystat`), with the switch on.
#[cfg(feature = "diagnostics")]
pub(crate) fn log() {
    if !on() {
        return;
    }
    let mb = |v: u64| v >> 20;
    let c = |what: Count| COUNTED[what as usize].load(Ordering::Relaxed);
    let now = crate::host::coarse_ms();
    let commit = sample_commit(now);
    let last_oom = match LAST_OOM_MS.load(Ordering::Relaxed) {
        0 => "never".to_owned(),
        at => format!("{:.1} s ago", now.saturating_sub(at) as f64 / 1e3),
    };
    tracing::info!(
        "residency (VICTORY_RESIDENCY=1, floor {} MB): pressured {}, critical {}; headroom {} MB, commit left {} MB; \
         out-of-memory errors {} (the last {}); slots deferred: {} at the gate, {} for staging; growth refused: \
         {} pool blocks, {} texture staging, {} uploads ahead; grow backoffs {}; blocks reclaimed: {} of textures, \
         {} of staging; scratch chunks trimmed {} ({} MB); card copies refused {}; live: staging {} MB, card spans {} MB, \
         spare scratch {} MB, title-filled textures {} MB",
        mb(upload_floor()),
        pressured(),
        critical_commit(),
        headroom().map_or(-1, |h| mb(h) as i64),
        if commit == u64::MAX { -1 } else { mb(commit) as i64 },
        c(Count::OutOfMemory),
        last_oom,
        c(Count::DeferredGate),
        c(Count::DeferredStaging),
        c(Count::RefusedPool),
        c(Count::RefusedTexture),
        c(Count::RefusedAhead),
        c(Count::GrowBackoff),
        c(Count::ReclaimedTextures),
        c(Count::ReclaimedStaging),
        c(Count::ChunksTrimmed),
        mb(c(Count::ChunkBytesTrimmed)),
        c(Count::CardRefused),
        mb(crate::texture::live_staging_bytes()),
        mb(crate::shadow::live_span_bytes()),
        mb(crate::host::ALIVE[4].load(Ordering::Relaxed)),
        mb(crate::resource::KINDS[1].load(Ordering::Relaxed)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ported from codec-d/cool_fox f4b48ad (with COOL's 512 MiB floor
    // passed in; ours is 1024 MiB by default, asserted after).
    #[test]
    fn bake_and_lookahead_leave_room_for_live_game_allocations() {
        for (commit, bake, lookahead, growth) in [
            (128 * MIB, false, false, false),
            (256 * MIB, true, false, false),
            (512 * MIB, true, true, false),
            (768 * MIB, true, true, false),
            (1024 * MIB, true, true, true),
        ] {
            assert_eq!(has_upload_reserve(commit, true, COOL_UPLOAD_FLOOR), bake);
            assert_eq!(has_upload_reserve(commit, false, COOL_UPLOAD_FLOOR), lookahead);
            assert_eq!(has_growth_reserve(commit, false, COOL_UPLOAD_FLOOR), growth);
        }
        // Ours: an upload needs 1 GiB left, a bake still 256 MiB, and a raised
        // floor raises the growth floor with it.
        assert!(!has_upload_reserve(768 * MIB, false, UPLOAD_FLOOR));
        assert!(has_upload_reserve(1024 * MIB, false, UPLOAD_FLOOR));
        assert!(has_upload_reserve(256 * MIB, true, UPLOAD_FLOOR));
        assert!(!has_growth_reserve(1536 * MIB, false, 2048 * MIB));
        assert!(has_growth_reserve(2048 * MIB, false, 2048 * MIB));
    }

    // Ported from codec-d/cool_fox f4b48ad.
    #[test]
    fn either_constraint_enters_pressure_and_both_must_recover() {
        assert!(next_pressure(false, 12 * GIB, 4 * GIB));
        assert!(next_pressure(false, 3 * GIB, 16 * GIB));
        assert!(next_pressure(true, 4 * GIB, 7 * GIB));
        assert!(next_pressure(true, 6 * GIB, 5 * GIB));
        assert!(!next_pressure(true, 5 * GIB, 6 * GIB));
        assert!(!next_pressure(false, 4 * GIB, 5 * GIB));
    }

    // Ported from codec-d/cool_fox f4b48ad.
    #[test]
    fn prefetch_respects_existing_budgets_and_resumes_after_recovery() {
        assert_eq!(prefetch_limit(512 << 20, false, false, true, GIB), 64 << 20);
        assert_eq!(prefetch_limit(512 << 20, false, false, true, GIB - 1), 512 << 20);
        assert_eq!(prefetch_limit(512 << 20, false, false, false, 2 * GIB), 512 << 20);
        assert_eq!(prefetch_limit(0, true, true, false, 0), 0);
        assert_eq!(prefetch_limit(8 << 20, true, true, false, 0), 8 << 20);
        assert_eq!(prefetch_limit(512 << 20, true, false, false, 0), 64 << 20);
        assert_eq!(prefetch_limit(512 << 20, true, true, false, 0), 16 << 20);
        assert_eq!(prefetch_limit(192 << 20, false, false, false, 0), 192 << 20);
    }

    /// With the switch off (the default) every gate is permissive.
    #[test]
    fn off_means_off() {
        if on() {
            return;
        }
        assert!(admit_texture_pass(false) && admit_texture_pass(true));
        assert!(allow_staging_growth(false) && allow_staging_growth(true));
        assert!(!upload_refused() && !critical_commit() && !pressured() && !limited_host_ram());
        refresh();
        allocation_error(&windows::core::Error::from(windows::Win32::Foundation::E_OUTOFMEMORY));
        assert!(!upload_refused() && !pressured() && headroom().is_none());
        assert!(!take_staging_deferred());
    }
}
