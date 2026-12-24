//! Presents of generated frames made by a thread of ours (`LARP_XESS_FG_AHEAD`; 0: on the title's, as before).
//!
//! `Present` of Intel's swap chain comes back only once the last picture of the burst before is out. At 4x that is three
//! quarters of a real frame after the card finished the frame before, and the title's thread, which hands the card its
//! next frame, stood in it all that time. What was left to prepare the next one before the card ran dry was a quarter of
//! a frame less the generating: 5 to 9 ms at 26 real frames a second. Whatever took longer there (textures made, a
//! landing waited for, a long scene) left the card standing, and the frame came late. In a session of 37 minutes the
//! card stood still for 0 ms in the median second without a hitch, and for 20 to 111 ms (the medians of three kinds of
//! hitches) in the seconds with one.
//!
//! So `Present` is made here, and the title's thread goes on preparing. The next frame's work may not pass what
//! `Present` puts on the graphics queue itself (the generated pictures are made there from this frame's), so the queue
//! keeps it ([`HostQueue::hold`]) and it is handed over, in its order, the moment `Present` is back: the card's work is the
//! same and in the same order as before, only prepared earlier. The title is not let run further ahead by it: its render
//! thread still waits for the card to finish the frame before the last.
//!
//! One present at a time: the next one, and anything else that touches the swap chain, first waits for it ([`finish`]).
//!
//! What `Present` waits for is the burst of the frame before. Where that frame had none (a camera cut, the first frame of
//! the world after the pause menu or the map) it is back at once, and the next one, which has its burst to wait for,
//! takes twice as long: the title counted a frame of 2 ms and one of 82, and as it moves its world by the time the frame
//! before took, the world all but stood still and then jumped. The title is told of such a present when it would have
//! been back with a burst to wait for ([`Even`]; `LARP_FRAME_EVEN=0`: at once), which makes two frames as long as each
//! other of the two. The card gets its work at once all the same.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Dxgi::{DXGI_PRESENT, IDXGISwapChain3};

use crate::hostqueue::HostQueue;

/// The present to make.
struct Job {
    chain: IDXGISwapChain3,
    interval: u32,
    flags: DXGI_PRESENT,
    /// Kept while the present is under way.
    queue: &'static HostQueue,
    flown: u64,
    air: u64,
}

// SAFETY: a swap chain is free-threaded; one thread at a time uses this one, the title's only after [`finish`].
unsafe impl Send for Job {}

/// A present that was made.
#[derive(Clone, Copy)]
pub(crate) struct Done {
    /// The submission its frame flew as, and how many presents before it the card had not finished then.
    pub(crate) flown: u64,
    pub(crate) air: u64,
    /// When `Present` was called and when it was back.
    pub(crate) called: Instant,
    pub(crate) returned: Instant,
    /// When the title is told that it is back: then, or later by what evens its frames out ([`Even`]).
    pub(crate) told: Instant,
}

/// A present that took less to come back did not wait for a burst.
const WAITED_US: u32 = 3_000;
/// Frames whose median is taken for the usual one, and the fewest of them.
const USUAL_OF: usize = 9;
const FEWEST: usize = 5;
/// A longer frame says nothing of the usual one: a loading screen, a hitch.
const LONGEST_USUAL_US: u32 = 120_000;
/// Presents told later one after the other at most.
const IN_A_ROW: u32 = 3;

/// Finds the presents that were back at once for want of a burst, and how much later the title is told of them.
struct Even {
    /// The last frames whose present waited for a burst.
    usual: [u32; USUAL_OF],
    at: usize,
    seen: usize,
    /// When the title was told of the last present, and how long after the one before.
    last: Option<Instant>,
    before_us: u32,
    /// How many more may be told later before a present waits for its burst again: cuts one after the other, but a
    /// title that goes on without generated frames is not held to the pace of one that has them.
    left: u32,
}

impl Even {
    const fn new() -> Even {
        Even { usual: [0; USUAL_OF], at: 0, seen: 0, last: None, before_us: 0, left: 0 }
    }

    fn usual_us(&self) -> Option<u32> {
        if self.seen < FEWEST {
            return None;
        }
        let mut sorted = self.usual;
        let sorted = &mut sorted[..self.seen];
        sorted.sort_unstable();
        Some(sorted[self.seen / 2])
    }

    /// A present that took `call_us` was back at `returned`; `alone`: the one before showed no generated pictures. How
    /// much later the title is told: a usual frame after it was told of that one, which is when the burst it did not
    /// have would have been out.
    fn told_later(&mut self, call_us: u32, returned: Instant, alone: bool) -> Duration {
        let since = self.last.map(|last| us_between(last, returned));
        let mut later_us = 0;
        if call_us >= WAITED_US {
            self.left = IN_A_ROW;
            if let Some(since) = since.filter(|since| *since <= LONGEST_USUAL_US) {
                self.usual[self.at] = since;
                self.at = (self.at + 1) % USUAL_OF;
                self.seen = (self.seen + 1).min(USUAL_OF);
            }
        } else if let (true, 1.., Some(since), Some(usual)) = (alone, self.left, since, self.usual_us())
            // Not one that makes up for a late one.
            && self.before_us <= usual + usual / 2
        {
            later_us = usual.saturating_sub(since);
            self.left -= u32::from(later_us > 0);
        }
        self.before_us = since.unwrap_or(0).saturating_add(later_us);
        let later = Duration::from_micros(u64::from(later_us));
        self.last = Some(returned + later);
        later
    }

    /// A present the title's thread made itself was back at `returned`.
    fn direct(&mut self, returned: Instant) {
        self.before_us = self.last.map_or(0, |last| us_between(last, returned));
        self.last = Some(returned);
    }
}

fn us_between(from: Instant, to: Instant) -> u32 {
    to.saturating_duration_since(from).as_micros().min(u128::from(u32::MAX)) as u32
}

struct State {
    job: Option<Job>,
    /// From [`start`] until the present was made and the swap chain is not touched any more.
    under_way: bool,
    done: Option<Done>,
    /// What the last [`finish`] took, in microseconds.
    waited_us: u64,
    even: Even,
    seen: Seen,
}

/// For the log's line.
#[derive(Clone, Copy, Default)]
struct Seen {
    presents: u32,
    /// Microseconds, in all and at most: in `Present`; handing over what was kept; the title's thread waiting for a
    /// present under way.
    call: (u64, u64),
    hand: (u64, u64),
    wait: (u64, u64),
    /// Calls kept, in all and at most, and the presents behind which there were none.
    kept: (u64, u64),
    empty: u32,
    /// Presents the title was told of later, and by how much.
    evened: u32,
    later: (u64, u64),
}

fn add(to: &mut (u64, u64), n: u64) {
    *to = (to.0 + n, to.1.max(n));
}

static STATE: Mutex<State> = Mutex::new(State {
    job: None,
    under_way: false,
    done: None,
    waited_us: 0,
    even: Even::new(),
    seen: Seen {
        presents: 0,
        call: (0, 0),
        hand: (0, 0),
        wait: (0, 0),
        kept: (0, 0),
        empty: 0,
        evened: 0,
        later: (0, 0),
    },
});
/// A present was given.
static GIVEN: Condvar = Condvar::new();
/// It was made.
static MADE: Condvar = Condvar::new();

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !matches!(
            std::env::var("LARP_XESS_FG_AHEAD").unwrap_or_default().trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        )
    })
}

/// Whether the title's frames are evened out ([`Even`]).
fn evens() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !matches!(
            std::env::var("LARP_FRAME_EVEN").unwrap_or_default().trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        )
    })
}

/// Whether presents can be made here; the thread is started the first time.
fn ready() -> bool {
    static STARTED: OnceLock<bool> = OnceLock::new();
    on() && *STARTED.get_or_init(|| match std::thread::Builder::new().name("larp-present-ahead".into()).spawn(worker) {
        Ok(_) => {
            tracing::info!(
                "present ahead: frames with generated ones are presented by a thread of ours while the title's prepares the \
                 next (LARP_XESS_FG_AHEAD=0: on the title's)"
            );
            true
        }
        Err(e) => {
            tracing::warn!(error = %e, "present ahead: no thread for it; presents stay on the title's");
            false
        }
    })
}

/// The last [`start`] gave a present away, and nobody asked yet ([`given_away`]).
static GAVE: AtomicBool = AtomicBool::new(false);

/// Has `chain` presented by our thread and `queue` keep what it is given until then. The frame is on the queue already.
/// False where that is not to be: the caller presents it. Only after [`finish`].
pub(crate) fn start(
    queue: &'static HostQueue,
    chain: &IDXGISwapChain3,
    interval: u32,
    flags: DXGI_PRESENT,
    flown: u64,
    air: u64,
) -> bool {
    if !ready() {
        return false;
    }
    queue.hold();
    let mut state = state();
    state.job = Some(Job { chain: chain.clone(), interval, flags, queue, flown, air });
    state.under_way = true;
    let waited_us = state.waited_us;
    drop(state);
    GIVEN.notify_one();
    crate::ticklate::waited(Some(waited_us));
    GAVE.store(true, Relaxed);
    true
}

/// Whether the present just made by the title was given to our thread, which then does what follows a present.
pub(crate) fn given_away() -> bool {
    GAVE.swap(false, Relaxed)
}

/// The title's thread made a present itself, which was back at `returned`: the frame after it is as long as from there.
pub(crate) fn direct(returned: Instant) {
    if on() {
        state().even.direct(returned);
    }
}

/// Waits for the present under way, if there is one, and until the title is to be told of it; the last one that was made
/// and not told yet.
pub(crate) fn finish() -> Option<Done> {
    let mut state = state();
    state.waited_us = 0;
    let began = Instant::now();
    if state.under_way || state.done.is_some_and(|done| done.told > began) {
        let _noted = crate::stall::doing(crate::stall::Doing::PresentWait, 0);
        while state.under_way {
            state = MADE.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        // Nobody gives another present meanwhile: that is after this, on this thread.
        if let Some(left) = state.done.map(|done| done.told.saturating_duration_since(Instant::now()))
            && !left.is_zero()
        {
            drop(state);
            std::thread::sleep(left);
            state = self::state();
        }
        let us = began.elapsed().as_micros() as u64;
        state.waited_us = us;
        add(&mut state.seen.wait, us);
        crate::host::note_hitch_us(crate::host::HITCH_PRESENT, us);
    }
    state.done.take()
}

fn worker() {
    crate::host::frame_thread();
    crate::xepacing::title_goes_on();
    // SAFETY: this thread's own priority. The card's next work waits for this thread to hand it over.
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
    }
    loop {
        let job = {
            let mut state = state();
            loop {
                if let Some(job) = state.job.take() {
                    break job;
                }
                let _noted = crate::stall::doing(crate::stall::Doing::Idle, 0);
                state = GIVEN.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };
        // As on the title's thread, where nothing could unwind past the call either.
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| present(job))).is_err() {
            tracing::error!("present ahead: a present panicked; aborting");
            std::process::abort();
        }
        MADE.notify_all();
    }
}

fn present(job: Job) {
    let _zone = larp_tracy::zone!("swap chain Present (ahead)");
    let Job { chain, interval, flags, queue, flown, air } = job;
    let alone = crate::xefg::last_was_alone();
    let called = Instant::now();
    // SAFETY: a live swap chain, which nobody else touches until this is done.
    let result = unsafe { chain.Present(interval, flags) };
    let returned = Instant::now();
    // First of all: the card may be running dry.
    let kept = queue.let_go() as u64;
    let handed = returned.elapsed().as_micros() as u64;
    crate::host::note_hitch_us(crate::host::HITCH_CALL, (returned - called).as_micros() as u64);
    crate::host::presented(result);
    crate::xefg::after_present();
    crate::queue::shown();
    // The swap chain may go once the present is said to be over.
    drop(chain);
    let mut state = state();
    let later = if evens() { state.even.told_later(us_between(called, returned), returned, alone) } else { Duration::ZERO };
    let seen = &mut state.seen;
    seen.presents += 1;
    if !later.is_zero() {
        seen.evened += 1;
        add(&mut seen.later, later.as_micros() as u64);
    }
    add(&mut seen.call, (returned - called).as_micros() as u64);
    add(&mut seen.hand, handed);
    add(&mut seen.kept, kept);
    seen.empty += u32::from(kept == 0);
    state.done = Some(Done { flown, air, called, returned, told: returned + later });
    state.under_way = false;
}

/// The log's line, with the frame line's: what was seen since the last.
pub(crate) fn line() {
    let Seen { presents, call, hand, wait, kept, empty, evened, later } = std::mem::take(&mut state().seen);
    if presents == 0 {
        return;
    }
    let n = f64::from(presents);
    let ms = |us: u64| us as f64 / 1e3;
    tracing::info!(
        "present ahead: {presents} presents, {:.1} ms in the call on average, {:.1} at most; the title's thread gave the \
         queue {:.1} calls meanwhile, {} at most ({empty} times none), handed over in {:.2} ms, {:.1} at most; it waited \
         {:.1} ms for the present before, {:.1} at most; {evened} had no pictures before them to wait for and were told \
         {:.1} ms later on average, {:.1} at most (LARP_FRAME_EVEN)",
        ms(call.0) / n,
        ms(call.1),
        kept.0 as f64 / n,
        kept.1,
        ms(hand.0) / n,
        ms(hand.1),
        ms(wait.0) / n,
        ms(wait.1),
        ms(later.0) / f64::from(evened.max(1)),
        ms(later.1),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Presents one after the other: when each was back, and what the title saw.
    struct Run {
        even: Even,
        /// When the last present was really back.
        back: Instant,
        told: Instant,
    }

    impl Run {
        fn new() -> Run {
            let now = Instant::now();
            Run { even: Even::new(), back: now, told: now }
        }

        /// The next one is back `ms` after the last one really was, `call` of it in the call, but not before the title
        /// was told of that one; the frame the title sees.
        fn ahead(&mut self, ms: u64, call: u32, alone: bool) -> u64 {
            self.back = (self.back + Duration::from_millis(ms)).max(self.told);
            let later = self.even.told_later(call * 1000, self.back, alone);
            self.tell(self.back + later)
        }

        fn direct(&mut self, ms: u64) -> u64 {
            self.back += Duration::from_millis(ms);
            self.even.direct(self.back);
            self.tell(self.back)
        }

        fn tell(&mut self, at: Instant) -> u64 {
            let seen = at.saturating_duration_since(self.told).as_millis() as u64;
            self.told = at;
            seen
        }

        fn world(&mut self, frames: usize) {
            for _ in 0..frames {
                assert_eq!(self.ahead(40, 15, false), 40);
            }
        }
    }

    #[test]
    fn a_camera_cut_is_two_even_frames() {
        let mut run = Run::new();
        run.world(12);
        for _ in 0..2 {
            // The frame after the cut finds no burst to wait for; the next one has its own.
            assert_eq!(run.ahead(2, 0, true), 40);
            assert_eq!(run.ahead(81, 60, false), 43);
            run.world(4);
        }
    }

    #[test]
    fn two_cuts_one_after_the_other_are_three_even_frames() {
        let mut run = Run::new();
        run.world(12);
        assert_eq!(run.ahead(2, 0, true), 40);
        assert_eq!(run.ahead(2, 0, true), 40);
        assert_eq!(run.ahead(80, 60, false), 40);
    }

    /// Leaving the menu as the log of 24/12 has it: 23.5, 23.4 and 81.4 ms.
    #[test]
    fn the_first_frames_after_a_menu_are_as_long_as_the_worlds() {
        let mut run = Run::new();
        run.world(12);
        for _ in 0..200 {
            assert_eq!(run.direct(8), 8);
        }
        assert_eq!(run.ahead(23, 1, true), 40);
        assert_eq!(run.ahead(23, 1, true), 40);
        // The three together are as long as they were.
        assert_eq!(run.ahead(81, 50, false), 47);
        run.world(1);
    }

    #[test]
    fn a_late_frame_is_told_as_it_was() {
        let mut run = Run::new();
        run.world(12);
        // Late of the title: the burst before is long out. Then one that makes up for it, and one after a late cut.
        assert_eq!(run.ahead(90, 0, false), 90);
        assert_eq!(run.ahead(15, 0, false), 15);
        run.world(1);
        assert_eq!(run.ahead(90, 0, true), 90);
        assert_eq!(run.ahead(15, 0, true), 15);
        run.world(1);
    }

    #[test]
    fn frames_without_bursts_go_at_their_own_pace() {
        let mut run = Run::new();
        run.world(12);
        for _ in 0..IN_A_ROW {
            assert_eq!(run.ahead(10, 0, true), 40);
        }
        assert_eq!(run.ahead(10, 0, true), 0);
        for _ in 0..50 {
            assert_eq!(run.ahead(10, 0, true), 10);
        }
    }

    #[test]
    fn nothing_is_told_later_before_the_usual_is_known() {
        let mut run = Run::new();
        run.world(4);
        assert_eq!(run.ahead(2, 0, true), 2);
        let mut run = Run::new();
        // Loading screens are not the usual.
        for _ in 0..12 {
            run.ahead(400, 300, false);
        }
        assert_eq!(run.ahead(2, 0, true), 2);
    }
}
