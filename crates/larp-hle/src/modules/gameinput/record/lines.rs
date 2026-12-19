//! The recorder's lines (`super`): a pad's changes written as input
//! script steps with `w` times. Std only, so they are tested off Windows.

use std::time::Duration;

/// Sticks and triggers are written in steps of this.
const STEP: f32 = 0.05;
/// A stick nearer its rest than this, or a trigger below it, is at rest:
/// a controller's drift writes nothing.
const REST: f32 = 0.1;

/// What a recording starts with: the start screen's press, as a replay
/// makes it.
pub const HEADER: &str = "# Recorded with LARP_INPUT_RECORD: the controller on pad slot 0, from the world's first tick.\n\
# Add `w<seconds> mark <label>` and `w<seconds> shot <name>` lines where you want them.\n\
0s until-world a 1500\nw0 mark world\n";

fn round(v: f32) -> f32 {
    let r = (v / STEP).round() * STEP;
    if r == 0.0 { 0.0 } else { r }
}

fn stick(x: f32, y: f32) -> (f32, f32) {
    if x * x + y * y < REST * REST {
        (0.0, 0.0)
    } else {
        (round(x.clamp(-1.0, 1.0)), round(y.clamp(-1.0, 1.0)))
    }
}

fn trigger(v: f32) -> f32 {
    if v < REST { 0.0 } else { round(v.min(1.0)) }
}

fn number(v: f32) -> String {
    if v == 0.0 {
        "0".into()
    } else {
        format!("{v:.2}")
    }
}

/// What was written last, to write only changes.
pub struct Recorder {
    names: &'static [(&'static str, u32)],
    buttons: u32,
    sticks: [(f32, f32); 2],
    triggers: [f32; 2],
}

impl Recorder {
    pub fn new(names: &'static [(&'static str, u32)]) -> Self {
        Self {
            names,
            buttons: 0,
            sticks: [(0.0, 0.0); 2],
            triggers: [0.0; 2],
        }
    }

    /// The lines for the pad as it is `at` since the world came up:
    /// buttons pressed or let go, then sticks and triggers that moved a step.
    /// `axes`: left trigger, right trigger, left x, left y, right x, right y.
    pub fn observe(&mut self, at: Duration, buttons: u32, axes: [f32; 6]) -> Vec<String> {
        let t = format!("w{:.3}", at.as_secs_f64());
        let mut lines = Vec::new();
        let changed = buttons ^ self.buttons;
        for &(name, bit) in self.names {
            if changed & bit != 0 {
                let how = if buttons & bit != 0 { "down" } else { "up" };
                lines.push(format!("{t} {how} {name}"));
            }
        }
        self.buttons = buttons;
        let [lt, rt, lx, ly, rx, ry] = axes;
        for (i, (side, (x, y))) in [("l", (lx, ly)), ("r", (rx, ry))].into_iter().enumerate() {
            let now = stick(x, y);
            if now != self.sticks[i] {
                self.sticks[i] = now;
                lines.push(format!(
                    "{t} stick {side} {} {}",
                    number(now.0),
                    number(now.1)
                ));
            }
        }
        for (i, (side, v)) in [("l", lt), ("r", rt)].into_iter().enumerate() {
            let now = trigger(v);
            if now != self.triggers[i] {
                self.triggers[i] = now;
                lines.push(format!("{t} trigger {side} {}", number(now)));
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: &[(&str, u32)] = &[("A", 1), ("X", 4)];
    const REST_AXES: [f32; 6] = [0.0; 6];

    fn at(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn buttons_are_written_down_and_up() {
        let mut r = Recorder::new(NAMES);
        assert_eq!(r.observe(at(1000), 1, REST_AXES), ["w1.000 down A"]);
        assert!(r.observe(at(1050), 1, REST_AXES).is_empty());
        assert_eq!(
            r.observe(at(1200), 4, REST_AXES),
            ["w1.200 up A", "w1.200 down X"]
        );
    }

    #[test]
    fn sticks_are_written_in_steps_and_drift_is_rest() {
        let mut r = Recorder::new(NAMES);
        assert!(
            r.observe(at(0), 0, [0.0, 0.0, 0.04, -0.03, 0.0, 0.0])
                .is_empty()
        );
        assert_eq!(
            r.observe(at(500), 0, [0.0, 0.0, 0.52, 0.0, 0.0, 0.0]),
            ["w0.500 stick l 0.50 0"]
        );
        assert!(
            r.observe(at(516), 0, [0.0, 0.0, 0.51, 0.01, 0.0, 0.0])
                .is_empty()
        );
        assert_eq!(
            r.observe(at(700), 0, [0.0, 0.0, 0.0, 0.0, -1.0, 0.31]),
            ["w0.700 stick l 0 0", "w0.700 stick r -1.00 0.30"]
        );
    }

    #[test]
    fn triggers_are_written_and_let_go() {
        let mut r = Recorder::new(NAMES);
        assert_eq!(
            r.observe(at(2000), 0, [0.0, 1.0, 0.0, 0.0, 0.0, 0.0]),
            ["w2.000 trigger r 1.00"]
        );
        assert_eq!(r.observe(at(2500), 0, REST_AXES), ["w2.500 trigger r 0"]);
    }

    #[test]
    fn the_header_starts_with_the_start_screen_press_and_a_mark() {
        assert!(HEADER.lines().any(|l| l == "0s until-world a 1500"));
        assert!(HEADER.lines().any(|l| l == "w0 mark world"));
    }

    #[test]
    fn recorded_lines_parse_as_a_script() {
        let mut r = Recorder::new(NAMES);
        let mut text = HEADER.to_owned();
        for l in r.observe(at(10), 1, [0.0, 1.0, 0.52, -0.5, -1.0, 0.31]) {
            text.push_str(&l);
            text.push('\n');
        }
        let steps = crate::modules::gameinput::script::steps::parse(&text, NAMES)
            .expect("a recording is a script");
        assert_eq!(steps.len(), 6);
    }
}
