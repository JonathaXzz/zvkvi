//! Scripted gamepad input, `LARP_INPUT_SCRIPT=<path>`: timed steps that
//! press host pad slot 0's buttons, sticks and triggers, for runs nobody
//! plays. Slot 0 is then always connected: the script's state on top of the
//! host pad there (buttons added, a stick or trigger the script sets taking
//! its value), or the script's alone with none there. The steps run in the
//! poll thread, so a reading is made per change of the merged state.
//!
//! One step a line, `#` starts a comment:
//!
//! ```text
//! <when> <what>
//! <when>: <seconds>s since the process started | f<frame> (frames begun)
//!         | w<seconds> since the world came up (the title's first in-game
//!         tick, `crate::world`): the same moment of play however long
//!         compiling and loading took
//! <what>: press <button> [<ms>]   down, held <ms> (150), up
//!         down <button> | up <button>
//!         stick <l|r> <x> <y>     -1 to 1, up positive; held until the
//!                                 next; 0 0 hands it back to the host
//!         trigger <l|r> <v>       0 to 1; 0 hands it back to the host
//!         until-world <button> <ms>  press it every <ms> until the world
//!                                 is up (gets past the start screen)
//!         shot <name>             the next presented frame saved as
//!                                 <LARP_INPUT_SCRIPT_OUT>\<name>.png
//!         mark <label>            `# <label>` in the LARP_FRAMETIMES file:
//!                                 the times after it are that segment
//!         done                    writes <LARP_INPUT_SCRIPT_OUT>\done, for
//!                                 a runner waiting on the script
//! ```
//!
//! Buttons: A, B, X, Y, MENU, VIEW, UP, DOWN, LEFT, RIGHT, LEFT_SHOULDER,
//! RIGHT_SHOULDER, LEFT_STICK, RIGHT_STICK (any case). Each step happens
//! once, at the first poll at or after its moment; steps due at the same
//! poll happen in file order. A bad line refuses the whole script.
//! `scripts/test-route.ps1` runs scenes with these.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::{
    A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PadState, RIGHT, RIGHT_SHOULDER,
    RIGHT_STICK, Source, UP, VIEW, X, Y,
};

pub(super) mod steps;

use steps::{PRESS, Step, What, When};

pub(super) const BUTTONS: [(&str, u32); 14] = [
    ("A", A),
    ("B", B),
    ("X", X),
    ("Y", Y),
    ("MENU", MENU),
    ("VIEW", VIEW),
    ("UP", UP),
    ("DOWN", DOWN),
    ("LEFT", LEFT),
    ("RIGHT", RIGHT),
    ("LEFT_SHOULDER", LEFT_SHOULDER),
    ("RIGHT_SHOULDER", RIGHT_SHOULDER),
    ("LEFT_STICK", LEFT_STICK),
    ("RIGHT_STICK", RIGHT_STICK),
];

/// The folder `shot` and `done` write to, if set.
fn out_folder() -> Option<PathBuf> {
    std::env::var_os("LARP_INPUT_SCRIPT_OUT")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

/// An `until-world` under way: the button, how often, the next press.
struct Repeat {
    bit: u32,
    every: Duration,
    next: Instant,
}

/// The host's input with the script's pad on host slot 0.
struct Scripted {
    host: Box<dyn Source>,
    started: Instant,
    /// Steps still to happen, in file order.
    pending: Vec<Step>,
    buttons: u32,
    /// A press's release: when, and the button.
    releases: Vec<(Instant, u32)>,
    sticks: [Option<(f32, f32)>; 2],
    triggers: [Option<f32>; 2],
    repeat: Option<Repeat>,
    out: Option<PathBuf>,
}

impl Scripted {
    /// Brings the script up to now: releases first, so a press made in this
    /// poll is seen down by at least one reading.
    fn advance(&mut self) {
        let now = Instant::now();
        let buttons = &mut self.buttons;
        self.releases.retain(|&(at, bit)| {
            let due = at <= now;
            if due {
                *buttons &= !bit;
            }
            !due
        });
        let world = crate::world::since();
        if let Some(r) = &mut self.repeat {
            if world.is_some() {
                tracing::info!("input script: the world is up; until-world presses end");
                self.repeat = None;
            } else if now >= r.next {
                self.buttons |= r.bit;
                self.releases.push((now + PRESS, r.bit));
                r.next = now + r.every;
            }
        }
        if self.pending.is_empty() {
            return;
        }
        let elapsed = now.saturating_duration_since(self.started);
        let frame = larp_gpu::frame::current();
        let due = |s: &Step| match s.when {
            When::Seconds(at) => elapsed >= at,
            When::Frame(at) => frame >= at,
            When::World(at) => world.is_some_and(|w| w >= at),
        };
        let (due, left): (Vec<Step>, Vec<Step>) =
            std::mem::take(&mut self.pending).into_iter().partition(due);
        self.pending = left;
        for step in due {
            tracing::info!(
                "input script: frame {frame}, {:.2} s, world {}: {}",
                elapsed.as_secs_f64(),
                world.map_or_else(|| "-".into(), |w| format!("{:.2} s", w.as_secs_f64())),
                steps::describe(&step.what, &BUTTONS)
            );
            match step.what {
                What::Press(bit, held) => {
                    self.buttons |= bit;
                    self.releases.push((now + held, bit));
                }
                What::Down(bit) => self.buttons |= bit,
                What::Up(bit) => self.buttons &= !bit,
                What::Stick(s, x, y) => self.sticks[s] = (x != 0.0 || y != 0.0).then_some((x, y)),
                What::Trigger(s, v) => self.triggers[s] = (v != 0.0).then_some(v),
                What::UntilWorld(bit, every) => {
                    if world.is_none() {
                        self.repeat = Some(Repeat {
                            bit,
                            every,
                            next: now,
                        });
                    }
                }
                What::Shot(name) => match &self.out {
                    Some(out) => larp_gpu::capture::shoot(out.join(format!("{name}.png"))),
                    None => tracing::warn!(
                        "input script: shot {name} not taken; LARP_INPUT_SCRIPT_OUT is unset"
                    ),
                },
                What::Mark(label) => larp_gpu::frametimes::mark(&label),
                What::Done => match &self.out {
                    Some(out) => {
                        if let Err(e) = std::fs::write(out.join("done"), format!("frame {frame}\n"))
                        {
                            tracing::warn!(%e, "input script: done not written");
                        }
                    }
                    None => tracing::info!(
                        "input script: done (LARP_INPUT_SCRIPT_OUT unset, nothing written)"
                    ),
                },
            }
        }
    }

    /// The host pad with the script's state on top.
    fn over(&self, pad: PadState) -> PadState {
        let [(left_x, left_y), (right_x, right_y)] = [
            self.sticks[0].unwrap_or((pad.left_x, pad.left_y)),
            self.sticks[1].unwrap_or((pad.right_x, pad.right_y)),
        ];
        PadState {
            buttons: pad.buttons | self.buttons,
            left_trigger: self.triggers[0].unwrap_or(pad.left_trigger),
            right_trigger: self.triggers[1].unwrap_or(pad.right_trigger),
            left_x,
            left_y,
            right_x,
            right_y,
        }
    }
}

impl Source for Scripted {
    fn pad(&mut self, slot: usize) -> Option<PadState> {
        let host = self.host.pad(slot);
        if slot != 0 {
            return host;
        }
        self.advance();
        Some(self.over(host.unwrap_or_default()))
    }
    fn keys(&mut self) -> Vec<super::KeyState> {
        self.host.keys()
    }
    fn rumbler(&self) -> super::Rumbler {
        self.host.rumbler()
    }
}

/// When the process was created; the script's seconds count from it.
fn process_start() -> Instant {
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: our own process and four valid out pointers.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    let now = Instant::now();
    // FILETIME: 100 ns units since 1601, 11,644,473,600 s before 1970.
    let created = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    let created = Duration::from_nanos(created.saturating_mul(100));
    let since_1601 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        + Duration::from_secs(11_644_473_600);
    let start = since_1601
        .checked_sub(created)
        .filter(|_| ok != 0 && created != Duration::ZERO)
        .and_then(|age| now.checked_sub(age));
    match start {
        Some(start) => start,
        None => {
            tracing::warn!("input script: no process start time; seconds count from now");
            now
        }
    }
}

/// The host's input, with the script `LARP_INPUT_SCRIPT` names played on
/// slot 0; the host's alone when it is unset, unreadable or has a bad line.
pub(super) fn wrap(host: Box<dyn Source>) -> Box<dyn Source> {
    let Some(path) = std::env::var_os("LARP_INPUT_SCRIPT").filter(|p| !p.is_empty()) else {
        return host;
    };
    let path = std::path::PathBuf::from(path);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) => {
            tracing::warn!(path = %path.display(), %e, "input script: not read, none is played");
            return host;
        }
    };
    match steps::parse(&text, &BUTTONS) {
        Ok(steps) => {
            let started = process_start();
            let out = out_folder();
            if let Some(out) = &out
                && let Err(e) = std::fs::create_dir_all(out)
            {
                tracing::warn!(path = %out.display(), %e, "input script: LARP_INPUT_SCRIPT_OUT not made");
            }
            let world_steps = steps.iter().any(|s| {
                matches!(s.when, When::World(_)) || matches!(s.what, What::UntilWorld(..))
            });
            if world_steps && !crate::world::hooked() {
                tracing::warn!(
                    "input script: this build has no in-game tick hook, so its w steps never happen \
                     and until-world presses never end"
                );
            }
            tracing::info!(
                path = %path.display(),
                steps = steps.len(),
                process_age_s = format_args!("{:.1}", started.elapsed().as_secs_f64()),
                "input script: played on pad slot 0, which is connected from now on"
            );
            Box::new(Scripted {
                host,
                started,
                pending: steps,
                buttons: 0,
                releases: Vec::new(),
                sticks: [None; 2],
                triggers: [None; 2],
                repeat: None,
                out,
            })
        }
        Err((line, e)) => {
            tracing::warn!(path = %path.display(), line, "input script: refused, none is played: {e}");
            host
        }
    }
}
