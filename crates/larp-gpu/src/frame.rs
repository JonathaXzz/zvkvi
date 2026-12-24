//! Frame pacing: the title sets a frame interval and waits for each frame
//! to begin. Ours is a clock started by the first interval set, ticking
//! once per interval; the token is the frame number. Each event kind
//! (origin, vblank, flip) happens once per tick, so two waits for the same
//! kind never end on the same tick: the title polls the origin
//! with "token on time-out" (starting its next frame at once) and is paced
//! by a blocking wait for the flip before each present.
//!
//! shortcut: event offsets are ignored (every event is at the tick); tie
//! the clock to presentation if a title paces by them.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::object::{HRESULT, S_FALSE, S_OK, This};

/// What a wait returns when its time is up first.
const TIMEOUT: HRESULT = S_FALSE;
/// The frame-origin event: the one that starts frames and makes tokens.
const ORIGIN: u32 = 0;
/// Make the frame's token even if the wait times out (the title starts the
/// frame early).
const TOKEN_ON_TIMEOUT: u32 = 2;
const SIXTIETH_US: u64 = 16_667;
const SIXTIETH: Duration = Duration::from_micros(SIXTIETH_US);
/// Final spin-wait margin before a frame-wait deadline (`1.5 ms`), absorbing
/// Windows `sleep()` timer overshoot (~0.5–1.5 ms) for smooth 30/40/60/120 FPS
/// cap frame pacing.
const SPIN_MARGIN: Duration = Duration::from_micros(1500);

/// Splits a wait duration into `(coarse_sleep, spin_tail)`: sleeps up to
/// [`SPIN_MARGIN`] before the deadline and spins the remaining tail.
fn sleep_spin_split(wait: Duration) -> (Duration, Duration) {
    if wait.is_zero() {
        return (Duration::ZERO, Duration::ZERO);
    }
    if wait > SPIN_MARGIN {
        (wait - SPIN_MARGIN, SPIN_MARGIN)
    } else {
        (Duration::ZERO, wait)
    }
}

/// Final spin after this thread's own high-resolution timer, which wakes far
/// closer to its time than a plain `sleep()` ([`timer`]).
const TIMER_MARGIN: Duration = Duration::from_micros(600);

/// Relative due time in negative 100 ns units and a finite guard in ms;
/// `None` for a wait the timer must not be armed with (zero would be an
/// absolute time, and the guard must never be `INFINITE`).
fn timer_request(coarse: Duration) -> Option<(i64, u32)> {
    let ticks = i64::try_from(coarse.as_nanos().div_ceil(100)).ok()?;
    let guard = u32::try_from(coarse.as_millis()).ok()?.checked_add(50)?;
    (ticks != 0 && guard != u32::MAX).then_some((-ticks, guard))
}

/// One reused high-resolution timer per waiting thread, from VODKA 0.9.0-rc.4
/// (GPL-3.0-or-later): the spin that ends a frame wait drops from 1.5 to
/// 0.6 ms, which is a core's time given back to the title's own threads on
/// every frame under the cap. `LARP_FRAME_WAITABLE_TIMER=0` returns to the
/// plain sleep.
mod timer {
    use super::{Instant, timer_request};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SYNCHRONIZATION_SYNCHRONIZE,
        SetWaitableTimer, TIMER_MODIFY_STATE, WaitForSingleObject,
    };

    // Per thread: a shared timer could be set again under another waiter.
    thread_local! {
        static TIMER: Option<OwnedHandle> = open();
    }

    pub(super) fn enabled() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| {
            !matches!(
                std::env::var("LARP_FRAME_WAITABLE_TIMER").unwrap_or_default().trim().to_ascii_lowercase().as_str(),
                "0" | "off" | "false" | "no"
            )
        })
    }

    fn open() -> Option<OwnedHandle> {
        // SAFETY: an unnamed auto-reset timer with default security.
        let raw = unsafe {
            CreateWaitableTimerExW(
                std::ptr::null(),
                std::ptr::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_MODIFY_STATE | SYNCHRONIZATION_SYNCHRONIZE,
            )
        };
        // SAFETY: a fresh handle with this one owner, closed with the thread.
        (!raw.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(raw) })
    }

    /// Blocks until about `wake`; false when the timer could not be used, so
    /// the caller sleeps the usual way.
    pub(super) fn sleep_until(wake: Instant) -> bool {
        TIMER
            .try_with(|timer| {
                let Some(timer) = timer else { return false };
                let coarse = wake.saturating_duration_since(Instant::now());
                if coarse.is_zero() {
                    return true;
                }
                let Some((due, guard)) = timer_request(coarse) else { return false };
                let handle = timer.as_raw_handle();
                // SAFETY: the timer is this thread's own and lives past the
                // wait; `due` is copied by the call and there is no callback.
                unsafe {
                    SetWaitableTimer(handle, &due, 0, None, std::ptr::null(), 0) != 0
                        && WaitForSingleObject(handle, guard) == WAIT_OBJECT_0
                }
            })
            .unwrap_or(false)
    }
}

/// Sleeps through all but the end of `wait` on this thread's own timer and
/// leaves the last [`TIMER_MARGIN`] to the caller, who counts it on a clock of
/// its own; nothing when the timer is off or the wait is that short.
pub(crate) fn sleep_most_of(wait: Duration) {
    let Some(coarse) = wait.checked_sub(TIMER_MARGIN) else { return };
    if !coarse.is_zero() && timer::enabled() {
        timer::sleep_until(Instant::now() + coarse);
    }
}

/// Hybrid sleep + spin tail wait; returns immediately when `wait` is zero.
pub(crate) fn sleep_then_spin(wait: Duration) {
    if wait.is_zero() {
        return;
    }
    let Some(deadline) = Instant::now().checked_add(wait) else {
        return;
    };
    let timed = timer::enabled() && (wait <= TIMER_MARGIN || timer::sleep_until(deadline - TIMER_MARGIN));
    let left = if timed { Duration::ZERO } else { deadline.saturating_duration_since(Instant::now()) };
    let (coarse, _) = sleep_spin_split(left);
    if !coarse.is_zero() {
        std::thread::sleep(coarse);
    }
    while Instant::now() < deadline {
        std::hint::spin_loop();
    }
}

struct Clock {
    start: Instant,
    interval: Duration,
    /// The tick number at `start` (ticks go on across interval changes).
    first: u64,
}

static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);
static FRAME: AtomicU64 = AtomicU64::new(0);
// Port of LarpCity d61fde2856d0 / Zelbrad VIda-LARP 6426a77.
static LAST_BEGIN: Mutex<Option<Instant>> = Mutex::new(None);

pub(crate) fn even_pacing() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = !matches!(
            std::env::var("LARP_EVEN_PACING").as_deref().map(str::trim),
            Ok("0" | "off" | "OFF" | "false" | "FALSE")
        );
        if on {
            tracing::info!("even frame pacing enabled (LARP_EVEN_PACING=0 disables)");
        }
        on
    })
}

fn paced_start(previous: Option<Instant>, interval: Duration, now: Instant) -> Instant {
    let target = previous.map_or(now, |t| t + interval);
    // Keep tiny wake-up errors off the next tick, but rebase on real stalls.
    if now.saturating_duration_since(target) < Duration::from_millis(2) { target } else { now }
}

/// Live `frame_rate` override from F10 (`larp_hle::settings::asking`, issue #219):
/// `(interval_us, until_frame)`. When the title commits a live `frame_rate` change,
/// its `frame_settings_apply_display_q` reads the previous value and calls
/// `SetFrameIntervalX` with the stale interval right before committing the new
/// block. Applying the new interval immediately and correcting any stale
/// `SetFrameIntervalX` during that commit window eliminates the 1-change lag.
static LIVE_OVERRIDE_US: AtomicU64 = AtomicU64::new(0);
static LIVE_OVERRIDE_UNTIL: AtomicU64 = AtomicU64::new(0);
/// The clock's interval before the live change: the stale value the title
/// may still ask for in the window (`0`: no clock ran yet).
static LIVE_STALE_US: AtomicU64 = AtomicU64::new(0);

// An explicit cap survives the short F10 commit window. The title may
// request 16,667 us at startup even after accepting a saved 45 fps.
static MIN_INTERVAL_US: AtomicU64 = AtomicU64::new(0);

fn fps_interval_us(fps: u32) -> u64 {
    (1_000_000u64 + u64::from(fps) / 2) / u64::from(fps)
}

/// Set the upper bound on the base frame rate. None returns control to the title.
pub fn set_fps_cap(fps: Option<u32>) {
    let us = fps.filter(|&f| f > 0).map_or(0, fps_interval_us);
    MIN_INTERVAL_US.store(us, Ordering::Release);
    tracing::info!(?fps, min_interval_us = us, "frame interval: configured base fps cap");
}

/// Applies a live `frame_rate` cap from the layer's F10 settings menu immediately
/// and shields the clock against the title's stale `SetFrameIntervalX` calls
/// emitted during the same settings commit (#219).
pub fn apply_live_fps(fps: Option<u32>) {
    let Some(fps) = fps.filter(|&f| f > 0) else {
        LIVE_OVERRIDE_US.store(0, Ordering::Relaxed);
        LIVE_OVERRIDE_UNTIL.store(0, Ordering::Relaxed);
        LIVE_STALE_US.store(0, Ordering::Relaxed);
        return;
    };
    let us = fps_interval_us(fps);
    let until = FRAME.load(Ordering::Relaxed).saturating_add(4);
    let stale = clock().as_ref().map_or(0, |c| c.interval.as_micros() as u64);
    LIVE_OVERRIDE_US.store(us, Ordering::Relaxed);
    LIVE_STALE_US.store(stale, Ordering::Relaxed);
    LIVE_OVERRIDE_UNTIL.store(until, Ordering::Release);
    let interval = Duration::from_micros(us);
    tracing::info!(fps, ?interval, "frame interval: applied live frame_rate setting");
    set_clock_interval(interval);
}

fn set_clock_interval(interval: Duration) {
    // A new interval starts from now, after the last tick handed out.
    let first = LAST
        .iter()
        .map(|t| t.load(Ordering::Relaxed))
        .max()
        .unwrap_or(0);
    *clock() = Some(Clock {
        start: Instant::now(),
        interval,
        first,
    });
}

/// A live F10 cap and the commit window that protects it.
#[derive(Clone, Copy, Default)]
struct Live {
    /// The live cap's interval (`0`: none).
    us: u64,
    /// The last frame of the window.
    until: u64,
    /// The interval before the change (`0`: no clock ran yet).
    stale_us: u64,
}

fn effective_interval_us(asked_us: u32) -> Duration {
    let until = LIVE_OVERRIDE_UNTIL.load(Ordering::Acquire);
    let live = Live {
        us: LIVE_OVERRIDE_US.load(Ordering::Relaxed),
        until,
        stale_us: LIVE_STALE_US.load(Ordering::Relaxed),
    };
    resolve_interval(asked_us, MIN_INTERVAL_US.load(Ordering::Acquire), live, FRAME.load(Ordering::Relaxed))
}

fn resolve_interval(asked_us: u32, min_us: u64, live: Live, frame: u64) -> Duration {
    // Do not clear an expired value here. That could race a newer F10 commit.
    if live.us != 0 && frame <= live.until {
        // Absorb every request in the window (#219). Under a cap above 60
        // (120) alone, a slower request that is neither the previous value
        // nor the title's 60 Hz commit (a 30 FPS cutscene right after
        // choosing 120) is the title's own; caps up to 60 keep the rule.
        let asked = u64::from(asked_us);
        let own = live.us < SIXTIETH_US
            && asked > live.us
            && asked != SIXTIETH_US
            && live.stale_us != 0
            && live.stale_us != asked;
        if !own {
            return Duration::from_micros(live.us);
        }
    }
    let requested = match asked_us {
        0 => SIXTIETH,
        // The title asks for 60 Hz at boot and on later display commits
        // whatever its own cap. A cap above 60 (120) holds against them;
        // taking the slower of the two would fall back to 60. Past 120 the
        // same holds for its 120 Hz mode, the fastest it has of its own.
        16_667 | 8_333 if min_us != 0 && min_us < u64::from(asked_us) => Duration::from_micros(min_us),
        us => Duration::from_micros(u64::from(us)),
    };
    // Keep slower requests (for example 30 fps during a cutscene).
    requested.max(Duration::from_micros(min_us))
}

fn clock() -> std::sync::MutexGuard<'static, Option<Clock>> {
    CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Device method: a frame every `length` microseconds. The period is how
/// many intervals a frame may take to reach the display (pipeline depth),
/// not part of the rate.
pub(crate) extern "system" fn set_interval(
    _: This,
    _output: This,
    length: u32,
    _period: u32,
    _flags: u32,
) -> HRESULT {
    let interval = effective_interval_us(length);
    tracing::info!(?interval, asked_us = length, "frame interval: asked by the title");
    set_clock_interval(interval);
    S_OK
}

/// The clock's interval now (a sixtieth before the title set one).
fn clock_interval() -> Duration {
    clock().as_ref().map_or_else(|| effective_interval_us(0), |c| c.interval)
}

/// Device method: events are scheduled at every tick.
pub(crate) extern "system" fn schedule(
    _: This,
    _kind: u32,
    _offset: u32,
    _list: *const u8,
    _flags: u32,
) -> HRESULT {
    S_OK
}

/// Frames begun so far (frame waits that ended).
pub fn current() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

/// Per event kind (origin, vblank, flip and later kinds): the last tick a
/// wait for it ended on.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn last(kind: u32) -> &'static AtomicU64 {
    &LAST[(kind as usize).min(LAST.len() - 1)]
}

/// The next tick after now and after the last one a wait for `kind` ended
/// on (an event happens once per tick: a wait woken a little early must not
/// let the next one end on the same tick), and how long until it.
fn next_tick(kind: u32) -> (u64, Duration) {
    let mut clock = clock();
    let c = clock.get_or_insert_with(|| Clock {
        start: Instant::now(),
        interval: effective_interval_us(0),
        first: 0,
    });
    let elapsed = c.start.elapsed().as_nanos();
    let interval = c.interval.as_nanos().max(1);
    let tick =
        (c.first + (elapsed / interval + 1) as u64).max(last(kind).load(Ordering::Relaxed) + 1);
    let at = u128::from(tick - c.first) * interval;
    (
        tick,
        Duration::from_nanos(at.saturating_sub(elapsed) as u64),
    )
}

/// Device method: blocks until the next tick (or the time-out); an origin
/// wait then hands out the new frame's token. Other events keep the token
/// the title passes. Ticks are absolute (start plus whole intervals), so
/// lateness never accumulates.
pub(crate) extern "system" fn wait(
    _: This,
    kind: u32,
    timeout_ms: u32,
    _list: *const u8,
    flags: u32,
    token: *mut u64,
) -> HRESULT {
    larp_tracy::title_thread_name("title: waits for frame events");
    let _zones = crate::submitzones::enter(crate::submitzones::Place::FrameWait);
    let origin = kind == ORIGIN;
    let (mut tick, mut wait) = next_tick(kind);
    let limit = Duration::from_millis(u64::from(timeout_ms));
    let interval = clock_interval();
    // A poll: its time is up before the clock's next tick can come.
    let _timed = crate::framewaits::call(if limit < interval {
        crate::framewaits::Call::EventPoll
    } else {
        crate::framewaits::Call::EventWait
    });
    // A blocking wait for an event that has happened since the last wait
    // for it ended (a frame took longer than a tick) ends at once, on the
    // tick that passed: sleeping on to the next one cost 17 ms of every
    // 730 ms frame (one run: "2.0 frame waits sleeping 16.8 ms"). Polls (a
    // time-out shorter than a tick) answer as before.
    let even = origin && even_pacing() && limit >= interval;
    if even {
        let last = *LAST_BEGIN.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        wait = paced_start(last, interval, now).saturating_duration_since(now);
    } else if limit >= wait
        && tick > last(kind).load(Ordering::Relaxed) + 1
    {
        tick -= 1;
        wait = Duration::ZERO;
    }
    let wait_us = wait.min(limit).as_micros() as u64;
    crate::framewaits::slept(wait_us);
    crate::host::note_hitch_us(crate::host::HITCH_FRAME_WAIT, wait_us);
    let hr = if wait > limit {
        sleep_then_spin(limit);
        TIMEOUT
    } else {
        sleep_then_spin(wait);
        last(kind).fetch_max(tick, Ordering::Relaxed);
        if even {
            let mut last = LAST_BEGIN.lock().unwrap_or_else(|e| e.into_inner());
            *last = Some(paced_start(*last, interval, Instant::now()));
        }
        S_OK
    };
    #[cfg(feature = "diagnostics")]
    {
        use crate::copystat::{C, add};
        add(C::PaceWaits, 1);
        add(C::PaceUs, wait.min(limit).as_micros() as u64);
    }
    // A frame begun on a time-out takes no tick: its flip still does.
    if origin && (hr == S_OK || flags & TOKEN_ON_TIMEOUT != 0) {
        // Tokens count frames (consecutive), not ticks.
        let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
        // The title's frame as it begins one: the origin event's new token.
        larp_tracy::frame_mark_named!("title frame (origin event)");
        crate::host::tick();
        crate::cardmem::pressure_tick(frame);
        crate::stall::start();
        crate::reflex::submit_begin();
        if !token.is_null() {
            // SAFETY: checked non-null; the title passes its token.
            unsafe { token.write(frame) };
        }
    }
    #[cfg(feature = "diagnostics")]
    tracing::trace!(
        kind,
        timeout_ms,
        flags,
        hr,
        tick,
        wait_us = wait.as_micros() as u64,
        frame = current(),
        "frame wait: returned"
    );
    hr
}

/// Device method: no statistics are kept, so none are returned.
pub(crate) extern "system" fn statistics(
    _: This,
    _token: u64,
    _kinds: u32,
    count: *mut u32,
    _out: *mut u8,
) -> HRESULT {
    if !count.is_null() {
        // SAFETY: checked non-null.
        unsafe { count.write(0) };
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_origin_resets_deadline_without_a_short_catchup_frame() {
        let t = Instant::now();
        let late = t + Duration::from_millis(24);
        assert_eq!(paced_start(None, SIXTIETH, t), t);
        assert_eq!(paced_start(Some(t), SIXTIETH, t + Duration::from_millis(17)), t + SIXTIETH);
        assert_eq!(paced_start(Some(t), SIXTIETH, late), late);
        assert_eq!(paced_start(Some(late), SIXTIETH, late), late + SIXTIETH);
    }

    #[test]
    fn sleep_spin_split_keeps_zero_overhead_and_caps_spin_tail_at_1500us() {
        assert_eq!(sleep_spin_split(Duration::ZERO), (Duration::ZERO, Duration::ZERO));
        assert_eq!(
            sleep_spin_split(Duration::from_micros(500)),
            (Duration::ZERO, Duration::from_micros(500))
        );
        assert_eq!(
            sleep_spin_split(Duration::from_micros(1500)),
            (Duration::ZERO, Duration::from_micros(1500))
        );
        assert_eq!(
            sleep_spin_split(Duration::from_micros(1501)),
            (Duration::from_micros(1), Duration::from_micros(1500))
        );
        assert_eq!(
            sleep_spin_split(SIXTIETH),
            (Duration::from_micros(16_667 - 1500), Duration::from_micros(1500))
        );

        let t0 = Instant::now();
        sleep_then_spin(Duration::ZERO);
        assert!(t0.elapsed() < Duration::from_millis(5));

        sleep_then_spin(Duration::MAX);
    }

    #[test]
    fn saved_and_live_fps_caps_handle_title_interval_requests() {
        for (fps, us) in [
            (20, 50_000), (25, 40_000), (30, 33_333), (35, 28_571), (40, 25_000),
            (45, 22_222), (50, 20_000), (55, 18_182), (60, 16_667),
        ] {
            let min = fps_interval_us(fps);
            assert_eq!(min, us);
            for asked in [0, 16_667] {
                assert_eq!(resolve_interval(asked, min, Live::default(), 100), Duration::from_micros(us));
            }
        }
        let us = Duration::from_micros;
        let live = |us, until| Live { us, until, stale_us: 0 };
        assert_eq!(resolve_interval(33_333, 22_222, Live::default(), 100), us(33_333));
        assert_eq!(resolve_interval(33_333, 16_667, live(16_667, 104), 104), us(16_667));
        assert_eq!(resolve_interval(33_333, 16_667, live(16_667, 104), 105), us(33_333));
        assert_eq!(resolve_interval(16_667, 33_333, live(33_333, 104), 100), us(33_333));
        assert_eq!(resolve_interval(16_667, 22_222, live(22_222, 104), 105), us(22_222));
        assert_eq!(resolve_interval(0, 0, live(33_333, 104), 105), SIXTIETH);
    }

    #[test]
    fn configured_120_keeps_its_interval_over_the_titles_60_hz_requests() {
        let tick = Duration::from_micros(8_333);
        assert_eq!(fps_interval_us(120), 8_333);
        assert_eq!(fps_interval_us(60), SIXTIETH_US);
        let min = fps_interval_us(120);
        let none = Live::default();
        assert_eq!(resolve_interval(16_667, min, none, 0), tick);
        assert_eq!(resolve_interval(8_333, min, none, 0), tick);
        // Faster requests stay under the cap.
        assert_eq!(resolve_interval(4_167, min, none, 0), tick);
        // Other title requests (a 30 FPS cutscene, no interval) stay as asked.
        assert_eq!(resolve_interval(33_333, min, none, 0), Duration::from_micros(33_333));
        assert_eq!(resolve_interval(0, min, none, 0), SIXTIETH);
        // Within and after the commit window a 60 Hz request keeps 120.
        let live = Live { us: min, until: 104, stale_us: 16_667 };
        assert_eq!(resolve_interval(16_667, min, live, 104), tick);
        assert_eq!(resolve_interval(16_667, min, live, 200), tick);
        // Returning to 60 or to the title's own value stops the override.
        assert_eq!(resolve_interval(16_667, fps_interval_us(60), none, 300), SIXTIETH);
        assert_eq!(resolve_interval(16_667, 0, none, 400), SIXTIETH);
    }

    #[test]
    fn caps_past_120_hold_against_the_titles_own_modes() {
        for (fps, us) in [(144, 6_944), (165, 6_061), (180, 5_556), (200, 5_000), (240, 4_167)] {
            let min = fps_interval_us(fps);
            assert_eq!(min, us);
            let tick = Duration::from_micros(us);
            for asked in [16_667, 8_333, us as u32, 4_166] {
                assert_eq!(resolve_interval(asked, min, Live::default(), 0), tick, "{fps} asked {asked}");
            }
            // A 30 FPS cutscene is still the title's own.
            assert_eq!(resolve_interval(33_333, min, Live::default(), 0), Duration::from_micros(33_333));
        }
        // At 60 a 120 Hz request stays under the cap.
        assert_eq!(resolve_interval(8_333, SIXTIETH_US, Live::default(), 0), SIXTIETH);
    }

    #[test]
    fn the_frame_timer_never_arms_an_absolute_or_endless_wait() {
        assert_eq!(timer_request(Duration::ZERO), None);
        assert_eq!(timer_request(Duration::MAX), None);
        assert_eq!(timer_request(Duration::from_nanos(1)), Some((-1, 50)));
        assert_eq!(timer_request(Duration::from_millis(8)), Some((-80_000, 58)));
        // The deadline is never left early, whichever wait was used.
        for us in [200, 900, 4_167, 8_333] {
            let wait = Duration::from_micros(us);
            let t0 = Instant::now();
            sleep_then_spin(wait);
            assert!(t0.elapsed() >= wait);
        }
    }

    #[test]
    fn a_cutscene_request_inside_the_commit_window_still_takes_effect() {
        let tick = Duration::from_micros(8_333);
        let cutscene = Duration::from_micros(33_333);
        let min = fps_interval_us(120);
        // 60 -> 120 at frame 100: the window runs to 104.
        let live = Live { us: min, until: 104, stale_us: 16_667 };
        // The stale 60 Hz value and faster requests are absorbed.
        assert_eq!(resolve_interval(16_667, min, live, 101), tick);
        assert_eq!(resolve_interval(4_167, min, live, 101), tick);
        // A one-shot 30 FPS cutscene inside N+4 is the title's own.
        assert_eq!(resolve_interval(33_333, min, live, 102), cutscene);
        assert_eq!(resolve_interval(33_333, min, live, 110), cutscene);
        // Its end returns to the configured 120.
        assert_eq!(resolve_interval(16_667, min, live, 120), tick);

        // Caps up to 60 keep the prior window: 60 -> 40 absorbs the request.
        let min = fps_interval_us(40);
        let live = Live { us: min, until: 104, stale_us: 16_667 };
        assert_eq!(resolve_interval(33_333, min, live, 102), Duration::from_millis(25));
        assert_eq!(resolve_interval(50_000, min, live, 103), Duration::from_millis(25));
        assert_eq!(resolve_interval(33_333, min, live, 105), cutscene);

        // From 30, a 30 FPS request in the window is the stale value.
        let min = fps_interval_us(120);
        let live = Live { us: min, until: 104, stale_us: 33_333 };
        assert_eq!(resolve_interval(33_333, min, live, 102), tick);
        assert_eq!(resolve_interval(33_333, min, live, 105), cutscene);
        // Before any clock ran there is no stale value to tell apart.
        let live = Live { us: min, until: 104, stale_us: 0 };
        assert_eq!(resolve_interval(33_333, min, live, 102), tick);
    }
}
