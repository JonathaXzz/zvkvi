//! How long other programs had the card (`LARP_CARD_OTHERS`; 0: not asked).
//!
//! The card runs one program's work at a time on a queue. A session had some forty frames of 65 to 90 ms with our lists
//! back to back on the card and single ones of them, never the same, 15 ms longer than ever: work of another program
//! between them looks like that, and so does a card that slowed down by itself. The system counts the time each program
//! had each of the card's queues; what all of them had less what this one had is the others'. The late frame's line
//! says it (`card_others_ms`), and every [`TOLD`] a line says who they are where it is worth one.
//!
//! Asked on a thread of its own: each question takes the system some microseconds, but behind its lock on the card.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LUID};

/// Between two looks at the sums, and between two lines.
const LOOK: Duration = Duration::from_millis(10);
const TOLD: Duration = Duration::from_secs(10);
/// Others are named from this share of the time on.
const WORTH: f64 = 0.01;

/// `D3DKMT_QUERYSTATISTICS` (d3dkmthk.h) of 64-bit programs: what of the answer is not named here is not looked at.
#[repr(C)]
struct Statistics {
    of: u32,
    adapter: LUID,
    process: HANDLE,
    /// Of the adapter: how many segments and how many queues (nodes), 32 bits each. Of a node, and of a process on a
    /// node: the time it ran, in 100 ns, first.
    answer: [u64; 97],
    node: u64,
}
const _: () = assert!(size_of::<Statistics>() == 808);

const OF_ADAPTER: u32 = 0;
const OF_NODE: u32 = 5;
const OF_PROCESS_ON_NODE: u32 = 6;

#[link(name = "gdi32", kind = "raw-dylib")]
unsafe extern "system" {
    fn D3DKMTQueryStatistics(asked: *mut Statistics) -> i32;
}

fn ask(of: u32, adapter: LUID, process: HANDLE, node: u32) -> Option<u64> {
    let mut asked = Statistics { of, adapter, process, answer: [0; 97], node: u64::from(node) };
    // SAFETY: the structure as the system declares it, of its size, alive for the call.
    (unsafe { D3DKMTQueryStatistics(&mut asked) } >= 0).then_some(asked.answer[0])
}

/// The card's queues.
fn nodes(adapter: LUID) -> u32 {
    ask(OF_ADAPTER, adapter, std::ptr::null_mut(), 0).map_or(0, |counts| (counts >> 32) as u32).min(64)
}

/// What a process ran on these queues so far, in 100 ns; of all of them where none is given.
fn ran(adapter: LUID, process: Option<HANDLE>, on: &[u32]) -> u64 {
    let (of, process) = process.map_or((OF_NODE, std::ptr::null_mut()), |process| (OF_PROCESS_ON_NODE, process));
    on.iter().filter_map(|&node| ask(of, adapter, process, node)).sum()
}

/// What the others ran since the start, in microseconds.
static OTHERS_US: AtomicU64 = AtomicU64::new(0);

pub(crate) fn others_us() -> u64 {
    OTHERS_US.load(Relaxed)
}

/// Looks at the card with this LUID from here on.
pub(crate) fn start(adapter: windows::Win32::Foundation::LUID) {
    static STARTED: OnceLock<()> = OnceLock::new();
    if !crate::host::hitches_on() || std::env::var("LARP_CARD_OTHERS").is_ok_and(|v| v.trim() == "0") {
        return;
    }
    let adapter = LUID { LowPart: adapter.LowPart, HighPart: adapter.HighPart };
    STARTED.get_or_init(|| {
        let _ = std::thread::Builder::new().name("larp-card-others".into()).spawn(move || look(adapter));
    });
}

/// What the others had since the look before, by the sums of all and of this program; never less than nothing, as the
/// two are not asked at one moment.
struct Others {
    before: Option<u64>,
}

impl Others {
    fn next(&mut self, all: u64, own: u64) -> u64 {
        let others = all.saturating_sub(own);
        let since = self.before.map_or(0, |before| others.saturating_sub(before));
        // What a look counted too much the next ones count less.
        self.before = Some(self.before.map_or(others, |before| before.max(others)));
        since
    }
}

fn look(adapter: LUID) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };
    let nodes = nodes(adapter);
    if nodes == 0 {
        return;
    }
    // It looks for some microseconds a time; late looks would put one frame's others into the next one.
    // SAFETY: the calling thread's own pseudo handle.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
    let used = || -> Vec<u32> {
        (0..nodes).filter(|&node| ask(OF_NODE, adapter, std::ptr::null_mut(), node).is_some_and(|ran| ran > 0)).collect()
    };
    let mut on = used();
    let mut others = Others { before: None };
    let mut told = (Instant::now(), others_us(), programs(adapter, &on));
    loop {
        std::thread::sleep(LOOK);
        // SAFETY: a pseudo handle, valid in this process.
        let own = ran(adapter, Some(unsafe { GetCurrentProcess() }), &on);
        let since = others.next(ran(adapter, None, &on), own);
        OTHERS_US.fetch_add(since / 10, Relaxed);
        let passed = told.0.elapsed();
        if passed < TOLD {
            continue;
        }
        let had = others_us();
        let share = (had - told.1) as f64 / passed.as_micros() as f64;
        let now = programs(adapter, &on);
        if share >= WORTH {
            tracing::info!(
                "other programs on the card: {:.1}% of the last {:.0} s{} (LARP_CARD_OTHERS)",
                share * 100.0,
                passed.as_secs_f64(),
                most(&told.2, &now, passed)
            );
        }
        told = (Instant::now(), had, now);
        let now = used();
        if now != on {
            // Another set of sums.
            on = now;
            others.before = None;
        }
    }
}

/// The three programs that had most of the card between two looks.
fn most(before: &HashMap<u32, (String, u64)>, now: &HashMap<u32, (String, u64)>, passed: Duration) -> String {
    let mut had: Vec<(&str, u64)> = now
        .iter()
        .map(|(pid, (name, ran))| (name.as_str(), ran.saturating_sub(before.get(pid).map_or(*ran, |before| before.1))))
        .filter(|(_, ran)| *ran > 0)
        .collect();
    had.sort_by_key(|&(name, ran)| (std::cmp::Reverse(ran), name));
    let named = had.iter().take(3).map(|(name, ran)| {
        format!("{name} {:.1}%", *ran as f64 / 10.0 / passed.as_micros() as f64 * 100.0)
    });
    let named: Vec<String> = named.collect();
    if named.is_empty() { String::new() } else { format!(": {}", named.join(", ")) }
}

/// The other programs that ever ran on these queues, by their number: the name and the time, in 100 ns. Without those
/// the system does not let this one ask about.
fn programs(adapter: LUID, on: &[u32]) -> HashMap<u32, (String, u64)> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_INFORMATION};
    let mut found = HashMap::new();
    // SAFETY: the snapshot and each process's handle are closed here, and the entry has its size set.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            let pid = entry.th32ProcessID;
            let own = pid == std::process::id();
            let process = if own { std::ptr::null_mut() } else { OpenProcess(PROCESS_QUERY_INFORMATION, 0, pid) };
            if !process.is_null() {
                let had = ran(adapter, Some(process), on);
                CloseHandle(process);
                if had > 0 {
                    let end = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                    found.insert(pid, (String::from_utf16_lossy(&entry.szExeFile[..end]), had));
                }
            }
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_others_are_what_all_had_less_what_this_one_had() {
        let mut others = Others { before: None };
        // What was before the first look does not count.
        assert_eq!(others.next(1_000, 400), 0);
        assert_eq!(others.next(1_500, 900), 0);
        assert_eq!(others.next(2_500, 1_400), 500);
        // This one's sum asked a little later than all of them's: too little now, not too much later.
        assert_eq!(others.next(2_600, 1_600), 0);
        assert_eq!(others.next(2_800, 1_650), 50);
    }

    #[test]
    fn the_three_with_the_most_are_named() {
        let of = |ran: [u64; 5]| -> HashMap<u32, (String, u64)> {
            ran.iter().enumerate().map(|(i, &ran)| (i as u32, (format!("p{i}.exe"), ran))).collect()
        };
        let mut before = of([100, 200, 300, 400, 500]);
        // Started in between: what it had before is not known.
        before.remove(&4);
        let now = of([100, 100_200, 1_000_300, 50_400, 9_000_000]);
        assert_eq!(most(&before, &now, Duration::from_secs(1)), ": p2.exe 10.0%, p1.exe 1.0%, p3.exe 0.5%");
        assert_eq!(most(&now, &now, Duration::from_secs(1)), "");
    }

    /// The system answers for the card this PC shows its desktop with.
    #[test]
    fn the_system_tells_what_ran_on_a_card() {
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
        // SAFETY: plain DXGI calls.
        let Some(luid) = (unsafe {
            CreateDXGIFactory1::<IDXGIFactory1>()
                .and_then(|factory| factory.EnumAdapters1(0))
                .and_then(|adapter| adapter.GetDesc1())
                .ok()
        })
        .map(|desc| LUID { LowPart: desc.AdapterLuid.LowPart, HighPart: desc.AdapterLuid.HighPart }) else {
            return;
        };
        let nodes = nodes(luid);
        if nodes == 0 {
            return;
        }
        let on: Vec<u32> = (0..nodes).collect();
        let all = ran(luid, None, &on);
        let some: u64 = programs(luid, &on).values().map(|(_, ran)| ran).sum();
        println!("{nodes} queues, {} ms of work since the start, {} ms of it by programs that can be asked about", all / 10_000, some / 10_000);
        assert!(all > 0);
        assert!(ran(luid, None, &on) >= all);
    }
}
