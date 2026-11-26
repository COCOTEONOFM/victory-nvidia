//! What CPU memory type the driver gives each kind of mappable D3D12 buffer
//! (2026-11-26), and how fast the CPU reads and writes it.
//!
//! The runtime keeps its host copies of title memory in custom heaps asked
//! for as WRITE_BACK in the PC's memory (pool L0), and reads them back on the
//! CPU (compares, copy-back). If a driver maps them write-combined, every CPU
//! read of them is uncached. Standalone, its own device; nothing of the
//! game's is touched.

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows_sys::Win32::System::Memory as mem;

const SIZE: usize = 64 << 20;

fn desc(size: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    }
}

fn protect(at: *const u8) -> String {
    let mut info: mem::MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    unsafe { mem::VirtualQuery(at.cast(), &mut info, size_of_val(&info)) };
    let p = info.Protect;
    format!(
        "protect {p:#x}{}{} type {}",
        if p & mem::PAGE_WRITECOMBINE != 0 { " WRITE-COMBINED" } else { "" },
        if p & mem::PAGE_NOCACHE != 0 { " UNCACHED" } else { "" },
        match info.Type {
            mem::MEM_PRIVATE => "private",
            mem::MEM_MAPPED => "mapped",
            _ => "other",
        }
    )
}

/// GB/s reading `SIZE` bytes (sum of u64s) and writing them, best of 3.
fn speed(at: *mut u8) -> (f64, f64) {
    let words = SIZE / 8;
    let p = at.cast::<u64>();
    let (mut read, mut write) = (0f64, 0f64);
    for _ in 0..3 {
        let t = std::time::Instant::now();
        for i in 0..words {
            unsafe { p.add(i).write_volatile(i as u64) };
        }
        write = write.max(SIZE as f64 / t.elapsed().as_secs_f64() / 1e9);
        let t = std::time::Instant::now();
        let mut sum = 0u64;
        for i in 0..words {
            sum = sum.wrapping_add(unsafe { p.add(i).read_volatile() });
        }
        std::hint::black_box(sum);
        read = read.max(SIZE as f64 / t.elapsed().as_secs_f64() / 1e9);
    }
    (read, write)
}

fn main() -> windows::core::Result<()> {
    let mut device: Option<ID3D12Device> = None;
    unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device)? };
    let device = device.unwrap();
    let mut arch = D3D12_FEATURE_DATA_ARCHITECTURE1::default();
    let _ = unsafe { device.CheckFeatureSupport(D3D12_FEATURE_ARCHITECTURE1, (&raw mut arch).cast(), size_of_val(&arch) as u32) };
    println!("UMA {}, cache-coherent UMA {}, isolated MMU {}", arch.UMA.as_bool(), arch.CacheCoherentUMA.as_bool(), arch.IsolatedMMU.as_bool());
    for kind in [D3D12_HEAP_TYPE_UPLOAD, D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_DEFAULT] {
        let p = unsafe { device.GetCustomHeapProperties(0, kind) };
        println!("heap type {} is, as custom: CPU pages {} (1 none, 2 write-combine, 3 write-back), pool {}", kind.0, p.CPUPageProperty.0, p.MemoryPoolPreference.0);
    }
    let kinds: [(&str, D3D12_HEAP_PROPERTIES); 4] = [
        ("custom WRITE_BACK, pool L0 (the runtime's shared_buffer)", D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_CUSTOM, CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK, MemoryPoolPreference: D3D12_MEMORY_POOL_L0, ..Default::default() }),
        ("custom WRITE_COMBINE, pool L0", D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_CUSTOM, CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_COMBINE, MemoryPoolPreference: D3D12_MEMORY_POOL_L0, ..Default::default() }),
        ("UPLOAD", D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_UPLOAD, ..Default::default() }),
        ("READBACK", D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() }),
    ];
    for (name, props) in kinds {
        let state = if props.Type == D3D12_HEAP_TYPE_READBACK { D3D12_RESOURCE_STATE_COPY_DEST } else if props.Type == D3D12_HEAP_TYPE_UPLOAD { D3D12_RESOURCE_STATE_GENERIC_READ } else { D3D12_RESOURCE_STATE_COMMON };
        let mut r: Option<ID3D12Resource> = None;
        let made = unsafe { device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc(SIZE as u64), state, None, &mut r) };
        if let Err(e) = made {
            println!("{name}: REFUSED {e}");
            continue;
        }
        let r = r.unwrap();
        let mut at = std::ptr::null_mut();
        unsafe { r.Map(0, None, Some(&mut at))? };
        let at = at.cast::<u8>();
        let (read, write) = speed(at);
        println!("{name}: {}; CPU reads {read:.1} GB/s, writes {write:.1} GB/s", protect(at));
    }
    // The largest shader-visible view heap this device makes.
    let mut o = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    let _ = unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS, (&raw mut o).cast(), size_of_val(&o) as u32) };
    println!("resource binding tier {}", o.ResourceBindingTier.0);
    let fits = |n: u32| unsafe {
        device
            .CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: n,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
            .is_ok()
    };
    for n in [1_000_000u32, 1_000_001, 1 << 20, 1_250_000, 1_500_000, 1 << 21, 1 << 22] {
        println!("shader-visible view heap of {n}: {}", fits(n));
    }
    let (mut lo, mut hi) = (1_000_000u32, 1u32 << 23);
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        if fits(mid) { lo = mid } else { hi = mid }
    }
    println!("largest shader-visible view heap: {lo}");
    // Does memory in the card's own heap (DEFAULT) cost the process commit?
    let private = || {
        use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
        unsafe { K32GetProcessMemoryInfo(windows_sys::Win32::System::Threading::GetCurrentProcess(), &mut c, c.cb) };
        c.PagefileUsage as u64 >> 20
    };
    let wc = || {
        let (mut at, mut sum) = (0usize, 0u64);
        loop {
            let mut info: mem::MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            if unsafe { mem::VirtualQuery(at as *const _, &mut info, size_of_val(&info)) } == 0 {
                break;
            }
            if info.State == mem::MEM_COMMIT && info.Protect & mem::PAGE_WRITECOMBINE != 0 {
                sum += info.RegionSize as u64;
            }
            at = info.BaseAddress as usize + info.RegionSize;
        }
        sum >> 20
    };
    let (p0, w0) = (private(), wc());
    let mut keep = Vec::new();
    for flags in [D3D12_HEAP_FLAG_NONE, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_FLAG_NONE] {
        let mut r: Option<ID3D12Resource> = None;
        let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        if unsafe { device.CreateCommittedResource(&props, flags, &desc(1 << 30), D3D12_RESOURCE_STATE_COMMON, None, &mut r) }.is_ok() {
            keep.push(r);
        }
    }
    println!("4 x 1 GiB DEFAULT (card) buffers made ({} of 4): process commit {p0} -> {} MB, write-combined committed {w0} -> {} MB", keep.len(), private(), wc());
    let mut heaps = Vec::new();
    for _ in 0..4 {
        let d = D3D12_HEAP_DESC { SizeInBytes: 64 << 20, Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() }, Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, ..Default::default() };
        let mut h: Option<ID3D12Heap> = None;
        if unsafe { device.CreateHeap(&d, &mut h) }.is_ok() {
            heaps.push(h);
        }
    }
    println!("and 4 x 64 MiB DEFAULT texture heaps: process commit {} MB, write-combined committed {} MB", private(), wc());
    drop(keep);
    drop(heaps);
    println!("all released: process commit {} MB, write-combined committed {} MB", private(), wc());
    // Ordinary memory, for comparison.
    let plain = unsafe { mem::VirtualAlloc(std::ptr::null(), SIZE, mem::MEM_RESERVE | mem::MEM_COMMIT, mem::PAGE_READWRITE) }.cast::<u8>();
    let (read, write) = speed(plain);
    println!("plain VirtualAlloc: {}; CPU reads {read:.1} GB/s, writes {write:.1} GB/s", protect(plain));
    Ok(())
}
