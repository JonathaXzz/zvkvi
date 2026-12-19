//! The input script's lines (`super`'s grammar), apart from playing them:
//! std only, so they are tested off Windows too.

use std::time::Duration;

/// A press's hold when the line gives none.
pub const PRESS: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    /// Since the process started.
    Seconds(Duration),
    /// Frames begun.
    Frame(u64),
    /// Since the title's first in-game tick (`crate::world`).
    World(Duration),
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Press(u32, Duration),
    Down(u32),
    Up(u32),
    /// Left (0) or right (1), x, y.
    Stick(usize, f32, f32),
    Trigger(usize, f32),
    /// Press the button every so often until the world is up.
    UntilWorld(u32, Duration),
    /// Save the next presented frame under this name.
    Shot(String),
    /// Start a segment of the frame times with this label.
    Mark(String),
    /// The script is over: tell the runner.
    Done,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub when: When,
    pub what: What,
}

fn button_name(buttons: &[(&str, u32)], bit: u32) -> String {
    buttons
        .iter()
        .find(|b| b.1 == bit)
        .map_or_else(|| "?".into(), |b| b.0.to_owned())
}

fn side_name(side: usize) -> &'static str {
    if side == 0 { "l" } else { "r" }
}

/// A step's action as a line of the script would write it.
pub fn describe(what: &What, buttons: &[(&str, u32)]) -> String {
    let name = |b| button_name(buttons, b);
    match what {
        What::Press(b, held) => format!("press {} {} ms", name(*b), held.as_millis()),
        What::Down(b) => format!("down {}", name(*b)),
        What::Up(b) => format!("up {}", name(*b)),
        What::Stick(s, x, y) => format!("stick {} {x} {y}", side_name(*s)),
        What::Trigger(s, v) => format!("trigger {} {v}", side_name(*s)),
        What::UntilWorld(b, every) => format!("until-world {} {}", name(*b), every.as_millis()),
        What::Shot(n) => format!("shot {n}"),
        What::Mark(l) => format!("mark {l}"),
        What::Done => "done".into(),
    }
}

fn seconds(word: &str, full: &str) -> Result<Duration, String> {
    word.parse::<f64>()
        .ok()
        .filter(|s| *s >= 0.0)
        .and_then(|s| Duration::try_from_secs_f64(s).ok())
        .ok_or_else(|| format!("bad time `{full}`"))
}

fn when(word: &str) -> Result<When, String> {
    if let Some(frame) = word.strip_prefix('f') {
        frame
            .parse()
            .map(When::Frame)
            .map_err(|_| format!("bad frame `{word}`"))
    } else if let Some(s) = word.strip_prefix('w') {
        seconds(s, word).map(When::World)
    } else if let Some(s) = word.strip_suffix('s') {
        seconds(s, word).map(When::Seconds)
    } else {
        Err(format!(
            "`{word}` is no time (`<seconds>s`, `w<seconds>` or `f<frame>`)"
        ))
    }
}

fn button(buttons: &[(&str, u32)], word: &str) -> Result<u32, String> {
    buttons
        .iter()
        .find(|b| b.0.eq_ignore_ascii_case(word))
        .map(|b| b.1)
        .ok_or_else(|| format!("unknown button `{word}`"))
}

fn side(word: &str) -> Result<usize, String> {
    match word {
        "l" | "L" => Ok(0),
        "r" | "R" => Ok(1),
        _ => Err(format!("`{word}` is neither l nor r")),
    }
}

fn level(word: &str, low: f32) -> Result<f32, String> {
    word.parse::<f32>()
        .ok()
        .filter(|v| (low..=1.0).contains(v))
        .ok_or_else(|| format!("`{word}` is not a number from {low} to 1"))
}

fn millis(word: &str) -> Result<Duration, String> {
    word.parse::<u64>()
        .ok()
        .filter(|&ms| ms > 0)
        .map(Duration::from_millis)
        .ok_or_else(|| format!("`{word}` is no time in milliseconds"))
}

/// A name for a file or a label: no path separators, nothing a file name
/// on Windows refuses.
fn name(word: &str) -> Result<String, String> {
    let bad = |c: char| {
        matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
    };
    if word.is_empty() || word.contains(bad) || word == "." || word == ".." {
        Err(format!("`{word}` is no name (letters, digits, - and _)"))
    } else {
        Ok(word.to_owned())
    }
}

fn what(buttons: &[(&str, u32)], words: &[&str]) -> Result<What, String> {
    let button = |w| button(buttons, w);
    Ok(match words {
        ["press", b] => What::Press(button(b)?, PRESS),
        ["press", b, ms] => What::Press(button(b)?, millis(ms)?),
        ["down", b] => What::Down(button(b)?),
        ["up", b] => What::Up(button(b)?),
        ["stick", s, x, y] => What::Stick(side(s)?, level(x, -1.0)?, level(y, -1.0)?),
        ["trigger", s, v] => What::Trigger(side(s)?, level(v, 0.0)?),
        ["until-world", b, ms] => What::UntilWorld(button(b)?, millis(ms)?),
        ["shot", n] => What::Shot(name(n)?),
        ["mark", l] => What::Mark(name(l)?),
        ["done"] => What::Done,
        _ => {
            return Err(
                "not a step (press, down, up, stick, trigger, until-world, shot, mark, done)"
                    .into(),
            );
        }
    })
}

/// The steps of a script, or the first bad line (from 1) and what is wrong.
pub fn parse(text: &str, buttons: &[(&str, u32)]) -> Result<Vec<Step>, (usize, String)> {
    let mut steps = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default();
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some((first, rest)) = words.split_first() else {
            continue;
        };
        let step = when(first).and_then(|when| what(buttons, rest).map(|what| Step { when, what }));
        steps.push(step.map_err(|e| (i + 1, e))?);
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u32 = 1;
    const X: u32 = 2;
    const BUTTONS: &[(&str, u32)] = &[("A", A), ("X", X)];

    fn one(line: &str) -> Step {
        let mut steps = parse(line, BUTTONS).expect("parses");
        assert_eq!(steps.len(), 1);
        steps.remove(0)
    }

    fn refused(text: &str) -> (usize, String) {
        parse(text, BUTTONS).expect_err("refused")
    }

    #[test]
    fn world_times_count_from_the_first_tick() {
        let s = one("w12.5 press a");
        assert_eq!(s.when, When::World(Duration::from_millis(12_500)));
        assert_eq!(s.what, What::Press(A, PRESS));
    }

    #[test]
    fn until_world_presses_a_button_every_so_often() {
        let s = one("0s until-world a 1500");
        assert_eq!(s.when, When::Seconds(Duration::ZERO));
        assert_eq!(s.what, What::UntilWorld(A, Duration::from_millis(1500)));
    }

    #[test]
    fn shot_mark_and_done() {
        assert_eq!(
            one("w3 shot street-day").what,
            What::Shot("street-day".into())
        );
        assert_eq!(one("w3 mark walk").what, What::Mark("walk".into()));
        assert_eq!(one("w90 done  # the end").what, What::Done);
    }

    #[test]
    fn bad_lines_are_refused_with_their_number() {
        assert_eq!(refused("w1 press a\nw2 shot").0, 2);
        assert_eq!(refused("0s until-world a 0").0, 1);
        assert_eq!(refused("wx press a").0, 1);
        assert_eq!(refused("w1 shot ../up").0, 1);
        assert_eq!(refused("w1 done now").0, 1);
    }

    #[test]
    fn the_old_forms_are_as_they_were() {
        assert_eq!(
            one("2.5s press x 300").what,
            What::Press(X, Duration::from_millis(300))
        );
        assert_eq!(one("f600 down A").when, When::Frame(600));
        assert_eq!(one("1s stick l -1 0.5").what, What::Stick(0, -1.0, 0.5));
        assert_eq!(one("1s trigger r 1").what, What::Trigger(1, 1.0));
        assert_eq!(one("1s up a").what, What::Up(A));
        assert!(parse("# only a comment\n\n", BUTTONS).unwrap().is_empty());
    }

    #[test]
    fn the_example_route_parses() {
        const ALL: &[(&str, u32)] = &[("A", 1), ("X", 2), ("Y", 4)];
        let text = include_str!("../../../../../../scripts/test-route-example.txt");
        let steps = parse(text, ALL).expect("the example route is a script");
        assert_eq!(
            steps.first().map(|s| &s.what),
            Some(&What::UntilWorld(1, Duration::from_millis(1500)))
        );
        assert_eq!(steps.last().map(|s| &s.what), Some(&What::Done));
    }

    #[test]
    fn steps_describe_themselves_as_lines() {
        assert_eq!(
            describe(&What::UntilWorld(A, Duration::from_millis(1500)), BUTTONS),
            "until-world A 1500"
        );
        assert_eq!(describe(&What::Press(X, PRESS), BUTTONS), "press X 150 ms");
        assert_eq!(describe(&What::Shot("s".into()), BUTTONS), "shot s");
    }
}
