//! Tile-mapping probe (2026-11-26), standalone, its own D3D12 device.
//!
//! Question: can the console's page model (64 KiB physical pages of one
//! pool, mapped anywhere in the GPU's address space) be had on this card
//! without copies? That is: a section made with SEC_COMMIT, opened as a heap
//! (OpenExistingHeapFromFileMapping), and a reserved buffer whose 64 KiB
//! tiles are mapped onto scattered pages of that heap (UpdateTileMappings).
//! On AMD RDNA 4 this removes the device; on NVIDIA nobody had measured.
//!
//! Nothing of the game's is touched. Prints one line per step and the
//! device-removed reason after each GPU step.

use std::ffi::c_void;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;
use windows_sys::Win32::System::Memory as mem;

const K64: usize = 64 << 10;
const PAGES: usize = 32;

struct Rig {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    done: u64,
    event: HANDLE,
}

impl Rig {
    fn run(&mut self, record: impl FnOnce(&ID3D12GraphicsCommandList)) -> windows::core::Result<()> {
        unsafe {
            self.allocator.Reset()?;
            self.list.Reset(&self.allocator, None)?;
            record(&self.list);
            self.list.Close()?;
            self.queue.ExecuteCommandLists(&[Some(self.list.cast()?)]);
            self.done += 1;
            self.queue.Signal(&self.fence, self.done)?;
            self.fence.SetEventOnCompletion(self.done, self.event)?;
            if WaitForSingleObject(self.event, 10_000).0 != 0 {
                return Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL));
            }
            self.device.GetDeviceRemovedReason()
        }
    }
    fn buffer(&self, kind: D3D12_HEAP_TYPE, size: u64, state: D3D12_RESOURCE_STATES) -> windows::core::Result<ID3D12Resource> {
        let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
        let mut out: Option<ID3D12Resource> = None;
        unsafe { self.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc(size, D3D12_RESOURCE_FLAG_NONE, D3D12_TEXTURE_LAYOUT_ROW_MAJOR), state, None, &mut out)? };
        out.ok_or_else(windows::core::Error::empty)
    }
    fn fetch(&mut self, from: &ID3D12Resource, offset: u64, size: usize) -> windows::core::Result<Vec<u8>> {
        let back = self.buffer(D3D12_HEAP_TYPE_READBACK, size as u64, D3D12_RESOURCE_STATE_COPY_DEST)?;
        self.run(|l| unsafe { l.CopyBufferRegion(&back, 0, from, offset, size as u64) })?;
        let mut p = std::ptr::null_mut();
        unsafe {
            back.Map(0, None, Some(&mut p))?;
            let v = std::slice::from_raw_parts(p.cast::<u8>(), size).to_vec();
            back.Unmap(0, None);
            Ok(v)
        }
    }
    fn store(&mut self, to: &ID3D12Resource, offset: u64, bytes: &[u8]) -> windows::core::Result<()> {
        let up = self.buffer(D3D12_HEAP_TYPE_UPLOAD, bytes.len() as u64, D3D12_RESOURCE_STATE_GENERIC_READ)?;
        let mut p = std::ptr::null_mut();
        unsafe {
            up.Map(0, None, Some(&mut p))?;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast::<u8>(), bytes.len());
            up.Unmap(0, None);
        }
        self.run(|l| unsafe { l.CopyBufferRegion(to, offset, &up, 0, bytes.len() as u64) })
    }
}

fn desc(size: u64, flags: D3D12_RESOURCE_FLAGS, layout: D3D12_TEXTURE_LAYOUT) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: layout,
        Flags: flags,
        ..Default::default()
    }
}

fn hr<T>(r: &windows::core::Result<T>) -> String {
    match r {
        Ok(_) => "ok".into(),
        Err(e) => format!("REFUSED {:#010x} ({})", e.code().0, e.message().trim()),
    }
}

fn removed(device: &ID3D12Device) -> String {
    match unsafe { device.GetDeviceRemovedReason() } {
        Ok(()) => "device alive".into(),
        Err(e) => format!("DEVICE REMOVED {:#010x} ({})", e.code().0, e.message().trim()),
    }
}

/// The byte page `page` of the section holds at `i`.
fn pattern(page: usize, i: usize) -> u8 {
    (page as u8).wrapping_mul(37) ^ (i as u8).wrapping_mul(11) ^ ((i >> 8) as u8)
}

/// Maps `tiles[i]` -> heap page for each tile i of `reserved`.
fn map(queue: &ID3D12CommandQueue, reserved: &ID3D12Resource, heap: &ID3D12Heap, tiles: &[(u32, u32)]) {
    let coords: Vec<D3D12_TILED_RESOURCE_COORDINATE> = tiles.iter().map(|&(t, _)| D3D12_TILED_RESOURCE_COORDINATE { X: t, Y: 0, Z: 0, Subresource: 0 }).collect();
    let sizes: Vec<D3D12_TILE_REGION_SIZE> = tiles.iter().map(|_| D3D12_TILE_REGION_SIZE { NumTiles: 1, UseBox: false.into(), Width: 1, Height: 1, Depth: 1 }).collect();
    let starts: Vec<u32> = tiles.iter().map(|&(_, p)| p).collect();
    let counts: Vec<u32> = tiles.iter().map(|_| 1).collect();
    let flags: Vec<D3D12_TILE_RANGE_FLAGS> = tiles.iter().map(|_| D3D12_TILE_RANGE_FLAG_NONE).collect();
    unsafe {
        queue.UpdateTileMappings(
            reserved,
            tiles.len() as u32,
            Some(coords.as_ptr()),
            Some(sizes.as_ptr()),
            heap,
            tiles.len() as u32,
            Some(flags.as_ptr()),
            Some(starts.as_ptr()),
            Some(counts.as_ptr()),
            D3D12_TILE_MAPPING_FLAG_NONE,
        )
    };
}

fn main() -> windows::core::Result<()> {
    let mut device: Option<ID3D12Device> = None;
    unsafe { windows::Win32::Graphics::Direct3D12::D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device)? };
    let device = device.ok_or_else(windows::core::Error::empty)?;
    let mut o = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    let _ = unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS, (&raw mut o).cast(), size_of_val(&o) as u32) };
    println!("tiled resources tier {}, resource heap tier {}, GPU VA bits per resource {}", o.TiledResourcesTier.0, o.ResourceHeapTier.0, {
        let mut va = D3D12_FEATURE_DATA_GPU_VIRTUAL_ADDRESS_SUPPORT::default();
        let _ = unsafe { device.CheckFeatureSupport(D3D12_FEATURE_GPU_VIRTUAL_ADDRESS_SUPPORT, (&raw mut va).cast(), size_of_val(&va) as u32) };
        va.MaxGPUVirtualAddressBitsPerResource
    });
    let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })? };
    let allocator: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)? };
    let list: ID3D12GraphicsCommandList = unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)? };
    unsafe { list.Close()? };
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE)? };
    let event = unsafe { CreateEventW(None, false, false, None)? };
    let mut rig = Rig { device: device.clone(), queue: queue.clone(), allocator, list, fence, done: 0, event };

    // The pool: a committed section, mapped whole once to fill it.
    let invalid = windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    let section = unsafe { mem::CreateFileMappingW(invalid, std::ptr::null(), mem::PAGE_READWRITE | mem::SEC_COMMIT, 0, (PAGES * K64) as u32, std::ptr::null()) };
    assert!(!section.is_null(), "no section");
    let view = unsafe { mem::MapViewOfFile(section, mem::FILE_MAP_WRITE, 0, 0, PAGES * K64) };
    let base = view.Value.cast::<u8>();
    for page in 0..PAGES {
        for i in 0..K64 {
            unsafe { base.add(page * K64 + i).write(pattern(page, i)) };
        }
    }
    let heap: windows::core::Result<ID3D12Heap> = unsafe { device.cast::<ID3D12Device3>()?.OpenExistingHeapFromFileMapping(HANDLE(section as *mut c_void)) };
    println!("1. committed section of {} KiB opened as a heap: {}", PAGES * K64 >> 10, hr(&heap));
    let heap = heap?;
    let hd = unsafe { heap.GetDesc() };
    println!("   heap flags {:#x}, pool {}, CPU pages {}", hd.Flags.0, hd.Properties.MemoryPoolPreference.0, hd.Properties.CPUPageProperty.0);

    // 2. A reserved buffer of 8 tiles; three kinds of flags tried.
    let tries = [
        ("no flags, 64KB undefined-swizzle layout", D3D12_RESOURCE_FLAG_NONE, D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE),
        ("unordered access, 64KB layout", D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE),
        ("cross-adapter + unordered access, row-major", D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_TEXTURE_LAYOUT_ROW_MAJOR),
        ("unordered access, row-major", D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_TEXTURE_LAYOUT_ROW_MAJOR),
    ];
    let mut reserved: Option<ID3D12Resource> = None;
    for (name, flags, layout) in tries {
        let mut r: Option<ID3D12Resource> = None;
        let made = unsafe { device.CreateReservedResource(&desc(8 * K64 as u64, flags, layout), D3D12_RESOURCE_STATE_COMMON, None, &mut r) };
        println!("2. reserved buffer of 8 tiles ({name}): {}", hr(&made));
        if made.is_ok() && reserved.is_none() {
            reserved = r;
        }
    }
    let Some(reserved) = reserved else {
        println!("VERDICT: no reserved buffer could be made");
        return Ok(());
    };

    // 3. Tiles onto scattered pages of the section's heap.
    let scatter: [(u32, u32); 8] = [(0, 7), (1, 3), (2, 12), (3, 0), (4, 31), (5, 5), (6, 9), (7, 20)];
    map(&queue, &reserved, &heap, &scatter);
    let alive = rig.run(|_| ());
    println!("3. UpdateTileMappings, 8 tiles onto scattered heap pages: queued; {}; {}", hr(&alive), removed(&device));
    if alive.is_err() {
        println!("VERDICT: tile mappings onto a section's heap REMOVE THE DEVICE here too");
        return Ok(());
    }

    // 4. The GPU reads through the tiles.
    let got = rig.fetch(&reserved, 0, 8 * K64);
    let mut right = 0;
    if let Ok(got) = &got {
        for &(t, p) in &scatter {
            let ok = (0..K64).all(|i| got[t as usize * K64 + i] == pattern(p as usize, i));
            right += usize::from(ok);
        }
    }
    println!("4. the GPU reads the tiles: {}; {right} of 8 tiles show their page's bytes; {}", hr(&got), removed(&device));

    // 5. The CPU writes a page after the mapping; the GPU sees it with no call.
    for i in 0..K64 {
        unsafe { base.add(12 * K64 + i).write(pattern(99, i)) };
    }
    let got = rig.fetch(&reserved, 2 * K64 as u64, K64);
    let seen = got.as_ref().is_ok_and(|g| (0..K64).all(|i| g[i] == pattern(99, i)));
    println!("5. the CPU writes page 12 afterwards, the GPU reads tile 2: sees it {seen}; {}", removed(&device));

    // 6. The GPU writes through a tile; the CPU reads the page.
    let new: Vec<u8> = (0..K64).map(|i| (i as u8) ^ 0xa5).collect();
    let stored = rig.store(&reserved, 5 * K64 as u64, &new);
    let back = (0..K64).all(|i| unsafe { base.add(5 * K64 + i).read() } == new[i]);
    println!("6. the GPU writes tile 5, the CPU reads page 5: {}; the CPU sees it {back}; {}", hr(&stored), removed(&device));

    // 7. Remap (as XMemMapPhysicalPages does): tile 0 now onto page 1, and one
    // page shown twice (tiles 6 and 7 both onto page 9).
    map(&queue, &reserved, &heap, &[(0, 1), (7, 9)]);
    let got = rig.fetch(&reserved, 0, 8 * K64);
    let (t0, alias) = match &got {
        Ok(g) => ((0..K64).all(|i| g[i] == pattern(1, i)), (0..K64).all(|i| g[7 * K64 + i] == g[6 * K64 + i])),
        Err(_) => (false, false),
    };
    println!("7. remapped tile 0 -> page 1 and tile 7 -> page 9 (aliasing tile 6): tile 0 right {t0}, tiles 6 and 7 alike {alias}; {}", removed(&device));

    // 8. Unmapped tile (NULL range): reads, as the console's unmapped VA would fault.
    unsafe {
        let coord = D3D12_TILED_RESOURCE_COORDINATE { X: 3, Y: 0, Z: 0, Subresource: 0 };
        let size = D3D12_TILE_REGION_SIZE { NumTiles: 1, UseBox: false.into(), Width: 1, Height: 1, Depth: 1 };
        let flag = D3D12_TILE_RANGE_FLAG_NULL;
        queue.UpdateTileMappings(&reserved, 1, Some(&coord), Some(&size), None, 1, Some(&flag), None, None, D3D12_TILE_MAPPING_FLAG_NONE);
    }
    let got = rig.fetch(&reserved, 3 * K64 as u64, K64);
    let zero = got.as_ref().is_ok_and(|g| g.iter().all(|&b| b == 0));
    println!("8. tile 3 unmapped (NULL): read {}, all zero {zero}; {}", hr(&got), removed(&device));

    // 9. Cost: a big reserved buffer (the title's GPU space is ~48 GB of VA)
    // and 16,384 scattered single-tile mappings in one call.
    let big_tiles: u64 = 1 << 20; // 64 GiB of address space
    let mut big: Option<ID3D12Resource> = None;
    let made = unsafe { device.CreateReservedResource(&desc(big_tiles * K64 as u64, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE), D3D12_RESOURCE_STATE_COMMON, None, &mut big) };
    println!("9. reserved buffer of 64 GiB: {}", hr(&made));
    if let Some(big) = big {
        let many: Vec<(u32, u32)> = (0..16_384u32).map(|i| (i.wrapping_mul(2_654_435_761) % big_tiles as u32, i % PAGES as u32)).collect();
        let t = std::time::Instant::now();
        map(&queue, &big, &heap, &many);
        let queued = t.elapsed().as_secs_f64() * 1000.0;
        let ran = rig.run(|_| ());
        let total = t.elapsed().as_secs_f64() * 1000.0;
        println!("   16,384 scattered single-tile mappings: {queued:.1} ms to queue, {total:.1} ms until done; {}; {}", hr(&ran), removed(&device));
        let got = rig.fetch(&big, many[100].0 as u64 * K64 as u64, K64);
        let ok = got.as_ref().is_ok_and(|g| (0..K64).all(|i| g[i] == pattern(many[100].1 as usize, i)));
        println!("   one of them read back right: {ok}; {}", removed(&device));
    }
    println!("VERDICT: done; {}", removed(&device));
    Ok(())
}
