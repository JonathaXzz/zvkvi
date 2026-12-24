//! Takes the pages of the driver's shader cache out of the working set: files the driver keeps mapped in the
//! process, whose pages come in as pipelines are made and are hardly read again.
//!
//! **NVIDIA** (`NVIDIA\DXCache`): five looks a minute apart, each view once ([`run`]).
//!
//! **AMD** (`AMD\DxcCache`): the driver maps each of its files whole, as one view, when the device is made. On a PC
//! of 16 GB with an RX 6800 XT the files of this program's name were 5.8 and 2.2 GB, and 950 MB of them were in the
//! working set as soon as `D3D12CreateDevice` returned, before any pipeline. The pages are the file's and mostly
//! clean, but they count as the process's, and beside a title that takes 11 GB the system sent the title's own
//! memory to the page file with 1.2 GB left. So while the PC has less than [`PLENTY`] free they are let go whenever
//! [`WORTH`] or more of them are back ([`run_amd`]). They stay in RAM as spare pages until somebody wants the room:
//! the driver gets one back without the disk before that.
//!
//! Where the views are is asked of the system's own notes of the address space ([`region`]). `VirtualQuery` goes
//! through a range's pages: 29 ms for the 5.8 GB view on a 5700X3D, with every thread that allocates or frees memory
//! waiting meanwhile, and a search with it took 1.5 to 2 s beside the running title.

use std::sync::Once;
use std::time::{Duration, Instant};

/// Looks for views, then the thread ends.
const LOOKS: u32 = 5;
const PIECE: usize = 64 << 20;
const PAGE: usize = 4096;

/// Seconds between looks and whether views are taken out; `None` off.
fn switch() -> Option<(u64, bool)> {
    let v = std::env::var("LARP_DRIVER_CACHE_TRIM").unwrap_or_else(|_| "1".to_owned());
    match v.trim() {
        "report" => Some((60, false)),
        "1" => Some((60, true)),
        s => s.parse::<u64>().ok().filter(|&n| n >= 2).map(|n| (n, true)),
    }
}

/// Whether a mapped file is the driver's shader cache, by its path as the
/// system gives it (`\Device\HarddiskVolumeN\...\NVIDIA\DXCache\x.nvph`).
fn is_driver_cache(path: &str) -> bool {
    path.to_ascii_lowercase().contains("\\nvidia\\dxcache\\")
}

/// Called from periodic host maintenance. Scans and trims on its own worker.
pub(crate) fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let Some((every, trim)) = switch() else {
            return;
        };
        let amd = larp_shader::emit::host_is_amd();
        if let Err(error) = std::thread::Builder::new()
            .name("larp-driver-cache".into())
            .spawn(move || if amd { run_amd(every, trim) } else { run(every, trim) })
        {
            tracing::warn!(%error, "could not start the driver cache trimmer");
        }
    });
}

#[derive(Clone, PartialEq, Eq)]
struct CacheView {
    base: usize,
    len: usize,
    path: String,
}

/// Whether a mapped file is AMD's shader cache: Direct3D 12's, 11's and Vulkan's lie side by side.
fn is_amd_cache(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    ["\\amd\\dxccache\\", "\\amd\\dxcache\\", "\\amd\\vkcache\\"].iter().any(|dir| path.contains(dir))
}

/// With this much RAM free nobody wants the room, and the pages may stay.
const PLENTY: u64 = 6 << 30;
/// Less than this in the working set is not worth a pass.
const WORTH: u64 = 96 << 20;
/// How much of an AMD view goes at a time: the process's working set is locked meanwhile, 0.16 ms if all of it was
/// there (a 5700X3D; 64 MB at a time took 2.5 ms).
const AMD_PIECE: usize = 4 << 20;
/// The work between two pauses: the views are gigabytes with pages here and there, and most pieces take no time.
const AMD_WORK: Duration = Duration::from_micros(150);
/// Seconds between looks while the title starts and its pipelines are made, for how long, and after that.
const SOON: u64 = 5;
const STARTING: u64 = 300;
const LATER: u64 = 20;
/// The address space is searched again for views that are not where they were at most this often, in seconds.
const SEARCH: u64 = 20;
/// While the pipelines of earlier runs are made, the driver reads its files from one end to the other: the pages stay
/// unless this little is free.
const SCARCE: u64 = 2 << 30;

/// Whether the view is still what it was: the driver maps a file anew when it grows.
fn stands(view: &CacheView) -> bool {
    view_len(view.base) == view.len && mapped_path(view.base).as_deref() == Some(view.path.as_str())
}

/// The `n`th pass is told of, or counted for the next that is: the first ones, then one in five minutes.
fn tells(n: u32, since: Option<Instant>) -> bool {
    n <= 5 || since.is_none_or(|at| at.elapsed() >= Duration::from_secs(300))
}

fn run_amd(every: u64, trim: bool) {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_IDLE};
    // SAFETY: this thread's own pseudo handle.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_IDLE);
    }
    let free = || crate::host::available_physical_ram().unwrap_or(u64::MAX);
    let mb = |b: u64| b >> 20;
    let (started, mut searched, mut told) = (Instant::now(), None::<Instant>, None::<Instant>);
    let mut views: Vec<CacheView> = Vec::new();
    let (mut passes, mut taken) = (0u32, 0u64);
    loop {
        let starting = started.elapsed() < Duration::from_secs(STARTING);
        std::thread::sleep(Duration::from_secs(if starting { SOON } else { LATER.min(every) }));
        let room = free();
        if trim && (room >= PLENTY || (room >= SCARCE && crate::pipeline::startup_active())) {
            continue;
        }
        if views.is_empty() || !views.iter().all(stands) {
            if searched.is_some_and(|at| at.elapsed() < Duration::from_secs(SEARCH)) {
                continue;
            }
            searched = Some(Instant::now());
            views = find(is_amd_cache);
        }
        let held: u64 = views.iter().map(|v| about_resident(v.base, v.len)).sum();
        if held < WORTH {
            continue;
        }
        let before = free();
        let skipped: u64 = if trim { views.iter().map(|v| take_out(v, AMD_PIECE, AMD_WORK)).sum() } else { 0 };
        passes += 1;
        taken += held;
        if !tells(passes, told) {
            continue;
        }
        told = Some(Instant::now());
        tracing::info!(
            files = views.len(),
            mapped_mb = mb(views.iter().map(|v| v.len as u64).sum()),
            in_ram_mb = mb(held),
            let_go = trim,
            ram_free_before_mb = mb(before),
            ram_free_mb = mb(free()),
            passes,
            taken_since_the_last_line_mb = mb(taken),
            pieces_skipped = skipped,
            "driver shader cache (LARP_DRIVER_CACHE_TRIM): pages of AMD's cache files the driver keeps mapped, out of the working set while RAM is short"
        );
        taken = 0;
    }
}

fn run(every: u64, trim: bool) {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_IDLE,
    };
    // SAFETY: sets the priority of this background maintenance worker to IDLE
    // so VirtualQuery / VirtualUnlock address-space walks never preempt title
    // or D3D12 threads on 6C/12T CPUs.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_IDLE);
    }
    let mut done: Vec<CacheView> = Vec::new();
    for look in 1..=LOOKS {
        std::thread::sleep(Duration::from_secs(every));
        let t0 = Instant::now();
        let views = find(is_driver_cache);
        done.retain(|view| views.contains(view));
        let mapped: u64 = views.iter().map(|v| v.len as u64).sum();
        let fresh: Vec<_> = views.iter().filter(|v| !done.contains(v)).collect();
        // `resident()` issues hundreds of `K32QueryWorkingSetEx` syscalls across
        // gigabytes of DXCache mappings, holding the process working-set lock
        // for ~15-19 seconds per look. Only query working-set residency in
        // diagnostic `report` mode where no trimming occurs.
        let back: u64 = if !trim {
            done.iter().map(|v| resident(v.base, v.len)).sum()
        } else {
            0
        };
        let before: u64 = if !trim {
            fresh.iter().map(|v| resident(v.base, v.len)).sum()
        } else {
            0
        };
        let mut skipped = 0;
        if trim && !fresh.is_empty() {
            for &view in &fresh {
                let missed = take_out(view, PIECE, Duration::ZERO);
                skipped += missed;
                if missed == 0 {
                    done.push(view.clone());
                }
            }
        }
        let mb = |b: u64| b >> 20;
        tracing::info!(
            "driver shader cache (LARP_DRIVER_CACHE_TRIM), look {look} of {LOOKS}: {} views of {} MB mapped; new views {} \
             {}; pieces skipped as the range was no longer that view {} (must be 0); {} ms",
            views.len(),
            mb(mapped),
            fresh.len(),
            if trim {
                if fresh.is_empty() {
                    "already trimmed".to_owned()
                } else {
                    "trimmed from working set".to_owned()
                }
            } else {
                format!(
                    "with {} MB in the working set (report: left in); earlier views {} MB resident",
                    mb(before),
                    mb(back),
                )
            },
            skipped,
            t0.elapsed().as_millis(),
        );
    }
}

/// The allocation around an address as the system notes it (`WIN32_MEMORY_REGION_INFORMATION`): the whole view or
/// reservation, without a look at its pages.
#[repr(C)]
#[derive(Default)]
struct Region {
    base: usize,
    protect: u32,
    flags: u32,
    size: usize,
    commit: usize,
}
/// [`Region::flags`]: a view of a file that is no program.
const DATA_FILE: u32 = 1 << 1;

type AskRegion =
    unsafe extern "system" fn(*mut core::ffi::c_void, *const core::ffi::c_void, i32, *mut Region, usize, *mut usize) -> i32;

/// `QueryVirtualMemoryInformation`, on Windows 10 1607 and later.
fn ask_region() -> Option<AskRegion> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    static ASK: std::sync::OnceLock<Option<AskRegion>> = std::sync::OnceLock::new();
    *ASK.get_or_init(|| {
        // SAFETY: a module every process has, for as long as it runs; the type is the documented one.
        unsafe {
            let module = GetModuleHandleW(windows_sys::w!("kernelbase.dll"));
            if module.is_null() {
                return None;
            }
            GetProcAddress(module, c"QueryVirtualMemoryInformation".as_ptr().cast())
                .map(|ask| std::mem::transmute::<unsafe extern "system" fn() -> isize, AskRegion>(ask))
        }
    })
}

/// The allocation around `at`; `None` where the address space is free, and on a system that does not tell.
fn region(at: usize) -> Option<Region> {
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let ask = ask_region()?;
    let mut region = Region::default();
    // `MemoryRegionInfo` is 0.
    // SAFETY: a question about this process; the structure and its size are what the class fills in.
    let told = unsafe {
        ask(GetCurrentProcess(), at as *const _, 0, &mut region, size_of::<Region>(), std::ptr::null_mut())
    } != 0;
    (told && region.size != 0).then_some(region)
}

/// Views shorter than this are left alone.
const LEAST: usize = 4 << 20;

/// [`find`] by the system's notes.
fn find_noted(wanted: fn(&str) -> bool) -> Vec<CacheView> {
    let (mut views, mut at, mut steps) = (Vec::new(), 0usize, 0u32);
    loop {
        let next = match region(at) {
            Some(r) => {
                if r.flags & DATA_FILE != 0
                    && r.size >= LEAST
                    && let Some(path) = mapped_path(r.base).filter(|p| wanted(p))
                {
                    views.push(CacheView { base: r.base, len: r.size, path });
                }
                r.base.checked_add(r.size)
            }
            // A free range has no pages for `VirtualQuery` to go through.
            None => query(at).and_then(|m| (m.BaseAddress as usize).checked_add(m.RegionSize)),
        };
        steps = steps.wrapping_add(1);
        if steps.is_multiple_of(512) {
            std::thread::sleep(Duration::from_millis(1));
        }
        match next {
            Some(next) if next > at => at = next,
            _ => return views,
        }
    }
}

fn query(at: usize) -> Option<windows_sys::Win32::System::Memory::MEMORY_BASIC_INFORMATION> {
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    // SAFETY: plain data filled in by the query.
    let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    (unsafe { VirtualQuery(at as *const _, &mut m, size_of_val(&m)) } != 0).then_some(m)
}

fn mapped_path(at: usize) -> Option<String> {
    use windows_sys::Win32::System::ProcessStatus::K32GetMappedFileNameW;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut name = [0u16; 1024];
    // SAFETY: queries a mapping in this process and writes at most name.len() words.
    let n = unsafe {
        K32GetMappedFileNameW(
            GetCurrentProcess(),
            at as *const _,
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    (n > 0 && (n as usize) < name.len()).then(|| String::from_utf16_lossy(&name[..n as usize]))
}

/// Jumps to the end of the contiguous allocation sharing `alloc_base` starting
/// at `from` in O(log N) `VirtualQuery` calls via galloping + binary search.
/// Avoids walking tens of thousands of 4KB/64KB sub-regions inside fragmented
/// `MEM_PRIVATE` game arenas or 16 GB DXCache `MEM_MAPPED` views (cut `find()`
/// from ~80,000 ms / 35% kernel CPU down to <50 ms).
fn skip_allocation(alloc_base: usize, from: usize) -> usize {
    let mut lo = from;
    let mut step = 64usize << 10; // start at 64 KiB
    let mut hi: Option<usize> = None;
    while let Some(probe) = lo.checked_add(step) {
        if let Some(m) = query(probe)
            && m.AllocationBase as usize == alloc_base
        {
            lo = (m.BaseAddress as usize).saturating_add(m.RegionSize);
            step = step.saturating_mul(2).min(1usize << 30);
        } else {
            hi = Some(probe);
            break;
        }
    }
    let Some(mut hi) = hi else {
        return lo;
    };
    while lo < hi {
        let mid = lo + ((hi - lo) / 2);
        let aligned = mid & !(PAGE - 1);
        if aligned <= lo {
            if let Some(m) = query(lo)
                && m.AllocationBase as usize == alloc_base
            {
                lo = (m.BaseAddress as usize).saturating_add(m.RegionSize);
            }
            break;
        }
        if let Some(m) = query(aligned)
            && m.AllocationBase as usize == alloc_base
        {
            lo = (m.BaseAddress as usize).saturating_add(m.RegionSize);
        } else {
            hi = aligned;
        }
    }
    lo
}

/// The views of the driver's shader cache in the process, `wanted` by their paths.
fn find(wanted: fn(&str) -> bool) -> Vec<CacheView> {
    use windows_sys::Win32::System::Memory::MEM_MAPPED;
    if ask_region().is_some() {
        return find_noted(wanted);
    }
    let mut views = Vec::new();
    let mut at = 0usize;
    let mut steps = 0u32;
    while let Some(m) = query(at) {
        let base = m.BaseAddress as usize;
        let mut next = base.checked_add(m.RegionSize);
        if m.Type == MEM_MAPPED {
            // One entry per view: its first region (a view's regions share its allocation base).
            // Compute the full view span in O(log N) before invoking `K32GetMappedFileNameW`
            // (kernel path lookup), so even if a large DXCache view's first page has a distinct
            // protection (<4 MiB first region) we still detect the full multi-GB view.
            let alloc = m.AllocationBase as usize;
            if alloc == base {
                let len = view_len(base);
                if len >= LEAST
                    && let Some(path) = mapped_path(base).filter(|p| wanted(p))
                {
                    views.push(CacheView { base, len, path });
                }
                if len > 0 {
                    next = base.checked_add(len);
                }
            } else if alloc != 0 {
                let end = skip_allocation(alloc, base.saturating_add(m.RegionSize));
                if end > base {
                    next = Some(end);
                }
            }
        } else if !m.AllocationBase.is_null() {
            // Skip entire MEM_PRIVATE / MEM_IMAGE reservations in O(log N) instead
            // of stepping through every 4KB/64KB guarded sub-region of game memory.
            let end = skip_allocation(m.AllocationBase as usize, base.saturating_add(m.RegionSize));
            if end > base {
                next = Some(end);
            }
        }
        steps = steps.wrapping_add(1);
        if steps.is_multiple_of(128) {
            std::thread::sleep(Duration::from_millis(1));
        }
        match next {
            Some(n) if n > at => at = n,
            _ => break,
        }
    }
    views
}

/// The length of the view at `base`: its regions while they share it as
/// their allocation base (O(log N) via [`skip_allocation`]).
fn view_len(base: usize) -> usize {
    if ask_region().is_some() {
        return region(base).filter(|r| r.base == base).map_or(0, |r| r.size);
    }
    let Some(m) = query(base) else {
        return 0;
    };
    if m.AllocationBase as usize != base {
        return 0;
    }
    let end = skip_allocation(base, (m.BaseAddress as usize).saturating_add(m.RegionSize));
    end.saturating_sub(base)
}

/// Whether `at` still lies in a mapped view whose allocation base is `base`.
fn still_view(base: usize, at: usize) -> bool {
    if ask_region().is_some() {
        return region(at).is_some_and(|r| r.base == base && r.flags & DATA_FILE != 0);
    }
    query(at).is_some_and(|m| {
        m.Type == windows_sys::Win32::System::Memory::MEM_MAPPED
            && m.AllocationBase as usize == base
    })
}

/// Bytes of `[base, base + len)` in the working set, by `QueryWorkingSetEx`
/// a piece at a time with a 1 ms pause between.
fn resident(base: usize, len: usize) -> u64 {
    use windows_sys::Win32::System::ProcessStatus::K32QueryWorkingSetEx;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut q: Vec<[usize; 2]> = Vec::with_capacity(PIECE / PAGE);
    let mut pages = 0u64;
    let mut at = base;
    while at < base + len {
        let n = PIECE.min(base + len - at);
        q.clear();
        q.extend((0..n / PAGE).map(|i| [at + i * PAGE, 0]));
        // SAFETY: our own process; `q` holds that many entries of two words
        // (address, attributes), as the call's structure is laid out.
        if unsafe {
            K32QueryWorkingSetEx(
                GetCurrentProcess(),
                q.as_mut_ptr().cast(),
                size_of_val(&q[..]) as u32,
            )
        } != 0
        {
            pages += q.iter().filter(|e| e[1] & 1 != 0).count() as u64;
        }
        at += n;
        std::thread::sleep(Duration::from_millis(1));
    }
    pages * PAGE as u64
}

/// About how much of `[base, base + len)` is in the working set: some thousand of its pages asked for, spread evenly,
/// a few at a time ([`resident`] asks for every one).
fn about_resident(base: usize, len: usize) -> u64 {
    use windows_sys::Win32::System::ProcessStatus::K32QueryWorkingSetEx;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    const SAMPLES: usize = 4096;
    let pages = len / PAGE;
    let (step, mut held, mut asked) = ((pages / SAMPLES).max(1), 0u64, 0u64);
    let mut q: Vec<[usize; 2]> = Vec::with_capacity(256);
    let mut at = 0;
    while at < pages {
        q.clear();
        while at < pages && q.len() < 256 {
            q.push([base + at * PAGE, 0]);
            at += step;
        }
        // SAFETY: our own process; `q` holds that many entries of two words, as the call's structure is laid out.
        if unsafe { K32QueryWorkingSetEx(GetCurrentProcess(), q.as_mut_ptr().cast(), size_of_val(&q[..]) as u32) } != 0 {
            held += q.iter().filter(|e| e[1] & 1 != 0).count() as u64;
            asked += q.len() as u64;
        }
    }
    if asked == 0 { 0 } else { (len as f64 * held as f64 / asked as f64) as u64 }
}

/// Takes `[base, base + len)` out of the working set, `piece` bytes at a
/// time with 2 ms after each `work` of it, each piece only while the range is
/// still that view. Returns the pieces skipped (must be 0).
fn take_out(view: &CacheView, piece: usize, work: Duration) -> u64 {
    use windows_sys::Win32::System::Memory::VirtualUnlock;
    let mut at = view.base;
    let end = view.base + view.len;
    let mut skipped = 0;
    let mut from = Instant::now();
    while at < end {
        let n = piece.min(end - at);
        if !still_view(view.base, at)
            || !still_view(view.base, at + n - 1)
            || mapped_path(at).as_deref() != Some(view.path.as_str())
        {
            skipped += (end - at).div_ceil(piece) as u64;
            break;
        }
        // SAFETY: a view of the process's own, checked just above; on memory
        // that is not locked the call fails with ERROR_NOT_LOCKED and has
        // taken the pages out of the working set.
        unsafe { VirtualUnlock(at as *const _, n) };
        at += n;
        if from.elapsed() >= work {
            std::thread::sleep(Duration::from_millis(2));
            from = Instant::now();
        }
    }
    skipped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_driver_cache() {
        assert!(is_driver_cache(
            r"\Device\HarddiskVolume3\Users\x\AppData\Local\NVIDIA\DXCache\408da91c99a368bd.nvph"
        ));
        assert!(is_driver_cache(
            r"\Device\HarddiskVolume3\Users\x\AppData\Local\NVIDIA\DxCache\0002a91c.nvph"
        ));
        assert!(!is_driver_cache(
            r"\Device\HarddiskVolume3\Users\x\AppData\Local\D3DSCache\31ef\a.dxcache-shm"
        ));
        let amd = r"\Device\HarddiskVolume2\Users\x\AppData\Local\AMD\DxcCache\4d539137.e3a422c4.7deb3888.1ca2d36e.0.parc";
        assert!(is_amd_cache(amd) && !is_driver_cache(amd));
        assert!(is_amd_cache(&amd.replace("DxcCache", "VkCache")));
        assert!(!is_amd_cache(&amd.replace("DxcCache", "CN")));
        assert!(!is_amd_cache(r"\Device\HarddiskVolume3\Users\x\AppData\Local\NVIDIA\DXCache\a.nvph"));
    }

    #[test]
    fn a_pass_is_told_of_at_first_and_then_now_and_again() {
        let long_ago = Instant::now().checked_sub(Duration::from_secs(301));
        assert!(tells(1, None) && tells(5, Some(Instant::now())));
        assert!(!tells(6, Some(Instant::now())));
        assert!(long_ago.is_none_or(|at| tells(6, Some(at))));
    }

    /// A mapped file's pages leave the working set and read the same afterwards.
    #[test]
    fn a_views_pages_go_and_come_back_as_they_were() {
        use std::io::Write;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Memory::*;
        const LEN: usize = 24 << 20;
        let path = std::env::temp_dir().join(format!("larp-drivercache-{}.parc", std::process::id()));
        let bytes: Vec<u8> = (0..LEN).map(|n| (n / PAGE) as u8 ^ 0x5a).collect();
        std::fs::File::create(&path).unwrap().write_all(&bytes).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        // SAFETY: a read-only view of a file of this test's own, unmapped below, read only while mapped.
        unsafe {
            let mapping = CreateFileMappingW(file.as_raw_handle(), std::ptr::null(), PAGE_READONLY, 0, 0, std::ptr::null());
            assert!(!mapping.is_null());
            let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
            let base = view.Value as usize;
            assert_ne!(base, 0);
            let mapped = std::slice::from_raw_parts(base as *const u8, LEN);
            let same = || (0..LEN).step_by(PAGE).all(|at| mapped[at] == bytes[at]);
            assert!(same());
            let whole = CacheView { base, len: LEN, path: mapped_path(base).unwrap() };
            assert!(stands(&whole));
            // The system's notes and its pages say the same, and the search finds it.
            let noted = region(base + LEN / 2).unwrap();
            assert_eq!((noted.base, noted.size, noted.flags & DATA_FILE), (base, LEN, DATA_FILE));
            assert_eq!(query(base).unwrap().AllocationBase as usize, base);
            assert!(still_view(base, base + LEN - 1) && !still_view(base, base + LEN) && !still_view(base + PAGE, base));
            assert!(find(|path| path.contains("larp-drivercache-")).contains(&whole));
            assert!(region(8).is_none(), "nothing is ever mapped there");
            assert!(about_resident(base, LEN) > (LEN / 10 * 9) as u64, "{}", about_resident(base, LEN));
            assert_eq!(take_out(&whole, AMD_PIECE, AMD_WORK), 0);
            assert!(about_resident(base, LEN) < (LEN / 10) as u64, "{}", about_resident(base, LEN));
            assert!(same());
            // Not what it was: nothing is touched.
            assert!(!stands(&CacheView { len: LEN / 2, ..whole.clone() }));
            let another = CacheView { path: "another".into(), ..whole };
            assert_eq!(take_out(&another, AMD_PIECE, AMD_WORK), (LEN / AMD_PIECE) as u64);
            assert_ne!(UnmapViewOfFile(view), 0);
            CloseHandle(mapping);
        }
        drop(file);
        let _ = std::fs::remove_file(&path);
    }

    /// The files this process has mapped once the PC's own driver has made pipelines: whether a driver keeps
    /// its shader cache in the process's memory at all. By hand, on the card asked about.
    #[test]
    #[ignore = "asks the PC's own driver"]
    fn the_files_mapped_after_pipelines_are_made() {
        use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, Fxc::D3DCompile};
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::core::{PCSTR, s};
        let views = |when: &str| {
            let (mut at, mut files, mut all) = (0usize, Vec::new(), 0u64);
            while let Some(m) = query(at) {
                let base = m.BaseAddress as usize;
                if m.Type == windows_sys::Win32::System::Memory::MEM_MAPPED {
                    all += m.RegionSize as u64;
                    if m.AllocationBase as usize == base {
                        let len = view_len(base);
                        if let Some(path) = mapped_path(base) {
                            files.push((len >> 10, resident(base, len) >> 10, path));
                        }
                    }
                }
                match base.checked_add(m.RegionSize) {
                    Some(next) if next > at => at = next,
                    _ => break,
                }
            }
            files.sort();
            println!("{when}: {} KB of mapped regions", all >> 10);
            for (len, held, path) in files {
                println!("  {len} KB, {held} KB resident: {path}");
            }
        };
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain calls of the runtime; every pointer is to a live value of this function.
        unsafe {
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
            let device = device.unwrap();
            views("before");
            let free = || crate::host::available_physical_ram().unwrap() >> 20;
            let (caches, before, at) = (find(is_amd_cache), free(), Instant::now());
            let about: u64 = caches.iter().map(|v| about_resident(v.base, v.len)).sum();
            let missed: u64 = caches.iter().map(|v| take_out(v, AMD_PIECE, AMD_WORK)).sum();
            println!(
                "let go: about {} MB of {} views in {} ms, {missed} pieces missed, RAM free {before} -> {} MB",
                about >> 20,
                caches.len(),
                at.elapsed().as_millis(),
                free()
            );
            views("let go");
            for view in &caches {
                let from = Instant::now();
                let region = query(view.base).map_or(0, |m| m.RegionSize);
                let (asked, from) = (from.elapsed().as_micros(), Instant::now());
                let len = view_len(view.base);
                let (length, from) = (from.elapsed().as_micros(), Instant::now());
                let named = mapped_path(view.base + view.len - PAGE).is_some();
                println!(
                    "asking about {} MB: VirtualQuery {asked} us ({} MB), view_len {length} us ({} MB), its path {} us ({named})",
                    view.len >> 20,
                    region >> 20,
                    len >> 20,
                    from.elapsed().as_micros()
                );
            }
            let from = Instant::now();
            println!("find: {} views in {} ms", find(is_amd_cache).len(), from.elapsed().as_millis());
            // How long the process's working set is locked at a time, by the size of a piece.
            if let Some(view) = caches.iter().max_by_key(|v| v.len) {
                let len = view.len.min(1 << 30);
                for piece in [1usize, 4, 16, 64].map(|mb| mb << 20) {
                    let mut sum = 0u64;
                    for at in (0..len).step_by(PAGE) {
                        sum += u64::from(std::ptr::read_volatile((view.base + at) as *const u8));
                    }
                    let held = about_resident(view.base, len) >> 20;
                    let mut took = Vec::new();
                    for at in (0..len).step_by(piece) {
                        let from = Instant::now();
                        windows_sys::Win32::System::Memory::VirtualUnlock((view.base + at) as *const _, piece.min(len - at));
                        took.push(from.elapsed().as_micros());
                    }
                    let whole: u128 = took.iter().sum();
                    took.sort_unstable();
                    println!(
                        "pieces of {} MB: {held} MB held, {} calls, {} us in all, median {} us, longest {} us ({})",
                        piece >> 20,
                        took.len(),
                        whole,
                        took[took.len() / 2],
                        took[took.len() - 1],
                        sum % 2
                    );
                }
            }
            let many = std::env::var("LARP_TEST_PIPELINES").ok().and_then(|n| n.parse().ok()).unwrap_or(64);
            let made: Vec<ID3D12PipelineState> = (0..many)
                .map(|n| {
                    let source = format!(
                        "RWByteAddressBuffer b : register(u0); [RootSignature(\"UAV(u0)\")] [numthreads(8, 8, 1)] \
                         void main(uint3 i : SV_DispatchThreadID) {{ uint v = i.y * {n} + {}; [loop] for (uint k = 0; \
                         k < i.x + {n}; ++k) v = (v ^ k) * 16777619u; b.Store(i.x * 4, v); }}",
                        std::process::id()
                    );
                    let mut code = None;
                    D3DCompile(source.as_ptr().cast(), source.len(), PCSTR::null(), None, None, s!("main"), s!("cs_5_1"), 0, 0, &mut code, None)
                        .unwrap();
                    let code = code.unwrap();
                    let bytes = std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
                    let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes).unwrap();
                    let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&root),
                        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() },
                        ..Default::default()
                    };
                    device.CreateComputePipelineState(&desc).unwrap()
                })
                .collect();
            std::thread::sleep(Duration::from_secs(2));
            views(&format!("after {} pipelines", made.len()));
        }
    }
}
