//! Where a running process's committed memory is (2026-11-26).
//!
//!   memmap <pid> [title_low_hex title_high_hex]
//!
//! Walks the address space with VirtualQueryEx and asks the working set
//! (QueryWorkingSetEx) which pages are in memory. Committed memory is
//! summed by type (private / mapped / image), by whether it lies in the
//! title's address range (default 0x1_0000_0000..0x100_0000_0000), by
//! protection, and by region size; plus the largest regions. Read-only:
//! the process is only queried.

use std::collections::BTreeMap;
use windows_sys::Win32::Foundation::{CloseHandle, FALSE};
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::ProcessStatus::{K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_INFORMATION};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ};

const PAGE: usize = 4096;

#[derive(Default, Clone, Copy)]
struct Sum {
    regions: u64,
    committed: u64,
    resident: u64,
}

impl Sum {
    fn add(&mut self, c: u64, r: u64) {
        self.regions += 1;
        self.committed += c;
        self.resident += r;
    }
}

fn mb(b: u64) -> u64 {
    b >> 20
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let pid: u32 = args.get(1).and_then(|s| s.parse().ok()).expect("usage: memmap <pid> [low high]");
    let low = args.get(2).and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok()).unwrap_or(0x1_0000_0000);
    let high = args.get(3).and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok()).unwrap_or(0x100_0000_0000);
    let process = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, FALSE, pid) };
    assert!(!process.is_null(), "cannot open the process");
    let mut by_kind: BTreeMap<String, Sum> = BTreeMap::new();
    let mut biggest: Vec<(u64, u64, u64, String)> = Vec::new();
    let mut at: usize = 0;
    let mut total = Sum::default();
    loop {
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        let n = unsafe { VirtualQueryEx(process, at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if n == 0 {
            break;
        }
        let base = info.BaseAddress as usize;
        let size = info.RegionSize;
        if info.State == MEM_COMMIT {
            // Residency, page by page, in batches.
            let pages = size / PAGE;
            let mut resident = 0u64;
            let mut i = 0;
            while i < pages {
                let batch = (pages - i).min(65_536);
                let mut ws: Vec<PSAPI_WORKING_SET_EX_INFORMATION> = (0..batch)
                    .map(|k| {
                        let mut w: PSAPI_WORKING_SET_EX_INFORMATION = unsafe { std::mem::zeroed() };
                        w.VirtualAddress = (base + (i + k) * PAGE) as *mut _;
                        w
                    })
                    .collect();
                let ok = unsafe { K32QueryWorkingSetEx(process, ws.as_mut_ptr().cast(), (batch * size_of::<PSAPI_WORKING_SET_EX_INFORMATION>()) as u32) };
                if ok != 0 {
                    resident += ws.iter().filter(|w| unsafe { w.VirtualAttributes.Flags } & 1 != 0).count() as u64 * PAGE as u64;
                }
                i += batch;
            }
            let kind = match info.Type {
                MEM_PRIVATE => "private",
                MEM_MAPPED => "mapped",
                MEM_IMAGE => "image",
                _ => "other",
            };
            let place = if (base as u64) >= low && (base as u64) < high { "title range" } else { "host" };
            let protect = match info.Protect & 0xff {
                PAGE_READWRITE => "rw",
                PAGE_READONLY => "r",
                PAGE_NOACCESS => "noaccess",
                PAGE_EXECUTE_READ => "rx",
                PAGE_EXECUTE_READWRITE => "rwx",
                PAGE_WRITECOPY => "wc",
                _ => "other",
            };
            let guard = match (info.Protect & PAGE_GUARD != 0, info.Protect & PAGE_WRITECOMBINE != 0, info.Protect & PAGE_NOCACHE != 0) {
                (true, _, _) => "+guard",
                (_, true, _) => "+writecombine",
                (_, _, true) => "+nocache",
                _ => "",
            };
            let bucket = match size {
                s if s < 1 << 20 => "<1MB",
                s if s < 16 << 20 => "1-16MB",
                s if s < 256 << 20 => "16-256MB",
                _ => ">=256MB",
            };
            let c = size as u64;
            total.add(c, resident);
            by_kind.entry(format!("{place:11} {kind:7}")).or_default().add(c, resident);
            by_kind.entry(format!("{place:11} {kind:7} {protect}{guard}")).or_default().add(c, resident);
            by_kind.entry(format!("{place:11} {kind:7} size {bucket}")).or_default().add(c, resident);
            if guard == "+writecombine" {
                by_kind.entry(format!("WC region of {:>6} KB", size >> 10)).or_default().add(c, resident);
            }
            biggest.push((c, resident, base as u64, format!("{place} {kind} {protect}{guard} alloc base {:#x}", info.AllocationBase as usize)));
        }
        at = base + size;
        if at == 0 {
            break;
        }
    }
    unsafe { CloseHandle(process) };
    println!("committed {} MB, of it in memory {} MB, in {} regions", mb(total.committed), mb(total.resident), total.regions);
    println!("{:<44} {:>8} {:>10} {:>10}", "kind", "regions", "commit MB", "in mem MB");
    for (k, s) in &by_kind {
        println!("{k:<44} {:>8} {:>10} {:>10}", s.regions, mb(s.committed), mb(s.resident));
    }
    biggest.sort_by(|a, b| b.0.cmp(&a.0));
    println!("largest committed regions:");
    for (c, r, base, what) in biggest.iter().take(25) {
        println!("  {base:#014x} {:>7} MB ({:>7} MB in memory) {what}", mb(*c), mb(*r));
    }
}
