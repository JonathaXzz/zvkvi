//! What the line of a late frame says beside the waits ([`crate::host`], `LARP_HITCH_MS`): how long each stage of
//! preparing the submissions took, how much of it the submitting thread ran at all, and what the system read back
//! from the pagefile and the mapped files meanwhile.
//!
//! A stage that took 60 ms with 60 ms of the thread's own time is work. The same stage with hardly any is a thread
//! that stood still: for a lock or a driver call, or, if pages were read at that moment, for memory the system had
//! taken away. A session of 89 minutes had ten frames of 50 to 103 ms in the preparing with the card empty, and
//! nothing on the line told which of the three it was.

use std::cell::Cell;
use std::sync::OnceLock;
use std::time::Instant;

use crate::host::{HITCH_PREP_CPU, hitches_on, note_hitch_us};

thread_local! {
    /// The stage this thread is in, by its place in the late frame's line, and since when.
    static STAGE: Cell<Option<(usize, Instant)>> = const { Cell::new(None) };
}

/// The next stage of a submission's preparing (`None`: what follows has no place of its own).
#[inline]
pub(crate) fn stage(next: Option<usize>) {
    if !hitches_on() {
        return;
    }
    STAGE.with(|stage| {
        if next.is_none() && stage.get().is_none() {
            return;
        }
        let now = Instant::now();
        if let Some((place, since)) = stage.replace(next.map(|place| (place, now))) {
            note_hitch_us(place, (now - since).as_micros() as u64);
        }
    });
}

/// The time stamp counter, which `QueryThreadCycleTime` counts in (it runs at one rate whatever the core's clock).
fn counter() -> u64 {
    // SAFETY: a plain read of the counter.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// The counter's ticks in a microsecond, measured since the first call; 0 until that is a second ago.
fn ticks_per_us() -> f64 {
    static FROM: OnceLock<(u64, Instant)> = OnceLock::new();
    static RATE: OnceLock<f64> = OnceLock::new();
    if let Some(&rate) = RATE.get() {
        return rate;
    }
    let &(ticks, at) = FROM.get_or_init(|| (counter(), Instant::now()));
    let elapsed = at.elapsed();
    if elapsed.as_secs() < 1 {
        return 0.0;
    }
    *RATE.get_or_init(|| counter().saturating_sub(ticks) as f64 / elapsed.as_micros() as f64)
}

/// The cycles this thread has run so far.
fn ran() -> u64 {
    use windows_sys::Win32::System::Threading::GetCurrentThread;
    use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;
    let mut cycles = 0;
    // SAFETY: the calling thread's own pseudo handle, and a counter the call fills in.
    if unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) } == 0 { 0 } else { cycles }
}

/// From here on the thread's own time counts ([`running_ends`]).
pub(crate) fn running() -> u64 {
    if hitches_on() { ran() } else { 0 }
}

/// Counts the time this thread itself ran since [`running`], in the kernel too.
pub(crate) fn running_ends(from: u64) {
    if from == 0 {
        return;
    }
    let rate = ticks_per_us();
    if rate > 0.0 {
        note_hitch_us(HITCH_PREP_CPU, (ran().saturating_sub(from) as f64 / rate) as u64);
    }
}

/// The system's counts of pages, since it started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pages {
    /// Faults of this process, those answered from RAM too.
    pub(crate) faults: u32,
    /// Pages read from a disk for a fault, for the whole system (the pagefile and mapped files).
    pub(crate) read: u32,
}

impl Pages {
    /// What came since `before`.
    pub(crate) fn since(self, before: Pages) -> Pages {
        Pages { faults: self.faults.wrapping_sub(before.faults), read: self.read.wrapping_sub(before.read) }
    }
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, information: *mut core::ffi::c_void, length: u32, returned: *mut u32) -> i32;
}

/// `SystemPerformanceInformation`, and the place of `PageReadCount` in it: behind four 64-bit counts, three of
/// operations, the free pages, three of the commit and five kinds of faults.
const PERFORMANCE: u32 = 2;
const PAGES_READ: usize = 4 * 8 + (3 + 1 + 3 + 5) * 4;

/// The counts now, without what the system does not tell.
pub(crate) fn pages() -> Pages {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: plain data the call fills in.
    let mut memory: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    memory.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: a sized structure and the process's own pseudo handle.
    let told = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut memory, memory.cb) } != 0;
    let mut system = [0u32; 256];
    let mut returned = 0;
    // SAFETY: a buffer of the length given, larger than the structure is.
    let status = unsafe {
        NtQuerySystemInformation(PERFORMANCE, system.as_mut_ptr().cast(), size_of_val(&system) as u32, &mut returned)
    };
    Pages {
        faults: if told { memory.PageFaultCount } else { 0 },
        read: if status >= 0 && returned as usize > PAGES_READ { system[PAGES_READ / 4] } else { 0 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_a_thread_ran_is_not_the_time_that_passed() {
        assert!(ticks_per_us() >= 0.0);
        let (from, at) = (counter(), Instant::now());
        let before = ran();
        std::thread::sleep(std::time::Duration::from_millis(1050));
        let slept = ran() - before;
        let rate = ticks_per_us();
        let measured = (counter() - from) as f64 / at.elapsed().as_micros() as f64;
        assert!((rate / measured - 1.0).abs() < 0.05, "{rate} {measured}");
        assert!(slept as f64 / rate < 20_000.0, "asleep: {} us", slept as f64 / rate);
        // Work counts as it passes, but for what the scheduler gives others.
        let (before, at) = (ran(), Instant::now());
        let mut n = 0u64;
        while at.elapsed().as_millis() < 60 {
            n = std::hint::black_box(n + 1);
        }
        let worked = (ran() - before) as f64 / rate;
        assert!((20_000.0..75_000.0).contains(&worked), "{worked}");
    }

    #[test]
    fn a_page_touched_first_is_a_fault_of_this_process() {
        let before = pages();
        let mut fresh = vec![0u8; 64 << 20];
        for at in (0..fresh.len()).step_by(4096) {
            fresh[at] = std::hint::black_box(1);
        }
        let since = pages().since(before);
        assert!(since.faults >= 1000, "{since:?}");
        assert!(before.read != 0, "the system's count of pages read is told: {before:?}");
        assert_eq!(Pages { faults: 1, read: 0 }.since(Pages { faults: u32::MAX, read: 0 }).faults, 2);
    }
}
