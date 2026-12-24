//! Intel `libxess_fg.dll` multi-frame pacing.
//!
//! Above 2x the provider's own present loop hands every generated frame to
//! the swap chain back to back and only schedules the burst's last frame, so
//! the extra pictures arrive as one clump followed by a gap. This ports the
//! pacing engine from OptiScaler / AMD-NR's `XeFGPacing.h` (Coldwood1026,
//! GPL-3.0): the 16-byte present, scheduler and deadline thunks of the known
//! 1.3.1.78 build are redirected so each generated frame is scheduled (or,
//! when the provider's scheduler is dormant, wall-clock paced) on its own
//! time slot.
//!
//! What the provider goes by is when the card finished a burst's pictures:
//! the first one is on the screen then (it was presented ahead of the card,
//! on the title's thread, behind a wait of the present queue's), and each one
//! after it a slot later. A burst that is done early therefore follows the
//! last one too closely. At all counts (2x too) its pictures are spread
//! instead over the time from the last burst's end to its own ([`Even`]): the
//! first one is held back on that same queue ([`Gate`]), and the last one
//! keeps its place, since the title may only go on after it.
//!
//! For that same reason the times are not taken as they come. The title's
//! queue and its presenting thread stand until a burst's last picture is
//! presented; were the pictures spread over the time between two bursts as
//! measured, the card's wait for them would be part of what the next ones are
//! spread over. Where a burst takes longer to be made than a step (at 6x a few
//! milliseconds more are enough: another program drawing, a card that lowered
//! its clock), each frame then takes as many times that as there are pictures,
//! or whatever the last one took, and the card is idle for most of it, its
//! clock lower still. So the card's wait is measured ([`Ready`]) and left out,
//! and the last picture leaves early enough for the card to go on without one
//! ([`Even::spread`]).

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::ptr::{self, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12CommandQueue, ID3D12Device, ID3D12Fence};
use windows::core::Interface;
use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW, GetCurrentProcess, GetCurrentThread,
    SYNCHRONIZATION_SYNCHRONIZE, SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY_HIGHEST, TIMER_MODIFY_STATE,
    WaitForMultipleObjects, WaitForSingleObject,
};

const PRESENT_THUNK_RVA: u32 = 0x25C0;
const NATIVE_PRESENT_RVA: u32 = 0x21F730;
const PACED_CALLER_RVA: u32 = 0x2202ED;
const LAST_FRAME_CALLER_RVA: u32 = 0x220467;
/// The queue all pictures are copied to the back buffer and presented on, in
/// the provider's context.
const PRESENT_QUEUE_OFFSET: usize = 0x10;
/// Where a burst's first picture is presented: on the title's thread, once the
/// burst before it is through. It is in the back buffer by then as far as the
/// queue is concerned (copied there on it just before).
const FIRST_FRAME_CALLER_RVA: u32 = 0x220DB2;
/// What follows the first picture (`0x2BB0 -> 0x21F630`): the present queue
/// signals a fence behind it, and the title's queue waits for that before the
/// burst's other pictures and the title's next work. The whole function is
/// compared before one half of it is done without the other.
const AFTER_FIRST_THUNK_RVA: u32 = 0x2BB0;
const AFTER_FIRST_FN_RVA: u32 = 0x21F630;
const AFTER_FIRST_FN_EXPECTED: [u8; 92] = [
    0x48, 0x89, 0x5C, 0x24, 0x08, 0x57, 0x48, 0x83, 0xEC, 0x20, 0x48, 0xFF, 0x81, 0x18, 0x01, 0x00, 0x00, 0x48, 0x8B,
    0xF9, 0x48, 0x8B, 0x99, 0x18, 0x01, 0x00, 0x00, 0x48, 0x8B, 0x49, 0x10, 0x4C, 0x8B, 0xC3, 0x48, 0x8B, 0x97, 0x08,
    0x01, 0x00, 0x00, 0x48, 0x8B, 0x01, 0x48, 0x8B, 0x40, 0x70, 0xFF, 0x15, 0xBA, 0x39, 0x3C, 0x01, 0x48, 0x8B, 0x4F,
    0x08, 0x4C, 0x8B, 0xC3, 0x48, 0x8B, 0x97, 0x08, 0x01, 0x00, 0x00, 0x48, 0x8B, 0x01, 0x48, 0x8B, 0x40, 0x78, 0x48,
    0x8B, 0x5C, 0x24, 0x30, 0x48, 0x83, 0xC4, 0x20, 0x5F, 0x48, 0xFF, 0x25, 0x94, 0x39, 0x3C, 0x01,
];
/// In the provider's context: the fence it signals there, and its last value.
const PRESENTED_FENCE_OFFSET: usize = 0x108;
const PRESENTED_VALUE_OFFSET: usize = 0x118;
const LIMITER_ENABLED_OFFSET: usize = 0x340;
const BURST_LIMITER_FIELD: usize = 0x28;
const SCHED_THUNK_RVA: u32 = 0x3100;
const SCHED_FN_RVA: u32 = 0x21EE30;
const BURST_GATE_OFFSET: usize = 0xC0;
const SCHED_LIMITER_OFFSET: usize = 0x340;
const SCHED_ENABLE_OFFSET: usize = 0x341;
const RING_SNAPSHOT_FN_RVA: u32 = 0x224CF0;
const RING_OFFSET: usize = 0x168;
const TIMESTAMP_THUNK_RVA: u32 = 0x3430;
const TIMESTAMP_FN_RVA: u32 = 0x224B30;
const RING_MEASURED_OFFSET: usize = 0x1B8;
/// When the card finished the burst's pictures (nanoseconds of the
/// performance counter), in the record a deadline is reckoned from.
const RECORD_DONE_OFFSET: usize = 0x20;

const THUNK_SIZE: usize = 16;

const TIMESTAMP_THUNK_EXPECTED: [u8; THUNK_SIZE] = [
    0xE9, 0xFB, 0x16, 0x22, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
];
const SCHED_THUNK_EXPECTED: [u8; THUNK_SIZE] = [
    0xE9, 0x2B, 0xBD, 0x21, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
];
const AFTER_FIRST_THUNK_EXPECTED: [u8; THUNK_SIZE] = [
    0xE9, 0x7B, 0xCA, 0x21, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
];
const PRESENT_THUNK_EXPECTED: [u8; THUNK_SIZE] = [
    0xE9, 0x6B, 0xD1, 0x21, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC,
];

const SAMPLE_COUNT: usize = 15;
/// Bursts seen before one is spread.
const FEWEST_SAMPLES: i32 = 4;
/// After a late frame, a burst may end later than it needs to, so that the
/// next one's pictures are not squeezed ([`Even::most_late`]): by this part of
/// a frame, or more where that leaves the title, which waits for that end,
/// [`TITLE_NS`] for its next submission before the card is through; at most by
/// [`MOST_LATE`].
const LATE: i64 = 40;
const MOST_LATE: i64 = 4;
const TITLE_NS: i64 = 9_000_000;
/// [`TITLE_NS`] where a thread of ours makes the present (`crate::presentahead`): the title's next submission waits
/// for that end ready to go.
const AHEAD_NS: i64 = 3_000_000;
/// The delay is worked off again by this part of a frame each burst.
const CATCH_UP: i64 = 50;
/// The frames whose times [`Ready`] keeps.
const READY_KEPT: usize = 8;
/// How many pictures later [`Seen`] asks when the card was through with one: by then it is.
const SEEN_BEHIND: usize = 6;
/// The card's work for a burst is waited for this long before its first
/// picture is let go without it.
const LONGEST_MADE_MS: u32 = 1_000;
/// The longest a presented picture is taken to need until it is out.
const LONGEST_LEAD_NS: i64 = 5_000_000;
const SCHED_LOG_LIMIT: i32 = 4;
const STATS_WINDOW_NS: i64 = 5_000_000_000;
/// A gap between two burst starts longer than this (under 4 real frames a
/// second) is a stall (loading, alt-tab, a hitch), not a frame: it is not
/// taken as a sample, so the pacing does not stretch the next bursts by it.
const MAX_PERIOD_NS: i64 = 250_000_000;

type PresentFn = unsafe extern "system" fn(*mut c_void, u32, u32, u64, *mut c_void, *mut c_void, u64) -> i64;
type SchedFn = unsafe extern "system" fn(*mut c_void, *mut c_void, u8, *mut c_void, u32) -> u8;
type RingSnapshotFn = unsafe extern "system" fn(*mut c_void, *mut c_void) -> *mut c_void;
type TimestampFn = unsafe extern "system" fn(*mut c_void, *mut i64, *mut c_void, *mut c_void, u32, u32) -> *mut c_void;

/// The `frameRenderTime` last handed to the provider, for the report.
static FED_FRAME_TIME_BITS: AtomicU64 = AtomicU64::new(0);

struct State {
    base: usize,
    native_present: Option<PresentFn>,
    enabled: bool,
    freq: i64,
    last_burst_qpc: i64,
    period_ns: i64,
    interval_qpc: i64,
    target_qpc: i64,
    samples: [i64; SAMPLE_COUNT],
    sample_count: i32,
    sample_pos: i32,
    paced_frames: i64,
    paced_bursts: i64,
    logged_first_burst: bool,
    sched_native: Option<SchedFn>,
    ring_snapshot: Option<RingSnapshotFn>,
    sched_logged: i32,
    sched_last_index: u64,
    sched_calls: i64,
    sched_refused: i64,
    ts_native: Option<TimestampFn>,
    ring: *mut u8,
    next_deadline_ns: i64,
    burst_step_ns: i64,
    last_ts_index: u32,
    last_ts_count_plus1: u32,
    /// Each burst is spread from the end of the last one
    /// (`LARP_XESS_FG_EVEN=0`: its first picture is shown as soon as it is
    /// made).
    even_on: bool,
    gate: Option<Gate>,
    after_first_native: Option<AfterFirstFn>,
    /// The first picture just presented is behind the gate.
    first_held: bool,
    /// When the last burst's last picture was out.
    last_out_ns: i64,
    /// How long before a picture is out it is presented, by the provider's own
    /// measure.
    lead_ns: i64,
    shown: Shown,
}

impl State {
    const fn new() -> State {
        State {
            base: 0,
            native_present: None,
            enabled: false,
            freq: 0,
            last_burst_qpc: 0,
            period_ns: 0,
            interval_qpc: 0,
            target_qpc: 0,
            samples: [0; SAMPLE_COUNT],
            sample_count: 0,
            sample_pos: 0,
            paced_frames: 0,
            paced_bursts: 0,
            logged_first_burst: false,
            sched_native: None,
            ring_snapshot: None,
            sched_logged: 0,
            sched_last_index: u64::MAX,
            sched_calls: 0,
            sched_refused: 0,
            ts_native: None,
            ring: null_mut(),
            next_deadline_ns: 0,
            burst_step_ns: 0,
            last_ts_index: 0,
            last_ts_count_plus1: 0,
            even_on: false,
            gate: None,
            after_first_native: None,
            first_held: false,
            last_out_ns: 0,
            lead_ns: 0,
            shown: Shown::new(),
        }
    }
}

/// Where the pictures of a burst go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Spread {
    /// When the card had made them, and when the first one is shown.
    done_ns: i64,
    start_ns: i64,
    /// From each picture to the next.
    step_ns: i64,
    /// How long the card had stood still before it made them, for the last picture of the burst before.
    stood_ns: i64,
}

/// The latest [`SAMPLE_COUNT`] of a time.
struct Latest {
    samples: [i64; SAMPLE_COUNT],
    seen: i32,
    at: i32,
    median_ns: i64,
}

impl Latest {
    const fn new() -> Latest {
        Latest { samples: [0; SAMPLE_COUNT], seen: 0, at: 0, median_ns: 0 }
    }

    fn push(&mut self, ns: i64) {
        self.median_ns = push_sample(&mut self.samples, &mut self.seen, &mut self.at, ns);
    }
}

/// Spreads bursts evenly.
struct Even {
    /// When the card finished the last burst's pictures.
    done_ns: i64,
    /// The time from one burst to the next, less what the card stood still in it for the last picture of a burst: what a
    /// frame takes when nothing holds it back.
    frame: Latest,
    /// The time from when the card may begin a burst (the title's frame is there and the burst before is over) to when
    /// it is made.
    making: Latest,
}

impl Even {
    const fn new() -> Even {
        Even { done_ns: 0, frame: Latest::new(), making: Latest::new() }
    }

    /// Until when the first picture of the burst `held` may have to be held. A burst made later than this is not held.
    fn beat(&self, held: &Held) -> Option<i64> {
        (self.frame.seen >= FEWEST_SAMPLES && held.last_ns > 0 && held.pictures > 1)
            .then(|| held.last_ns + self.frame.median_ns / held.pictures)
    }

    /// How much later than it needs to a burst of `pictures` may end, for the title's sake.
    fn most_late(&self, pictures: i64) -> i64 {
        let frame = self.frame.median_ns;
        let title_ns = if AHEAD.load(Relaxed) { AHEAD_NS } else { TITLE_NS };
        (frame / pictures - title_ns).clamp(frame / LATE, frame / MOST_LATE)
    }

    /// The card finished the burst `held` at `done_ns`, and the title's frame before it at `ready_ns` (0: not known).
    /// This burst's last picture goes where it would have gone anyway, an even step per picture after the first was
    /// made, or a little later ([`Even::most_late`]): the title waits for it. So does the card: it is presented by the
    /// time the next frame is there, going by the last ones, even where that is before its even place (but not before
    /// half of it: the pictures would be too close together). The others fill the time up to there in equal steps. None
    /// until enough bursts were seen.
    fn spread(&mut self, done_ns: i64, ready_ns: i64, held: &Held) -> Option<Spread> {
        let Held { pictures, last_ns, lead_ns, .. } = *held;
        // The card goes on when the picture is presented, not when it is out.
        let let_go_ns = if last_ns > 0 { last_ns - lead_ns } else { 0 };
        let mut stood_ns = 0;
        if (1..=done_ns).contains(&ready_ns) && let_go_ns <= done_ns {
            stood_ns = (let_go_ns - ready_ns).max(0);
            self.making.push(done_ns - ready_ns.max(let_go_ns));
        }
        let between = done_ns - self.done_ns;
        if self.done_ns != 0 && (1..=MAX_PERIOD_NS).contains(&between) {
            self.frame.push((between - stood_ns).max(1));
        }
        self.done_ns = done_ns;
        if self.frame.seen < FEWEST_SAMPLES || pictures < 2 {
            return None;
        }
        let frame = self.frame.median_ns;
        let even_ns = frame / pictures * (pictures - 1);
        let latest_ns = frame - self.making.median_ns + lead_ns;
        let late_ns = self.most_late(pictures).min(latest_ns - even_ns).max(0);
        let (mut start_ns, mut end_ns) = (done_ns, done_ns + latest_ns.clamp(even_ns / 2, even_ns));
        if last_ns > 0 && last_ns < end_ns {
            end_ns = (last_ns + frame - frame / CATCH_UP).clamp(end_ns, end_ns + late_ns);
            start_ns = start_ns.max(last_ns + (end_ns - last_ns) / pictures);
        }
        Some(Spread { done_ns, start_ns, step_ns: (end_ns - start_ns) / (pictures - 1), stood_ns })
    }
}

/// Presents are made by a thread of ours ([`AHEAD_NS`]).
static AHEAD: AtomicBool = AtomicBool::new(false);

/// The title's thread goes on during the present calls from here on (`crate::presentahead`).
pub(crate) fn title_goes_on() {
    AHEAD.store(true, Relaxed);
}

/// Tells when the card is through with each of the title's frames: the title's queue signals a fence behind its work,
/// right before the present call ([`frame_ready`]; what the provider has the queue wait for comes after), and a thread
/// of ours notes the time.
struct Ready {
    fence: ID3D12Fence,
    /// The last value signalled. The title's thread alone counts it on.
    value: AtomicU64,
    /// Values and the times the card reached them, each at its value's place.
    reached: Mutex<[(u64, i64); READY_KEPT]>,
    over: AtomicBool,
}

/// That of the swap chain under way.
static READY: Mutex<Option<Arc<Ready>>> = Mutex::new(None);

fn ready() -> std::sync::MutexGuard<'static, Option<Arc<Ready>>> {
    READY.lock().unwrap_or_else(|e| e.into_inner())
}

impl Ready {
    /// Makes it for the swap chain under way.
    fn begin(device: &ID3D12Device, freq: i64) -> Option<Arc<Ready>> {
        let made = Ready::new(device, freq, "xefg-ready")?;
        *ready() = Some(made.clone());
        Some(made)
    }

    fn new(device: &ID3D12Device, freq: i64, thread_name: &str) -> Option<Arc<Ready>> {
        // SAFETY: a live device.
        let fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
        let made = Arc::new(Ready {
            fence,
            value: AtomicU64::new(0),
            reached: Mutex::new([(0, 0); READY_KEPT]),
            over: AtomicBool::new(false),
        });
        let (event, thread) = (Event::new()?, made.clone());
        std::thread::Builder::new().name(thread_name.into()).spawn(move || thread.run(freq, &event)).ok()?;
        Some(made)
    }

    /// When the card reached `value`, 0 where that is not known.
    fn at(&self, value: u64) -> i64 {
        let reached = self.reached.lock().unwrap_or_else(|e| e.into_inner());
        let (of, at) = reached[value as usize % READY_KEPT];
        if value != 0 && of == value { at } else { 0 }
    }

    /// The thread. It ends within [`LONGEST_MADE_MS`] of the swap chain, and not before the card is through with what
    /// was signalled (or that long went by without it).
    fn run(&self, freq: i64, event: &Event) {
        // SAFETY: this thread's own priority.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
        let mut next = 1;
        loop {
            // SAFETY: our fence and event.
            if unsafe { self.fence.SetEventOnCompletion(next, event.0) }.is_err() {
                return;
            }
            while !event.wait(LONGEST_MADE_MS) {
                if self.over.load(Relaxed) {
                    return;
                }
            }
            let now = ns_from_qpc(freq, now_qpc());
            // SAFETY: our fence.
            let through = unsafe { self.fence.GetCompletedValue() };
            if through == u64::MAX {
                // The device is gone.
                return;
            }
            let through = through.max(next);
            let mut reached = self.reached.lock().unwrap_or_else(|e| e.into_inner());
            for value in next.max(through.saturating_sub(READY_KEPT as u64 - 1))..=through {
                reached[value as usize % READY_KEPT] = (value, now);
            }
            next = through + 1;
        }
    }
}

/// The title's frame is whole on `queue`, its own, and the provider's present call comes next.
pub(crate) fn frame_ready(queue: &ID3D12CommandQueue) {
    let ready = ready();
    let Some(ready) = ready.as_ref() else { return };
    let value = ready.value.load(Relaxed) + 1;
    // SAFETY: a live queue and our fence, which the thread keeps until the card is through with it.
    if unsafe { queue.Signal(&ready.fence, value) }.is_ok() {
        ready.value.store(value, Relaxed);
    }
}

/// Puts `value` in the place of the oldest of the last [`SAMPLE_COUNT`]; their median.
fn push_sample(samples: &mut [i64; SAMPLE_COUNT], seen: &mut i32, at: &mut i32, value: i64) -> i64 {
    samples[*at as usize] = value;
    *at = (*at + 1) % SAMPLE_COUNT as i32;
    *seen = (*seen + 1).min(SAMPLE_COUNT as i32);
    let count = *seen as usize;
    let mut sorted = [0i64; SAMPLE_COUNT];
    sorted[..count].copy_from_slice(&samples[..count]);
    sorted[..count].sort_unstable();
    sorted[count / 2]
}

/// Holds a burst's first picture on the present queue until its time: the queue tells when the pictures are made, then
/// waits for a fence of ours, which a thread of ours signals. That thread waits for nobody but the card, and for that no
/// longer than [`LONGEST_MADE_MS`].
struct Gate {
    shared: Arc<GateShared>,
    /// The value the last held picture waits for.
    value: u64,
    seen: Option<Seen>,
}

struct GateShared {
    /// The queue reached the held picture: its burst is made.
    made: ID3D12Fence,
    /// The held picture may go.
    open: ID3D12Fence,
    freq: i64,
    ready: Option<Arc<Ready>>,
    state: Mutex<GateState>,
    changed: Condvar,
}

#[derive(Default)]
struct GateState {
    held: Held,
    /// The burst spread last, by its value.
    spread: (u64, Option<Spread>),
    /// The gate was dropped.
    over: bool,
}

/// The burst whose first picture is at the gate.
#[derive(Clone, Copy, Default)]
struct Held {
    /// What the gate opens at.
    value: u64,
    pictures: i64,
    /// When the last picture before it was out.
    last_ns: i64,
    /// How long before a picture is out it is presented.
    lead_ns: i64,
    /// What [`Ready`] knows the title's frame by (0: it does not).
    ready: u64,
}

impl GateShared {
    fn state(&self) -> std::sync::MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn open(&self, value: u64) {
        // SAFETY: our fence; the gate's thread alone signals it, with values that only grow.
        if let Err(error) = unsafe { self.open.Signal(value) } {
            tracing::warn!(%error, "XeFG pacing: a held picture could not be let go");
        }
    }

    /// The gate's thread.
    fn run(&self, made: &Event, timer: &Event) {
        // SAFETY: this thread's own priority.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
        let mut even = Even::new();
        let mut last = 0;
        loop {
            let held = {
                let mut state = self.state();
                while state.held.value == last && !state.over {
                    state = self.changed.wait(state).unwrap_or_else(|e| e.into_inner());
                }
                if state.held.value == last {
                    return;
                }
                state.held
            };
            last = held.value;
            let now = || ns_from_qpc(self.freq, now_qpc());
            // SAFETY: our fence and event.
            let told = unsafe { self.made.SetEventOnCompletion(last, made.0) }.is_ok();
            let mut is_made = false;
            let mut opened = false;
            if told && let Some(beat_ns) = even.beat(&held) {
                is_made = made.wait_until_or(timer, beat_ns - held.lead_ns - now());
                if !is_made {
                    // Late: the queue finds the gate open, and the picture is out as soon as it is made.
                    self.open(last);
                    opened = true;
                }
            }
            if told && !is_made {
                is_made = made.wait(LONGEST_MADE_MS);
            }
            if is_made {
                let done_ns = now();
                let ready_ns = self.ready.as_ref().map_or(0, |ready| ready.at(held.ready));
                let spread = even.spread(done_ns, ready_ns, &held);
                self.state().spread = (last, spread);
                if !opened
                    && let Some(spread) = spread
                    && spread.start_ns > spread.done_ns
                {
                    wait_until(self.freq, qpc_from_ns(self.freq, spread.start_ns - held.lead_ns));
                }
            }
            if !opened {
                self.open(last);
            }
        }
    }
}

/// A Win32 event or timer of our own, reset by the wait it ends.
struct Event(HANDLE);

// SAFETY: a kernel object's handle, good on any thread.
unsafe impl Send for Event {}

impl Event {
    fn new() -> Option<Event> {
        // SAFETY: a new event, no name.
        let event = unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) };
        (!event.is_null()).then_some(Event(HANDLE(event)))
    }

    fn timer() -> Option<Event> {
        // SAFETY: a new timer, no name; EVENT_MODIFY_STATE and SYNCHRONIZE are what setting it and waiting for it take.
        let timer = unsafe {
            CreateWaitableTimerExW(
                ptr::null(),
                ptr::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE,
            )
        };
        (!timer.is_null()).then_some(Event(HANDLE(timer)))
    }

    /// Whether it was set within `ms`.
    fn wait(&self, ms: u32) -> bool {
        // SAFETY: our handle.
        unsafe { WaitForSingleObject(self.0.0, ms) == WAIT_OBJECT_0 }
    }

    /// Whether it was set within `ns`, counted on `timer`.
    fn wait_until_or(&self, timer: &Event, ns: i64) -> bool {
        if ns < 100 {
            return self.wait(0);
        }
        let due = -(ns / 100);
        // SAFETY: our two handles; the timer is set for this wait alone. The first of the two is told apart first.
        unsafe {
            if SetWaitableTimer(timer.0.0, &due, 0, None, ptr::null(), 0) == 0 {
                return self.wait(0);
            }
            WaitForMultipleObjects(2, [self.0.0, timer.0.0].as_ptr(), 0, LONGEST_MADE_MS) == WAIT_OBJECT_0
        }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: made by us, closed once.
        unsafe { CloseHandle(self.0.0) };
    }
}

impl Gate {
    fn new(queue: &ID3D12CommandQueue, freq: i64) -> Option<Gate> {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: a live queue and room for its device.
        unsafe { queue.GetDevice(&mut device) }.ok()?;
        let device = device?;
        // SAFETY: that device; the fences are ours.
        let (made, open): (ID3D12Fence, ID3D12Fence) = unsafe {
            (device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?, device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?)
        };
        let (event, timer) = (Event::new()?, Event::timer()?);
        let seen = Seen::new(&device, freq);
        let ready = Ready::begin(&device, freq);
        if ready.is_none() {
            tracing::warn!("XeFG pacing: the card's waits for a burst's end are not seen");
        }
        let shared =
            Arc::new(GateShared { made, open, freq, ready, state: Mutex::default(), changed: Condvar::new() });
        let thread = shared.clone();
        std::thread::Builder::new().name("xefg-gate".into()).spawn(move || thread.run(&event, &timer)).ok()?;
        Some(Gate { shared, value: 0, seen })
    }

    /// The next picture presented on `queue`, the first of the burst `held`, waits there for its time. False where it
    /// does not.
    fn hold(&mut self, queue: &ID3D12CommandQueue, held: Held) -> bool {
        let value = self.value + 1;
        // SAFETY: the provider's live queue and our fence.
        if unsafe { queue.Signal(&self.shared.made, value) }.is_err() {
            return false;
        }
        self.value = value;
        // The thread first: the queue never waits for a value nobody signals.
        self.shared.state().held = Held { value, ..held };
        self.shared.changed.notify_one();
        // SAFETY: as above.
        unsafe { queue.Wait(&self.shared.open, value) }.is_ok()
    }

    /// Where the pictures of the burst held last go.
    fn spread(&self) -> Option<Spread> {
        let state = self.shared.state();
        if state.spread.0 == self.value { state.spread.1 } else { None }
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        if let Some(ended) = ready().take() {
            ended.over.store(true, Relaxed);
        }
        self.shared.state().over = true;
        self.shared.changed.notify_one();
    }
}

/// When the card was through with each picture's way to the screen: the present queue signals a fence behind each
/// present, and a thread of ours notes the time. The present calls tell when pictures were due; other work the card is
/// at then keeps them waiting (`crate::shortsends`).
struct Seen {
    card: Arc<Ready>,
    /// The pictures presented last, each at its value's place: the value, the place in the burst, when it was called for.
    calls: [(u64, usize, i64); SEEN_BEHIND],
    /// In nanoseconds.
    shown: Shown,
    /// Generated pictures, and how long behind their calls the card was with them, in all and at most.
    generated: i32,
    behind_ns: i64,
    longest_ns: i64,
}

impl Seen {
    fn new(device: &ID3D12Device, freq: i64) -> Option<Seen> {
        let card = Ready::new(device, freq, "xefg-seen")?;
        Some(Seen {
            card,
            calls: [(0, 0, 0); SEEN_BEHIND],
            shown: Shown::new(),
            generated: 0,
            behind_ns: 0,
            longest_ns: 0,
        })
    }

    /// The picture at `place` of a burst was presented on `queue`, called for at `at_ns`; bursts are `burst_ns` apart.
    fn presented(&mut self, queue: &ID3D12CommandQueue, place: usize, at_ns: i64, burst_ns: i64) {
        let value = self.card.value.load(Relaxed) + 1;
        // SAFETY: the provider's live queue and our fence, which its thread keeps until the card is through with it.
        if unsafe { queue.Signal(&self.card.fence, value) }.is_err() {
            return;
        }
        self.card.value.store(value, Relaxed);
        let (before, place, at_ns) = std::mem::replace(&mut self.calls[value as usize % SEEN_BEHIND], (value, place, at_ns));
        self.through(place, at_ns, self.card.at(before), burst_ns);
    }

    /// The card was through at `through_ns` (0: not known) with a picture called for at `at_ns`.
    fn through(&mut self, place: usize, at_ns: i64, through_ns: i64, burst_ns: i64) {
        if through_ns == 0 {
            self.shown.last_qpc = 0;
            return;
        }
        self.shown.burst = burst_ns;
        self.shown.picture(place, through_ns, MAX_PERIOD_NS);
        if place > 0 {
            let behind_ns = (through_ns - at_ns).max(0);
            self.generated += 1;
            self.behind_ns += behind_ns;
            self.longest_ns = self.longest_ns.max(behind_ns);
        }
    }

    /// Its part of the window's line; the next window starts.
    fn report(&mut self) -> String {
        let shown = self.shown.restart(self.shown.last_qpc);
        let (generated, behind_ns, longest_ns) =
            (std::mem::take(&mut self.generated), std::mem::take(&mut self.behind_ns), std::mem::take(&mut self.longest_ns));
        if shown.count.iter().sum::<i32>() == 0 {
            return String::new();
        }
        let [even, close, far] = shown.parts();
        format!(
            "; on the card {even:.0}% even, {close:.0}% too close, {far:.0}% too far, generated ones {:.1} ms behind their \
             time, at most {:.1}",
            behind_ns as f64 / 1e6 / f64::from(generated.max(1)),
            longest_ns as f64 / 1e6,
        )
    }
}

impl Drop for Seen {
    fn drop(&mut self) {
        self.card.over.store(true, Relaxed);
    }
}

/// The most pictures a burst has: the title's and five generated ones.
const MOST_PICTURES: usize = 6;

/// When the pictures reach the screen: the time before each one, by its place in the burst. The first is there when
/// the card has made it or its hold ends, the others when they are presented. (The provider's own call for a first
/// picture comes long before that, right behind the burst before it.)
struct Shown {
    last_qpc: i64,
    since_qpc: i64,
    /// The time from one burst to the next, QPC ticks (0: not known yet).
    burst: i64,
    /// Pictures of the burst under way, and of the one before it.
    pictures: i64,
    multiplier: i64,
    /// Per place, QPC ticks: how many, their sum, the shortest and the longest.
    count: [i32; MOST_PICTURES],
    sum: [i64; MOST_PICTURES],
    shortest: i64,
    longest: i64,
    /// Pictures within a quarter of the even step, closer than half of it, and further than one and a half.
    even: i32,
    close: i32,
    far: i32,
    /// The time first pictures were held, and the time the card stood still for last ones.
    held_ns: i64,
    stood_ns: i64,
}

impl Shown {
    const fn new() -> Shown {
        Shown {
            last_qpc: 0,
            since_qpc: 0,
            burst: 0,
            pictures: 0,
            multiplier: 1,
            count: [0; MOST_PICTURES],
            sum: [0; MOST_PICTURES],
            shortest: i64::MAX,
            longest: 0,
            even: 0,
            close: 0,
            far: 0,
            held_ns: 0,
            stood_ns: 0,
        }
    }

    /// The picture at `place` of its burst is on the screen at `at`; `most` is the longest gap that is not a pause.
    fn picture(&mut self, place: usize, at: i64, most: i64) {
        if place == 0 {
            self.multiplier = self.pictures.max(1);
            self.pictures = 0;
        }
        self.pictures += 1;
        let gap = at - self.last_qpc;
        let step = self.burst / self.multiplier;
        if self.last_qpc != 0 && step > 0 && (0..=most).contains(&gap) {
            let place = place.min(MOST_PICTURES - 1);
            self.count[place] += 1;
            self.sum[place] += gap;
            self.shortest = self.shortest.min(gap);
            self.longest = self.longest.max(gap);
            self.even += i32::from((gap - step).abs() * 4 <= step);
            self.close += i32::from(gap * 2 < step);
            self.far += i32::from(gap * 2 > step * 3);
        }
        self.last_qpc = at;
        if self.since_qpc == 0 {
            self.since_qpc = at;
        }
    }

    /// The pictures even, too close and too far, in percent.
    fn parts(&self) -> [f64; 3] {
        let pictures = self.count.iter().sum::<i32>().max(1);
        [self.even, self.close, self.far].map(|n| 100.0 * f64::from(n) / f64::from(pictures))
    }

    /// What the window has seen; the next one starts at `now`.
    fn restart(&mut self, now: i64) -> Shown {
        let next = Shown {
            last_qpc: self.last_qpc,
            since_qpc: now,
            burst: self.burst,
            pictures: self.pictures,
            multiplier: self.multiplier,
            ..Shown::new()
        };
        std::mem::replace(self, next)
    }

    /// The window's line, once it is over; the next one starts.
    fn report(&mut self, now: i64, freq: i64, refused: i64, seen: Option<&mut Seen>) {
        let window = ns_from_qpc(freq, now - self.since_qpc);
        if window < STATS_WINDOW_NS {
            return;
        }
        let seen = seen.map(Seen::report).unwrap_or_default();
        let pictures: i32 = self.count.iter().sum();
        if pictures > 0 {
            let total: i64 = self.sum.iter().sum();
            let places: Vec<String> = (0..MOST_PICTURES)
                .filter(|&i| self.count[i] > 0)
                .map(|i| format!("{:.1}", ms_from_qpc(freq, self.sum[i] / i64::from(self.count[i]))))
                .collect();
            let [even, close, far] = self.parts();
            tracing::info!(
                "XeFG pictures: {}X, {:.1} a second, one every {:.2} ms; before each of a burst {} ms, shortest {:.1}, longest {:.1}; {:.0}% even, {:.0}% too close, {:.0}% too far{}; first pictures held {:.1} ms, the card stood {:.1} ms for last ones; {} refused, fed {:.1} ms",
                self.multiplier,
                f64::from(pictures) * 1e9 / window as f64,
                ms_from_qpc(freq, total / i64::from(pictures)),
                places.join(" / "),
                ms_from_qpc(freq, self.shortest),
                ms_from_qpc(freq, self.longest),
                even,
                close,
                far,
                seen,
                self.held_ns as f64 / 1e6 / f64::from(self.count[0].max(1)),
                self.stood_ns as f64 / 1e6 / f64::from(self.count[0].max(1)),
                refused,
                f64::from_bits(FED_FRAME_TIME_BITS.load(Relaxed)),
            );
        }
        self.restart(now);
    }
}

struct SyncCell(UnsafeCell<State>);

// SAFETY: one thread at a time. The provider's present thread owns the state
// while a burst is under way; the title's thread, or the one of ours that
// presents for it (`crate::presentahead`; one present is made at a time),
// presents the next one's first picture only after that burst's last (it waits
// for the provider's event), and hands the burst over after it.
unsafe impl Sync for SyncCell {}

static STATE: SyncCell = SyncCell(UnsafeCell::new(State::new()));

fn state_ptr() -> *mut State {
    STATE.0.get()
}

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !matches!(
            std::env::var("LARP_XESS_FG_PACING").unwrap_or_default().trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        )
    })
}

fn even_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !matches!(
            std::env::var("LARP_XESS_FG_EVEN").unwrap_or_default().trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        )
    })
}

fn push_period(s: &mut State, ns: i64) {
    if ns <= 0 || ns > MAX_PERIOD_NS {
        return;
    }
    s.period_ns = push_sample(&mut s.samples, &mut s.sample_count, &mut s.sample_pos, ns);
}

/// Burst bookkeeping, shared by both pacing paths: the gap between two burst
/// starts is one real frame, and the median of recent ones divided by the
/// multiplier is the interval they are both aiming at.
unsafe fn note_frame(s: &mut State, index: u64, count: u64, now_qpc: i64) {
    if index > 1 {
        return;
    }
    if s.last_burst_qpc != 0 {
        let period = ns_from_qpc(s.freq, now_qpc - s.last_burst_qpc);
        push_period(s, period);
    }
    s.last_burst_qpc = now_qpc;
    s.paced_bursts += 1;
    if s.period_ns > 0 && s.freq > 0 {
        s.interval_qpc = qpc_from_ns(s.freq, s.period_ns / (count as i64 + 1));
    }
}

/// When generated frame `index` (1..=`count`) of the burst that started at
/// `burst_qpc` should go out. On time it is its own slot, `index` intervals
/// after the burst start. Late (the provider's work ran past the slot), the
/// frames left are spread evenly up to the last frame's slot instead of
/// going out back to back: at 6x the slots are short, and one late frame
/// would otherwise clump the rest of the burst behind it. Past the last slot
/// they go out at once.
fn slot_target(burst_qpc: i64, interval_qpc: i64, index: u64, count: u64, now_qpc: i64) -> i64 {
    let index = index.clamp(1, count.max(1));
    let ideal = burst_qpc + interval_qpc * index as i64;
    if now_qpc <= ideal {
        return ideal;
    }
    let end = burst_qpc + interval_qpc * count as i64;
    if now_qpc >= end {
        return now_qpc;
    }
    let left = (count - index + 1) as i64;
    now_qpc + (end - now_qpc) / left
}

/// Waits for a generated frame's time. At 3x and up the waits of a burst are
/// most of a real frame, and polling the clock through them held a processor
/// busy the whole time: all but the end is slept on a high-resolution timer
/// (`LARP_FRAME_WAITABLE_TIMER=0` polls as before).
fn wait_until(freq: i64, target_qpc: i64) {
    let left = ns_from_qpc(freq, target_qpc.saturating_sub(now_qpc()));
    if let Ok(left @ 1..) = u64::try_from(left) {
        crate::frame::sleep_most_of(std::time::Duration::from_nanos(left));
    }
    let mut now = now_qpc();
    let yield_below = qpc_from_ns(freq, 200_000);
    while now < target_qpc {
        if target_qpc - now > yield_below {
            std::thread::yield_now();
        } else {
            std::hint::spin_loop();
        }
        now = now_qpc();
    }
}

/// Wall-clock pacing fallback, used when the provider's scheduler is dormant.
/// `index` is the frame's position in the burst (0 is the real frame, the loop
/// presents 1..count-1) and `count` is the number of generated frames.
unsafe fn pace_frame(index: u64, count: u64) {
    let multiplier = count as i64 + 1;
    // 2x is what the provider already schedules correctly, and it is the only
    // setting where this block is bypassed anyway.
    if multiplier <= 2 {
        return;
    }

    let now = now_qpc();
    let s = unsafe { &mut *state_ptr() };
    unsafe { note_frame(s, index, count, now) };

    if index <= 1 {
        // Nothing to pace against until a whole real frame has been seen.
        if s.period_ns <= 0 || s.interval_qpc <= 0 {
            return;
        }
        if !s.logged_first_burst {
            s.logged_first_burst = true;
            tracing::info!(
                "XeFG pacing: {}X, real frame {:.3} ms -> {:.3} ms per generated frame",
                multiplier,
                s.period_ns as f64 / 1_000_000.0,
                (s.period_ns / multiplier) as f64 / 1_000_000.0,
            );
        }
    } else if s.interval_qpc <= 0 {
        return;
    }
    s.target_qpc = slot_target(s.last_burst_qpc, s.interval_qpc, index, count, now);

    // If a hitch has already put us a whole frame behind, give up on this
    // burst rather than stalling the present thread trying to catch up.
    let latest = now + qpc_from_ns(s.freq, s.period_ns);
    if s.target_qpc > latest {
        s.target_qpc = latest;
    }

    wait_until(s.freq, s.target_qpc);
    s.paced_frames += 1;
}

/// Hands one generated frame to the provider's own scheduler.
unsafe fn schedule_frame(ctx: *mut c_void, burst: *const u8, index: u64) {
    let (ring, snapshot, sched, freq) = unsafe {
        let s = &mut *state_ptr();
        s.ring = (ctx as *mut u8).add(RING_OFFSET);
        (s.ring, s.ring_snapshot, s.sched_native, s.freq)
    };
    let (Some(snapshot), Some(sched)) = (snapshot, sched) else {
        return;
    };

    let mut timing = [0u8; 0x20];
    unsafe { snapshot(ring.cast(), timing.as_mut_ptr().cast()) };

    let gate = unsafe { *burst.add(BURST_GATE_OFFSET) & 1 };
    let count = unsafe { read_unaligned(burst.add(8).cast::<u64>()) };
    let before = now_qpc();
    {
        let s = unsafe { &mut *state_ptr() };
        unsafe { note_frame(s, index, count, before) };
    }

    let scheduled = unsafe { sched(ctx, burst.cast_mut().cast(), gate, timing.as_mut_ptr().cast(), index as u32) };
    let after = now_qpc();

    let s = unsafe { &mut *state_ptr() };
    s.sched_calls += 1;
    if scheduled == 0 {
        s.sched_refused += 1;
    }

    if s.sched_logged < SCHED_LOG_LIMIT && index != s.sched_last_index {
        s.sched_last_index = index;
        s.sched_logged += 1;
        let ctx_bytes = ctx as *const u8;
        let limiter = unsafe { *ctx_bytes.add(SCHED_LIMITER_OFFSET) };
        let enable = unsafe { *ctx_bytes.add(SCHED_ENABLE_OFFSET) };
        let samples = unsafe { read_unaligned(timing.as_ptr().cast::<u64>()) };
        let median = unsafe { read_unaligned(timing.as_ptr().add(8).cast::<i64>()) };
        tracing::info!(
            "XeFG pacing: frame {}/{} -> {} in {:.3} ms (ctx+0x340 {} ctx+0x341 {}, ring {} samples, median {})",
            index,
            count + 1,
            if scheduled != 0 { "scheduled" } else { "REFUSED" },
            ms_from_qpc(freq, after - before),
            limiter,
            enable,
            samples,
            median,
        );
    }
}

/// The provider's limiter already holds the burst's last frame back under
/// these conditions, so we must not hold it back a second time.
fn provider_paces_last_frame(ctx: *mut c_void, burst: *const u8, count: u64) -> bool {
    if count <= 2 {
        return false;
    }
    let ctx_bytes = ctx as *const u8;
    // SAFETY: both pointers are inside the provider's live context/burst.
    unsafe {
        *ctx_bytes.add(LIMITER_ENABLED_OFFSET) != 0
            && read_unaligned(burst.add(BURST_LIMITER_FIELD).cast::<u32>()) == 0
    }
}

fn scheduler_usable(ctx: *mut c_void) -> bool {
    let ctx_bytes = ctx as *const u8;
    // SAFETY: the provider's context is alive during its own present.
    unsafe {
        *ctx_bytes.add(SCHED_LIMITER_OFFSET) == 0 && *ctx_bytes.add(SCHED_ENABLE_OFFSET) != 0
    }
}

/// Called from the present thunk: paces the burst loop's generated frames and
/// the post-loop last frame, leaving every other caller untouched. The
/// picture's place in its burst (0 where it is not known).
unsafe fn try_pace(ctx: *mut c_void, arg5: *mut c_void, arg6: *mut c_void, arg7: u64, is_last: bool) -> usize {
    if arg5.is_null() {
        return 0;
    }

    // arg7 is 1 for the loop's presents and 0 for the last one; anything else
    // is not a call this hook should be touching. Only the low byte is written.
    let flag = arg7 as u8;
    if (flag == 1) == is_last {
        return 0;
    }

    let burst = unsafe { (arg5 as *const u8).offset(-0x38) };
    let count = unsafe { read_unaligned(burst.add(8).cast::<u64>()) };
    if !(1..=5).contains(&count) {
        return 0;
    }

    let mut index = count;
    if !is_last {
        let frames = unsafe { read_unaligned(burst.cast::<*const u8>()) };
        if frames.is_null() || (arg6 as usize) < (frames as usize) {
            return 0;
        }
        let offset = arg6 as usize - frames as usize;
        if offset % 8 != 0 {
            return 0;
        }
        index = (offset / 8) as u64;
        // The loop presents frames 1..count-1.
        if index < 1 || index >= count {
            return 0;
        }
    }

    let scheduler_live = unsafe { (*state_ptr()).sched_native.is_some() } && scheduler_usable(ctx);
    if scheduler_live {
        // The provider's own call keeps the last frame; only the loop's
        // frames need the missing schedule call.
        if !is_last {
            unsafe { schedule_frame(ctx, burst, index) };
        }
        return index as usize;
    }

    if is_last && provider_paces_last_frame(ctx, burst, count) {
        return index as usize;
    }
    unsafe { pace_frame(index, count) };
    index as usize
}

/// Provider's deadline arithmetic (`0x3430 -> 0x224B30`). The provider only
/// anchors `index == 1` and clamps the step; this rewrites the out pointer so
/// every frame of a burst steps by an even part of its time, from when its
/// first picture is on the screen ([`Even::spread`]).
unsafe extern "system" fn ts_detour(
    a1: *mut c_void,
    out: *mut i64,
    lookup: *mut c_void,
    timing: *mut c_void,
    index: u32,
    count_plus1: u32,
) -> *mut c_void {
    let native = unsafe { (*state_ptr()).ts_native };
    let result = match native {
        Some(f) => unsafe { f(a1, out, lookup, timing, index, count_plus1) },
        None => return out.cast(),
    };

    if out.is_null() || timing.is_null() || index == 0 || index > 5 || count_plus1 < 2 {
        return result;
    }

    let median = unsafe { read_unaligned((timing as *const u8).add(8).cast::<i64>()) };
    let pictures = i64::from(count_plus1);
    let s = unsafe { &mut *state_ptr() };
    let fresh = index == 1 || index <= s.last_ts_index || count_plus1 != s.last_ts_count_plus1;
    let mut later_ns = 0;
    let mut made_ns = 0;
    let mut spread = None;
    if fresh && !lookup.is_null() {
        let done_ns = unsafe { read_unaligned((lookup as *const u8).add(RECORD_DONE_OFFSET).cast::<i64>()) };
        if done_ns > 0 {
            spread = s.gate.as_ref().and_then(Gate::spread);
            // The provider's time is taken behind the gate.
            let start_ns = spread.map_or(done_ns, |spread| spread.start_ns);
            later_ns = start_ns - done_ns;
            made_ns = done_ns;
            s.shown.held_ns += spread.map_or(0, |spread| spread.start_ns - spread.done_ns);
            s.shown.stood_ns += spread.map_or(0, |spread| spread.stood_ns);
            s.shown.burst = qpc_from_ns(s.freq, median);
            s.shown.picture(0, qpc_from_ns(s.freq, start_ns), qpc_from_ns(s.freq, MAX_PERIOD_NS));
        }
    }
    let native_step = median / pictures;
    if native_step <= 0 {
        return result;
    }
    if fresh {
        // What the provider's own deadline steps by: at most the frame time it was fed.
        let mut native_unit = native_step;
        if !s.ring.is_null() {
            let mut f = unsafe { read_unaligned(s.ring.add(RING_MEASURED_OFFSET).cast::<f32>()) };
            if !(f >= 0.125f32) || f > 500.0f32 {
                f = 500.0f32;
            }
            native_unit = native_unit.min((f * 1_000_000.0f32) as i64 / pictures);
        }
        let unit = spread.map_or(native_step, |spread| spread.step_ns);
        let native_out = unsafe { *out };
        if made_ns > 0 {
            s.lead_ns = (made_ns + i64::from(index) * native_unit - native_out).clamp(0, LONGEST_LEAD_NS);
        }
        s.next_deadline_ns = native_out + later_ns + i64::from(index) * (unit - native_unit);
        s.burst_step_ns = unit;
    } else {
        s.next_deadline_ns += s.burst_step_ns;
    }

    s.last_ts_index = index;
    s.last_ts_count_plus1 = count_plus1;
    unsafe { *out = s.next_deadline_ns };
    result
}

/// The present queue of the provider's live context, whose layout was checked
/// when the hooks were made.
unsafe fn present_queue(ctx: *mut c_void) -> *mut c_void {
    // SAFETY: the caller's.
    unsafe { read_unaligned((ctx as *const u8).add(PRESENT_QUEUE_OFFSET).cast::<*mut c_void>()) }
}

/// A burst's first picture is about to be presented, on the title's thread: the
/// present queue holds it for its time.
unsafe fn hold_first(s: &mut State, ctx: *mut c_void) -> bool {
    if !s.even_on || ctx.is_null() || s.last_ts_count_plus1 < 2 {
        return false;
    }
    let raw = unsafe { present_queue(ctx) };
    // SAFETY: the present queue, live as long as the context.
    let Some(queue) = (unsafe { ID3D12CommandQueue::from_raw_borrowed(&raw) }) else { return false };
    if s.gate.is_none() {
        s.gate = Gate::new(queue, s.freq);
        if s.gate.is_none() {
            tracing::warn!("XeFG pacing: no fence to hold the first pictures with; shown as they are made");
            s.even_on = false;
        }
    }
    let held = Held {
        value: 0,
        pictures: i64::from(s.last_ts_count_plus1),
        last_ns: s.last_out_ns,
        lead_ns: s.lead_ns,
        ready: ready().as_ref().map_or(0, |ready| ready.value.load(Relaxed)),
    };
    s.gate.as_mut().is_some_and(|gate| gate.hold(queue, held))
}

type AfterFirstFn = unsafe extern "system" fn(*mut c_void) -> i64;

/// The first picture is presented, on the title's thread. Behind the gate, the
/// title's queue does not wait for it: it would stand still, and the card with
/// it, for as long as the picture is held. Nothing it does next touches that
/// picture: the pictures of a burst are textures of their own, copied to the
/// back buffer on the present queue, and before the title's queue uses this
/// burst's textures again it waits for the end of the burst.
unsafe extern "system" fn after_first_detour(ctx: *mut c_void) -> i64 {
    // SAFETY: the title's thread has the state until it hands the burst over
    // ([`SyncCell`]).
    let s = unsafe { &mut *state_ptr() };
    if std::mem::take(&mut s.first_held) {
        // SAFETY: the provider's live context; its layout was checked when the
        // hooks were made.
        unsafe {
            let at = |offset: usize| read_unaligned(ctx.cast::<u8>().add(offset).cast::<*mut c_void>());
            let (queue, fence) = (at(PRESENT_QUEUE_OFFSET), at(PRESENTED_FENCE_OFFSET));
            if let (Some(queue), Some(fence)) =
                (ID3D12CommandQueue::from_raw_borrowed(&queue), ID3D12Fence::from_raw_borrowed(&fence))
            {
                let last = ctx.cast::<u8>().add(PRESENTED_VALUE_OFFSET).cast::<u64>();
                let value = ptr::read_unaligned(last) + 1;
                ptr::write_unaligned(last, value);
                return match queue.Signal(fence, value) {
                    Ok(()) => 0,
                    Err(error) => i64::from(error.code().0),
                };
            }
        }
    }
    match s.after_first_native {
        Some(f) => unsafe { f(ctx) },
        None => 0,
    }
}

/// Naked wrapper: capture the return address before the compiler's prologue
/// changes `[rsp]`, then forward all present arguments plus that caller to
/// `present_detour_impl`. The thunk is a plain `call`, so `[rsp]` at entry is
/// the call site (`0x2202ED`, `0x220467`, or one of the two other callers).
#[unsafe(naked)]
unsafe extern "system" fn present_detour(
    _ctx: *mut c_void,
    _a2: u32,
    _a3: u32,
    _a4: u64,
    _arg5: *mut c_void,
    _arg6: *mut c_void,
    _arg7: u64,
) -> i64 {
    core::arch::naked_asm!(
        "sub rsp, 0x48",
        "mov r10, r9",
        "mov r11, r8",
        "mov rax, rdx",
        "mov rdx, rcx",
        "mov rcx, [rsp+0x48]",
        "mov r8, rax",
        "mov r9, r11",
        "mov [rsp+0x20], r10",
        "mov rax, [rsp+0x70]",
        "mov [rsp+0x28], rax",
        "mov rax, [rsp+0x78]",
        "mov [rsp+0x30], rax",
        "mov rax, [rsp+0x80]",
        "mov [rsp+0x38], rax",
        "call {helper}",
        "add rsp, 0x48",
        "ret",
        helper = sym present_detour_impl,
    );
}

unsafe extern "system" fn present_detour_impl(
    caller: usize,
    ctx: *mut c_void,
    a2: u32,
    a3: u32,
    a4: u64,
    arg5: *mut c_void,
    arg6: *mut c_void,
    arg7: u64,
) -> i64 {
    let (enabled, base, native) = unsafe {
        let s = &mut *state_ptr();
        (s.enabled, s.base, s.native_present)
    };
    // The picture's place in its burst and the time of its call.
    let mut presented = None;
    if enabled {
        let place = if caller == base.wrapping_add(PACED_CALLER_RVA as usize) {
            unsafe { try_pace(ctx, arg5, arg6, arg7, false) }
        } else if caller == base.wrapping_add(LAST_FRAME_CALLER_RVA as usize) {
            unsafe { try_pace(ctx, arg5, arg6, arg7, true) }
        } else {
            if caller == base.wrapping_add(FIRST_FRAME_CALLER_RVA as usize) {
                // SAFETY: the title's thread has the state until it hands the
                // burst over ([`SyncCell`]).
                unsafe {
                    let s = &mut *state_ptr();
                    s.first_held = hold_first(s, ctx);
                }
                presented = Some((0, now_qpc()));
            }
            0
        };
        if place > 0 {
            let now = now_qpc();
            presented = Some((place, now));
            // SAFETY: this thread's burst is under way ([`SyncCell`]).
            let s = unsafe { &mut *state_ptr() };
            if caller == base.wrapping_add(LAST_FRAME_CALLER_RVA as usize) {
                s.last_out_ns = ns_from_qpc(s.freq, now) + s.lead_ns;
            }
            if s.ts_native.is_none() {
                s.shown.burst = qpc_from_ns(s.freq, s.period_ns);
            }
            s.shown.picture(place, now, qpc_from_ns(s.freq, MAX_PERIOD_NS));
            s.shown.report(now, s.freq, s.sched_refused, s.gate.as_mut().and_then(|gate| gate.seen.as_mut()));
        }
    }
    let result = match native {
        Some(f) => unsafe { f(ctx, a2, a3, a4, arg5, arg6, arg7) },
        None => 0,
    };
    if let Some((place, at)) = presented {
        // SAFETY: the state is this thread's until this call returns
        // ([`SyncCell`]); the context is the provider's live one, and its
        // present queue as long as it.
        unsafe {
            let s = &mut *state_ptr();
            let raw = present_queue(ctx);
            if let Some(seen) = s.gate.as_mut().and_then(|gate| gate.seen.as_mut())
                && let Some(queue) = ID3D12CommandQueue::from_raw_borrowed(&raw)
            {
                seen.presented(queue, place, ns_from_qpc(s.freq, at), ns_from_qpc(s.freq, s.shown.burst));
            }
        }
    }
    result
}

fn write_verified(dst: *mut u8, bytes: &[u8]) -> bool {
    let mut old = 0u32;
    // SAFETY: the caller verified `dst..dst+len` is inside the loaded module.
    unsafe {
        if VirtualProtect(dst.cast(), bytes.len(), PAGE_EXECUTE_READWRITE, &mut old) == 0 {
            return false;
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
        FlushInstructionCache(GetCurrentProcess(), dst.cast(), bytes.len());
        let mut ignored = 0u32;
        VirtualProtect(dst.cast(), bytes.len(), old, &mut ignored);
        std::slice::from_raw_parts(dst, bytes.len()) == bytes
    }
}

/// Redirects one 16 byte thunk slot to `detour`. Every entry of the table has
/// the same shape (a 5 byte E9 rel32 and 11 bytes of int3), so a 14 byte
/// `jmp qword ptr [rip+0]` fits exactly. The slot is checked before writing.
unsafe fn hook_thunk(
    base: *mut u8,
    rva: u32,
    target_rva: u32,
    expected: &[u8; THUNK_SIZE],
    detour: *const c_void,
) -> bool {
    let thunk = unsafe { base.add(rva as usize) };
    let got = unsafe { std::slice::from_raw_parts(thunk, THUNK_SIZE) };
    if got != expected {
        tracing::warn!("XeFG pacing: thunk at {:#x} has unexpected bytes, not hooking", rva);
        return false;
    }
    let mut replacement = [0xCCu8; THUNK_SIZE];
    replacement[0] = 0xFF;
    replacement[1] = 0x25;
    replacement[2..6].fill(0);
    let target = detour as usize as u64;
    replacement[6..14].copy_from_slice(&target.to_le_bytes());
    if !write_verified(thunk, &replacement) {
        tracing::warn!("XeFG pacing: failed to write the thunk at {:#x}", rva);
        return false;
    }
    let _ = target_rva;
    true
}

fn now_qpc() -> i64 {
    let mut v = 0i64;
    // SAFETY: a valid out pointer; KUSER_SHARED_DATA read on Windows.
    unsafe { QueryPerformanceCounter(&mut v) };
    v
}

// In i128: a gap of a few hours (a paused or minimised game) times 1e9
// overflows i64 and would wrap into a bogus period.
fn ns_from_qpc(freq: i64, delta: i64) -> i64 {
    if freq > 0 { saturate(i128::from(delta) * 1_000_000_000 / i128::from(freq)) } else { 0 }
}

fn qpc_from_ns(freq: i64, ns: i64) -> i64 {
    if freq > 0 { saturate(i128::from(ns) * i128::from(freq) / 1_000_000_000) } else { 0 }
}

fn saturate(v: i128) -> i64 {
    v.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

fn ms_from_qpc(freq: i64, qpc: i64) -> f64 {
    if freq > 0 { (qpc as f64 * 1000.0) / freq as f64 } else { 0.0 }
}

unsafe fn read_unaligned<T: Copy>(p: *const T) -> T {
    unsafe { ptr::read_unaligned(p) }
}

/// Redirects the provider's present, scheduler and deadline thunks. Safe to
/// call more than once; a mismatch leaves the provider presenting as it did.
pub(crate) fn install(module: *mut c_void) -> bool {
    if !enabled() {
        tracing::info!("XeFG pacing: disabled by LARP_XESS_FG_PACING");
        return false;
    }
    if module.is_null() {
        return false;
    }
    let base = module.cast::<u8>();
    // SAFETY: called once on the startup thread before the provider's context
    // is made or any present runs.
    unsafe {
        let s = &mut *state_ptr();
        if s.enabled {
            return true;
        }
        *s = State::new();
        let mut freq = 0i64;
        if QueryPerformanceFrequency(&mut freq) == 0 || freq <= 0 {
            tracing::warn!("XeFG pacing: no performance counter, not hooking");
            return false;
        }
        s.freq = freq;
        s.base = base as usize;

        s.native_present = Some(std::mem::transmute::<*const c_void, PresentFn>(
            base.add(NATIVE_PRESENT_RVA as usize).cast(),
        ));
        if !hook_thunk(
            base,
            PRESENT_THUNK_RVA,
            NATIVE_PRESENT_RVA,
            &PRESENT_THUNK_EXPECTED,
            present_detour as *const () as *const c_void,
        ) {
            s.native_present = None;
            return false;
        }
        tracing::info!(
            "XeFG pacing: generated frames are paced above 2X (thunk {:#x} -> {:#x})",
            PRESENT_THUNK_RVA,
            present_detour as *const () as usize,
        );

        // The scheduler is reached directly at 0x21EE30; verify its thunk is
        // the build we expect before trusting the burst layout, otherwise the
        // wall clock fallback paces the frames instead.
        let sched_ok = std::slice::from_raw_parts(base.add(SCHED_THUNK_RVA as usize), THUNK_SIZE)
            == SCHED_THUNK_EXPECTED.as_slice();
        if sched_ok {
            s.sched_native = Some(std::mem::transmute::<*const c_void, SchedFn>(
                base.add(SCHED_FN_RVA as usize).cast(),
            ));
            s.ring_snapshot = Some(std::mem::transmute::<*const c_void, RingSnapshotFn>(
                base.add(RING_SNAPSHOT_FN_RVA as usize).cast(),
            ));
            tracing::info!(
                "XeFG pacing: scheduling every generated frame through the provider's own scheduler (thunk {:#x})",
                SCHED_THUNK_RVA,
            );

            s.ts_native = Some(std::mem::transmute::<*const c_void, TimestampFn>(
                base.add(TIMESTAMP_FN_RVA as usize).cast(),
            ));
            if hook_thunk(
                base,
                TIMESTAMP_THUNK_RVA,
                TIMESTAMP_FN_RVA,
                &TIMESTAMP_THUNK_EXPECTED,
                ts_detour as *const () as *const c_void,
            ) {
                tracing::info!(
                    "XeFG pacing: deadlines come from the burst's own frame interval (thunk {:#x})",
                    TIMESTAMP_THUNK_RVA,
                );
            } else {
                s.ts_native = None;
            }
            s.even_on = even_enabled() && s.ts_native.is_some() && hook_after_first(base, s);
            tracing::info!(
                on = s.even_on,
                "XeFG pacing: each burst is spread from the end of the last one (LARP_XESS_FG_EVEN=0: from when it is made)"
            );
        } else {
            tracing::warn!(
                "XeFG pacing: scheduler thunk at {:#x} has unexpected bytes; falling back to the wall clock",
                SCHED_THUNK_RVA,
            );
        }

        s.enabled = true;
        true
    }
}

/// Hooks what the provider does right after a burst's first picture. False, and
/// nothing changed, where this is not the build whose layout is known: then no
/// picture is held, since the title's queue would stand at the gate too.
unsafe fn hook_after_first(base: *mut u8, s: &mut State) -> bool {
    // SAFETY: inside the provider's module: its other thunks, checked before
    // this, are those of the build this address is from.
    let after_first = unsafe {
        std::slice::from_raw_parts(base.add(AFTER_FIRST_FN_RVA as usize), AFTER_FIRST_FN_EXPECTED.len())
    };
    if after_first != AFTER_FIRST_FN_EXPECTED {
        tracing::warn!("XeFG pacing: unexpected bytes at {AFTER_FIRST_FN_RVA:#x}, first pictures are not held");
        return false;
    }
    // SAFETY: as above; the original the hook calls is a function of the
    // provider's with this signature.
    unsafe {
        s.after_first_native =
            Some(std::mem::transmute::<*const u8, AfterFirstFn>(base.add(AFTER_FIRST_FN_RVA as usize)));
        hook_thunk(
            base,
            AFTER_FIRST_THUNK_RVA,
            AFTER_FIRST_FN_RVA,
            &AFTER_FIRST_THUNK_EXPECTED,
            after_first_detour as *const () as *const c_void,
        )
    }
}

/// Forgets the frames and the provider's context seen so far; the hooks stay. For a swap chain that was just
/// destroyed, its present thread with it: the next one's bursts are measured anew, and [`State::ring`] pointed into the
/// context that went.
pub(crate) fn forget() {
    // SAFETY: the present thread that owns the state ended with its swap chain, and the next one is not made yet.
    unsafe {
        let s = &mut *state_ptr();
        let kept = State {
            base: s.base,
            native_present: s.native_present,
            enabled: s.enabled,
            freq: s.freq,
            sched_native: s.sched_native,
            ring_snapshot: s.ring_snapshot,
            ts_native: s.ts_native,
            even_on: s.even_on,
            after_first_native: s.after_first_native,
            ..State::new()
        };
        *s = kept;
    }
}

/// Records the `frameRenderTime` handed to the provider, for the pacing report.
pub(crate) fn note_fed_frame_time(ms: f64) {
    FED_FRAME_TIME_BITS.store(ms.to_bits(), Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, AtomicUsize};

    #[test]
    fn a_generated_frame_never_leaves_before_its_time_and_a_past_one_does_not_wait() {
        let mut freq = 0i64;
        // SAFETY: a valid out pointer.
        unsafe { QueryPerformanceFrequency(&mut freq) };
        let start = now_qpc();
        wait_until(freq, start - freq);
        wait_until(freq, i64::MIN);
        assert!(ms_from_qpc(freq, now_qpc() - start) < 50.0);
        for ns in [100_000, 700_000, 11_000_000] {
            let target = now_qpc() + qpc_from_ns(freq, ns);
            wait_until(freq, target);
            assert!(now_qpc() >= target, "{ns}");
        }
    }

    static SAW_A2: AtomicU64 = AtomicU64::new(0);
    static SAW_A3: AtomicU64 = AtomicU64::new(0);
    static SAW_A4: AtomicU64 = AtomicU64::new(0);
    static SAW_ARG5: AtomicUsize = AtomicUsize::new(0);
    static SAW_ARG6: AtomicUsize = AtomicUsize::new(0);
    static SAW_ARG7: AtomicU64 = AtomicU64::new(0);

    unsafe extern "system" fn mock_present(
        _ctx: *mut c_void,
        a2: u32,
        a3: u32,
        a4: u64,
        arg5: *mut c_void,
        arg6: *mut c_void,
        arg7: u64,
    ) -> i64 {
        SAW_A2.store(a2 as u64, Relaxed);
        SAW_A3.store(a3 as u64, Relaxed);
        SAW_A4.store(a4, Relaxed);
        SAW_ARG5.store(arg5 as usize, Relaxed);
        SAW_ARG6.store(arg6 as usize, Relaxed);
        SAW_ARG7.store(arg7, Relaxed);
        0x1234
    }

    #[test]
    fn naked_present_detour_forwards_every_argument() {
        // SAFETY: the test drives the global state alone and restores it.
        unsafe {
            *state_ptr() = State::new();
            (*state_ptr()).native_present = Some(mock_present);
            let ret = present_detour(
                0x10 as *mut c_void,
                0x1111,
                0x2222,
                0x3333_4444_5555_6666,
                0x20 as *mut c_void,
                0x30 as *mut c_void,
                0x7777_8888_9999_aaaa,
            );
            *state_ptr() = State::new();
            assert_eq!(ret, 0x1234);
            assert_eq!(SAW_A2.load(Relaxed), 0x1111);
            assert_eq!(SAW_A3.load(Relaxed), 0x2222);
            assert_eq!(SAW_A4.load(Relaxed), 0x3333_4444_5555_6666);
            assert_eq!(SAW_ARG5.load(Relaxed), 0x20);
            assert_eq!(SAW_ARG6.load(Relaxed), 0x30);
            assert_eq!(SAW_ARG7.load(Relaxed), 0x7777_8888_9999_aaaa);
        }
    }

    #[test]
    fn thunk_replacements_are_expected_shape() {
        // The 14 byte absolute jmp fits the 16 byte thunk slots used above 2X.
        let mut replacement = [0xCCu8; THUNK_SIZE];
        replacement[0] = 0xFF;
        replacement[1] = 0x25;
        replacement[2..6].fill(0);
        replacement[6..14].copy_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
        assert_eq!(&replacement[..6], &[0xFF, 0x25, 0, 0, 0, 0]);
        assert_eq!(replacement[14], 0xCC);
    }

    #[test]
    fn qpc_conversions_round_trip() {
        let freq = 10_000_000i64;
        assert_eq!(ns_from_qpc(freq, 100), 10_000);
        assert_eq!(qpc_from_ns(freq, 10_000), 100);
    }

    #[test]
    fn qpc_conversions_do_not_overflow_long_gaps() {
        let freq = 10_000_000i64;
        // Ten hours of counter ticks.
        let ten_hours = 36_000 * freq;
        assert_eq!(ns_from_qpc(freq, ten_hours), 36_000_000_000_000);
        assert_eq!(qpc_from_ns(freq, 36_000_000_000_000), ten_hours);
    }

    #[test]
    fn stall_periods_are_not_samples() {
        let mut s = State::new();
        push_period(&mut s, 16_000_000);
        push_period(&mut s, MAX_PERIOD_NS + 1);
        assert_eq!(s.sample_count, 1);
        assert_eq!(s.period_ns, 16_000_000);
    }

    /// A burst at the gate.
    fn held(pictures: i64, last_ns: i64) -> Held {
        Held { pictures, last_ns, ..Held::default() }
    }

    /// Bursts of four done every 40 ms, the last picture of each 30 ms after its first.
    fn steady() -> Even {
        let mut even = Even::new();
        for k in 1..=10 {
            let spread = even.spread(k * 40_000_000, 0, &held(4, (k - 1) * 40_000_000 + 30_000_000));
            assert_eq!(spread.is_some(), k > i64::from(FEWEST_SAMPLES), "{k}");
            if let Some(spread) = spread {
                let even =
                    Spread { done_ns: k * 40_000_000, start_ns: k * 40_000_000, step_ns: 10_000_000, stood_ns: 0 };
                assert_eq!(spread, even);
            }
        }
        even
    }

    #[test]
    fn a_burst_done_early_is_spread_from_the_end_of_the_last_one() {
        let mut even = steady();
        // Done at 432 instead of 440, the last picture before it at 430: on their own 432, 442, 452, 462. The last one goes
        // 1 ms later, a 40th of a frame, and the four 8.25 ms apart.
        let spread = even.spread(432_000_000, 0, &held(4, 430_000_000)).unwrap();
        let wanted = Spread { done_ns: 432_000_000, start_ns: 438_250_000, step_ns: 8_250_000, stood_ns: 0 };
        assert_eq!(spread, wanted);
    }

    #[test]
    fn a_burst_of_two_may_end_later_since_the_title_has_the_time() {
        let mut even = Even::new();
        for k in 1..=10 {
            even.spread(k * 40_000_000, 0, &held(2, (k - 1) * 40_000_000 + 20_000_000));
        }
        assert_eq!((even.most_late(2), even.most_late(3), even.most_late(6)), (10_000_000, 4_333_333, 1_000_000));
        // Done at 432, the last picture before it at 420: on their own 432 and 452, the first 12 ms after it, the second 20.
        let spread = even.spread(432_000_000, 0, &held(2, 420_000_000)).unwrap();
        let wanted = Spread { done_ns: 432_000_000, start_ns: 439_600_000, step_ns: 19_600_000, stood_ns: 0 };
        assert_eq!(spread, wanted);
    }

    #[test]
    fn a_burst_done_late_starts_when_it_is_made() {
        let mut even = steady();
        let spread = even.spread(449_000_000, 0, &held(4, 430_000_000)).unwrap();
        let wanted = Spread { done_ns: 449_000_000, start_ns: 449_000_000, step_ns: 10_000_000, stood_ns: 0 };
        assert_eq!(spread, wanted);
    }

    #[test]
    fn an_unknown_or_impossible_last_picture_holds_nothing() {
        for last_ns in [0, 600_000_000] {
            let spread = steady().spread(440_000_000, 0, &held(4, last_ns)).unwrap();
            assert_eq!((spread.start_ns, spread.step_ns), (440_000_000, 10_000_000), "{last_ns}");
        }
        // After a pause: at once.
        let spread = steady().spread(9_000_000_000, 0, &held(4, 430_000_000)).unwrap();
        assert_eq!((spread.start_ns, spread.step_ns), (9_000_000_000, 10_000_000));
        assert_eq!(steady().spread(440_000_000, 0, &held(1, 430_000_000)), None);
    }

    /// The loop a title and the pacing make: `bursts` of `pictures`, the first `first_ns` after the one before. The
    /// title's frame is there `frame_ns - making_ns` after the last burst was made, and a burst is made `making_ns` after
    /// both that and the last picture of the one before. The time from burst to burst and the steps of the last one.
    fn looped(pictures: i64, frame_ns: i64, making_ns: i64, first_ns: i64, bursts: i64) -> (i64, i64) {
        const LEAD: i64 = 1_600_000;
        let mut even = Even::new();
        let mut done_ns = 1_000_000_000;
        // Before anything is known the provider spreads a burst over the time it took itself.
        let (mut between, mut step_ns) = (first_ns, first_ns / pictures);
        let mut last_ns = done_ns + step_ns * (pictures - 1);
        even.spread(done_ns, 0, &Held { pictures, lead_ns: LEAD, ..Held::default() });
        for _ in 0..bursts {
            let ready_ns = done_ns + frame_ns - making_ns;
            let now = ready_ns.max(last_ns - LEAD) + making_ns;
            let spread = even.spread(now, ready_ns, &Held { pictures, last_ns, lead_ns: LEAD, ..Held::default() });
            (between, done_ns) = (now - done_ns, now);
            step_ns = spread.map_or(between / pictures, |spread| spread.step_ns);
            last_ns = spread.map_or(done_ns, |spread| spread.start_ns) + step_ns * (pictures - 1);
        }
        (between, step_ns)
    }

    #[test]
    fn the_card_is_never_kept_from_its_next_frame_for_long() {
        // A burst is made in more than a step's time at 6x (7.5 ms): spread over the time between bursts as it is
        // measured, each frame took as long as the one before it, here 120 ms, or longer.
        for pictures in [2, 3, 4, 6] {
            for making_ns in [500_000, 2_200_000, 8_700_000, 11_800_000, 16_000_000] {
                for first_ns in [46_000_000, 120_000_000, 240_000_000] {
                    let (between, step) = looped(pictures, 45_000_000, making_ns, first_ns, 60);
                    let case = format!("{pictures}x, made in {making_ns}, first {first_ns}: {between} by {step}");
                    assert!((45_000_000..=45_100_000).contains(&between), "{case}");
                    // Even steps, or all the time there is before the card needs the last picture gone.
                    let even = 45_000_000 / pictures;
                    let room = (45_000_000 + 1_600_000 - making_ns) / (pictures - 1);
                    assert!((step - even.min(room)).abs() <= 1_200_000, "{case}");
                }
            }
        }
    }

    #[test]
    fn a_burst_that_takes_most_of_a_frame_to_make_keeps_its_pictures_apart() {
        // Made in 40 of 45 ms: the pictures keep half of their even distance, and the card stands for the rest of it.
        let (between, step) = looped(6, 45_000_000, 40_000_000, 46_000_000, 60);
        assert_eq!(step, 45_000_000 / 6 / 2);
        assert!(between < 45_000_000 * 5 / 4 + 1_000_000, "{between}");
    }

    #[test]
    fn a_cards_wait_for_the_last_picture_is_not_part_of_the_frame() {
        let mut even = Even::new();
        for k in 1..=10 {
            let done_ns = k * 100_000_000;
            // The frame was there 60 ms before its burst, which was made 10 ms after the last picture before it.
            let held = Held { pictures: 6, last_ns: done_ns - 9_000_000, lead_ns: 1_000_000, ..Held::default() };
            let spread = even.spread(done_ns, done_ns - 60_000_000, &held);
            assert_eq!(spread.map(|s| s.stood_ns), (k > i64::from(FEWEST_SAMPLES)).then_some(50_000_000), "{k}");
        }
        assert_eq!((even.frame.median_ns, even.making.median_ns), (50_000_000, 10_000_000));
        // A time that cannot be: as if it were not known.
        let spread = even.spread(1_100_000_000, 1_200_000_000, &held(6, 1_000_000_000)).unwrap();
        assert_eq!(spread.stood_ns, 0);
    }

    #[test]
    fn the_report_counts_what_the_screen_saw() {
        let mut shown = Shown { burst: 20, ..Shown::new() };
        // Two pictures a burst of 20: one burst even, one with a picture 2 after the last and the next one 18 later.
        for (place, at) in [(0, 100), (1, 110), (0, 120), (1, 130), (0, 140), (1, 142), (0, 160)] {
            shown.picture(place, at, 1_000);
        }
        assert_eq!(shown.multiplier, 2);
        assert_eq!((shown.shortest, shown.longest), (2, 18));
        assert_eq!((shown.close, shown.far), (1, 1));
        // A pause is not a gap between pictures.
        let before: i32 = shown.count.iter().sum();
        shown.picture(1, 90_000, 1_000);
        assert_eq!(shown.count.iter().sum::<i32>(), before);
    }

    #[test]
    fn a_window_ends_with_what_it_saw_and_the_next_goes_on_from_there() {
        let mut shown = Shown { burst: 20, ..Shown::new() };
        for (place, at) in [(0, 100), (1, 110), (0, 120), (1, 122), (0, 140)] {
            shown.picture(place, at, 1_000);
        }
        let seen = shown.restart(140);
        assert_eq!((seen.count[0], seen.count[1]), (2, 2));
        assert_eq!(seen.parts(), [25.0; 3]);
        assert_eq!((shown.since_qpc, shown.last_qpc, shown.count[0], shown.parts()), (140, 140, 0, [0.0; 3]));
        shown.picture(1, 150, 1_000);
        assert_eq!((shown.count[1], shown.even), (1, 1));
    }

    #[test]
    fn on_time_frames_take_their_slots() {
        // 6x: 5 generated frames, 1000-tick interval.
        for index in 1..=5 {
            assert_eq!(slot_target(0, 1000, index, 5, 0), 1000 * index as i64);
        }
    }

    #[test]
    fn late_frames_spread_up_to_the_last_slot() {
        // Frame 2 is due at 2000 but it is 3000: frames 2..=5 share 3000..5000.
        assert_eq!(slot_target(0, 1000, 2, 5, 3000), 3500);
        // Then frame 3, due at 3000, comes at 3500: 3..=5 share 3500..5000.
        assert_eq!(slot_target(0, 1000, 3, 5, 3500), 4000);
        // The last frame keeps its own slot.
        assert_eq!(slot_target(0, 1000, 5, 5, 4500), 5000);
    }

    #[test]
    fn frames_past_the_last_slot_go_out_at_once() {
        assert_eq!(slot_target(0, 1000, 3, 5, 6000), 6000);
    }
}

