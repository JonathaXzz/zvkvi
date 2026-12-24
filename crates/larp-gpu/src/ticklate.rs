//! A game tick begun as late as its frame allows, while frames are presented ahead (`LARP_TICK_LATE`; 0: when the title
//! begins it).
//!
//! The title's update thread reads the pads as a tick begins, moves its world, and then sleeps until the render thread
//! is through with the frame before; only then is what it made taken over. Where the card sets the pace that sleep is a
//! good part of every frame, spent on input that is already read: it reaches the screen older by it. With frame
//! generation neither AMD's Anti-Lag 2 nor NVIDIA's Reflex holds the tick back (`crate::antilag`, `crate::reflex`).
//!
//! So the tick begins later, by the least any of the last ticks had to spare less a margin ([`MARGIN_US`]): the
//! render thread finds each frame ready when it found it before, the card's work does not move, and the pads are read
//! that much closer to their picture. A tick that takes longer than all of the last ones by more than the margin comes
//! late by the rest. That is why it is done only while the submitting thread has time to spare as well ([`waited`],
//! `crate::presentahead`), which takes that up before the card sees any of it.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use crate::host::{HITCH_TICK, HITCH_TICK_LATE, HITCH_TICK_SPARE, note_hitch_us};

/// Ticks looked back at.
const LOOKED_AT: usize = 32;
/// What is left of the least time to spare, in microseconds: the title sleeps a millisecond or two at a time, and a
/// tick may take a little longer than any of the last ones.
const MARGIN_US: u32 = 5_000;
/// A tick that slept less did not wait for the render thread.
const AWAKE_US: u32 = 300;
/// How much later than the one before a tick begins at most.
const STEP_US: u32 = 500;
/// A tick that begins this long after the last one begins anew: a loading screen, a pause.
const GAP: Duration = Duration::from_millis(250);
/// The submitting thread has time to spare where each of its last waits for a present took this long.
const SUBMIT_SPARE_US: u32 = 4_000;
/// Presents looked back at for that.
const PRESENTS: usize = 16;

/// The least of the last `N` numbers.
struct Least<const N: usize> {
    last: [u32; N],
    at: usize,
    seen: usize,
}

impl<const N: usize> Least<N> {
    const fn new() -> Self {
        Least { last: [0; N], at: 0, seen: 0 }
    }

    fn push(&mut self, n: u32) {
        self.last[self.at] = n;
        self.at = (self.at + 1) % N;
        self.seen = (self.seen + 1).min(N);
    }

    /// `None` until there were `N`.
    fn least(&self) -> Option<u32> {
        (self.seen == N).then(|| self.last.iter().copied().min().unwrap_or(0))
    }
}

/// How late ticks begin.
struct Late {
    /// Per tick: what it had to spare, its own delay with it.
    spare: Least<LOOKED_AT>,
    delay_us: u32,
}

impl Late {
    const fn new() -> Self {
        Late { spare: Least::new(), delay_us: 0 }
    }

    /// A tick that began `delay_us` late slept `asleep_us` in the end, in a frame of `frame_us`; `allowed`: the
    /// submitting thread has time to spare. The next one's delay.
    fn next(&mut self, asleep_us: u32, frame_us: u32, allowed: bool) -> u32 {
        // One that did not sleep was late: how much of its delay it had is not known.
        self.spare.push(if asleep_us < AWAKE_US { 0 } else { self.delay_us.saturating_add(asleep_us) });
        let wanted = match self.spare.least() {
            Some(least) if allowed => least.saturating_sub(MARGIN_US).min(frame_us / 2),
            _ => 0,
        };
        // Back at once, forth by and by.
        self.delay_us = wanted.min(self.delay_us + STEP_US);
        self.delay_us
    }
}

/// A tick under way.
struct Tick {
    began: Instant,
    /// Since the tick before began.
    frame_us: u32,
}

#[derive(Default)]
struct Seen {
    ticks: u32,
    late_us: u64,
    asleep_us: u64,
    least_asleep_us: u32,
    simulated_us: u64,
    longest_us: u32,
}

struct State {
    late: Late,
    under_way: Option<Tick>,
    last: Option<Instant>,
    /// The submitting thread's last waits for a present.
    submit: Least<PRESENTS>,
    seen: Seen,
}

static STATE: Mutex<State> = Mutex::new(State {
    late: Late::new(),
    under_way: None,
    last: None,
    submit: Least::new(),
    seen: Seen { ticks: 0, late_us: 0, asleep_us: 0, least_asleep_us: u32::MAX, simulated_us: 0, longest_us: 0 },
});
/// The next tick's delay, in microseconds.
static DELAY_US: AtomicU32 = AtomicU32::new(0);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

thread_local! {
    /// On the thread of a tick under way, up to the takeover: how long it has slept.
    static ASLEEP: Cell<Option<Duration>> = const { Cell::new(None) };
}

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !matches!(
            std::env::var("LARP_TICK_LATE").unwrap_or_default().trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        );
        tracing::info!(on, "game ticks begun as late as the frame allows, while presents are made ahead (LARP_TICK_LATE)");
        on
    })
}

/// The title's update thread is about to run a tick: its delay.
pub(crate) fn begin() {
    let delay = Duration::from_micros(u64::from(DELAY_US.load(Relaxed)));
    if !delay.is_zero() {
        let _zone = larp_tracy::zone!("the tick begins late");
        crate::frame::sleep_then_spin(delay);
    }
    let began = Instant::now();
    let mut state = state();
    let since = state.last.replace(began).map(|last| began - last);
    if since.is_none_or(|since| since > GAP) {
        state.late = Late::new();
        DELAY_US.store(0, Relaxed);
    }
    let frame_us = since.map_or(0, |since| since.as_micros().min(u128::from(u32::MAX)) as u32);
    state.under_way = Some(Tick { began, frame_us });
    drop(state);
    ASLEEP.set(Some(Duration::ZERO));
}

/// The title's `Sleep`, by `sleep`: counted where it is a tick's.
pub(crate) fn sleeping(sleep: impl FnOnce()) {
    let Some(before) = ASLEEP.get() else {
        return sleep();
    };
    let began = Instant::now();
    sleep();
    ASLEEP.set(Some(before + began.elapsed()));
}

/// The render thread is through, and the title takes over what the tick made.
pub(crate) fn taken_over() {
    let Some(asleep) = ASLEEP.take() else { return };
    let mut state = state();
    let Some(Tick { began, frame_us }) = state.under_way.take() else { return };
    let us = |time: Duration| time.as_micros().min(u128::from(u32::MAX)) as u32;
    let (asleep_us, all_us) = (us(asleep), us(began.elapsed()));
    let late_us = state.late.delay_us;
    let allowed = on() && state.submit.least().is_some_and(|least| least >= SUBMIT_SPARE_US);
    DELAY_US.store(state.late.next(asleep_us, frame_us, allowed), Relaxed);
    let simulated_us = all_us.saturating_sub(asleep_us);
    let seen = &mut state.seen;
    seen.ticks += 1;
    seen.late_us += u64::from(late_us);
    seen.asleep_us += u64::from(asleep_us);
    seen.least_asleep_us = seen.least_asleep_us.min(asleep_us);
    seen.simulated_us += u64::from(simulated_us);
    seen.longest_us = seen.longest_us.max(simulated_us);
    drop(state);
    note_hitch_us(HITCH_TICK, u64::from(simulated_us));
    note_hitch_us(HITCH_TICK_SPARE, u64::from(asleep_us));
    note_hitch_us(HITCH_TICK_LATE, u64::from(late_us));
}

/// The tick is over.
pub(crate) fn end() {
    ASLEEP.set(None);
}

/// The submitting thread waited `us` for the present before it could go on with the next (`crate::presentahead`);
/// `None`: this present is not made ahead.
pub(crate) fn waited(us: Option<u64>) {
    let mut state = state();
    match us {
        Some(us) => state.submit.push(us.min(u64::from(u32::MAX)) as u32),
        None => state.submit = Least::new(),
    }
}

/// The log's line, with the frame line's: what was seen since the last.
pub(crate) fn line() {
    let seen = std::mem::replace(&mut state().seen, Seen { least_asleep_us: u32::MAX, ..Seen::default() });
    if seen.ticks == 0 {
        return;
    }
    let ms = |us: u64| us as f64 / 1e3 / f64::from(seen.ticks);
    tracing::info!(
        "game ticks: {}, {:.1} ms each on average, {:.1} at most; then {:.1} ms asleep until the render thread was \
         through, {:.1} at least; begun {:.1} ms late",
        seen.ticks,
        ms(seen.simulated_us),
        f64::from(seen.longest_us) / 1e3,
        ms(seen.asleep_us),
        f64::from(seen.least_asleep_us) / 1e3,
        ms(seen.late_us),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME_US: u32 = 38_000;

    /// Ticks that take `simulated` of a frame: what is slept, and the delays that come of it.
    fn run(late: &mut Late, ticks: usize, spare_us: u32, allowed: bool) -> u32 {
        for _ in 0..ticks {
            let asleep = spare_us.saturating_sub(late.delay_us);
            late.next(asleep, FRAME_US, allowed);
        }
        late.delay_us
    }

    #[test]
    fn a_tick_takes_all_there_is_to_spare_but_the_margin() {
        let mut late = Late::new();
        // Nothing before enough ticks were seen.
        assert_eq!(run(&mut late, LOOKED_AT - 1, 18_000, true), 0);
        assert_eq!(run(&mut late, 1, 18_000, true), STEP_US);
        assert_eq!(run(&mut late, 200, 18_000, true), 13_000);
        // Never more than half a frame.
        assert_eq!(run(&mut late, 200, 36_000, true), FRAME_US / 2);
    }

    #[test]
    fn a_long_tick_takes_it_back_at_once_and_for_a_while() {
        let mut late = Late::new();
        run(&mut late, 200, 18_000, true);
        // A little longer: the next begins earlier by as much.
        assert_eq!(run(&mut late, 1, 15_000, true), 10_000);
        assert_eq!(run(&mut late, 200, 18_000, true), 13_000);
        // Longer than all it had: from the title's own time again, until none of the last ones was.
        assert_eq!(run(&mut late, 1, 9_000, true), 0);
        assert_eq!(run(&mut late, LOOKED_AT - 1, 18_000, true), 0);
        assert_eq!(run(&mut late, 200, 18_000, true), 13_000);
    }

    #[test]
    fn nothing_without_time_to_spare_on_the_submitting_thread() {
        let mut late = Late::new();
        run(&mut late, 200, 18_000, true);
        assert_eq!(run(&mut late, 1, 18_000, false), 0);
    }

    #[test]
    fn the_least_is_of_the_last_ones() {
        let mut least = Least::<3>::new();
        least.push(1);
        least.push(5);
        assert_eq!(least.least(), None);
        least.push(4);
        assert_eq!(least.least(), Some(1));
        least.push(6);
        assert_eq!(least.least(), Some(4));
    }
}
