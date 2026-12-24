//! Whether the first frames that trace rays are held back on an AMD card, by what became of the runs before
//! (`crate::rt`; `LARP_RT_HOLD_FRAMES` says it outright).
//!
//! Holding them back ([`FRAMES`] frames whose dispatches that trace are dropped) was made against hangs of the card on
//! entering the world. It leaves what those dispatches write unwritten, for two to three seconds of every entry and of
//! every loading screen: black and coloured stains over the picture. The hangs' causes known since are met where they
//! are (dispatches over structures nothing has built, the order of builds and traces, an "empty" top level the driver
//! can walk: `crate::rt`), and ports without the hold run on the same cards. So nothing is held back, unless a run did
//! not outlive its first traces.
//!
//! That is told by a line in the pipelines' folder: the program it is of, the runs of it that ended in those seconds,
//! and whether one is in them now. A run that finds one that did not come out of them holds back; the one after it
//! tries without again, and if that ends there as well this program always holds back. One that comes out of them takes
//! an end off the count: a run may have been closed in those seconds by who played it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Frames held back where they are.
const FRAMES: u64 = 60;
/// A run that goes on this long after its first traces came out of them: a hang is told of within a few seconds.
const OUTLIVED: Duration = Duration::from_secs(10);
/// Ends in the first traces from which on a program always holds back.
const ALWAYS_FROM: u32 = 2;

/// What the line says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Told {
    ended: u32,
    under_way: bool,
}

/// The line, if it is of `program`; anything else counts as none.
fn read(line: &str, program: &str) -> Told {
    let mut words = line.split_whitespace();
    let mut told = || {
        if words.next()? != program {
            return None;
        }
        let ended = words.next()?.parse().ok()?;
        let under_way = words.next()? == "tracing";
        Some(Told { ended, under_way })
    };
    told().unwrap_or_default()
}

fn written(program: &str, told: Told) -> String {
    format!("{program} {} {}\n", told.ended, if told.under_way { "tracing" } else { "through" })
}

/// How often a run of this program ended in its first traces, by what the last one left, and whether this one holds
/// back.
fn decided(left: Told) -> (u32, bool) {
    let ended = left.ended.saturating_add(u32::from(left.under_way));
    (ended, left.under_way || ended >= ALWAYS_FROM)
}

/// The count of ends after a run came out of its first traces with nothing held back.
fn outlived(ended: u32) -> u32 {
    ended.saturating_sub(1)
}

/// This program: its size and when it was written.
fn program() -> Option<String> {
    let of = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
    let at = of.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("{:x}-{:x}", of.len(), at.as_secs()))
}

struct Kept {
    path: PathBuf,
    program: String,
    ended: AtomicU32,
}

/// `None`: another says what is held back, or there is nowhere to keep the line.
static KEPT: OnceLock<Option<Kept>> = OnceLock::new();
/// Since when this run is in its first traces.
static UNDER_WAY: Mutex<Option<Instant>> = Mutex::new(None);
/// The same, to be looked at every frame.
static WATCHED: AtomicBool = AtomicBool::new(false);
static WRITING: AtomicU32 = AtomicU32::new(0);

/// How many frames this run holds back; asked once, at the first dispatch that traces.
pub(crate) fn frames() -> u64 {
    let mut hold = false;
    KEPT.get_or_init(|| {
        let path = crate::pipeline::kept_in()?.join("first-traces.txt");
        let program = program()?;
        let left = std::fs::read_to_string(&path).map(|line| read(&line, &program)).unwrap_or_default();
        let ended;
        (ended, hold) = decided(left);
        if ended > 0 {
            tracing::warn!(
                ended,
                hold,
                "host ray tracing: runs of this program ended in the first seconds that traced; held back in this one \
                 where hold is true ({})",
                path.display()
            );
        }
        let kept = Kept { path, program, ended: ended.into() };
        if hold {
            write(&kept, false);
        }
        Some(kept)
    });
    if hold { FRAMES } else { 0 }
}

/// The first dispatches that trace after a world was loaded, nothing held back: the run is in its first traces.
pub(crate) fn begin() {
    let Some(kept) = KEPT.get().and_then(Option::as_ref) else { return };
    let mut under_way = UNDER_WAY.lock().unwrap_or_else(|e| e.into_inner());
    *under_way = Some(Instant::now());
    WATCHED.store(true, Relaxed);
    // Before the card gets them.
    write(kept, true);
}

/// A frame was presented: the run goes on.
pub(crate) fn frame() {
    if !WATCHED.load(Relaxed) {
        return;
    }
    let since = *UNDER_WAY.lock().unwrap_or_else(|e| e.into_inner());
    // On a thread of its own: this one is in a frame.
    if since.is_some_and(|at| at.elapsed() >= OUTLIVED) && WATCHED.swap(false, Relaxed) {
        let _ = std::thread::Builder::new().name("larp-first-traces".into()).spawn(end);
    }
}

/// The run came out of its first traces, or ends in good order.
pub(crate) fn end() {
    let mut under_way = UNDER_WAY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(since) = under_way.take() {
        WATCHED.store(false, Relaxed);
        if let Some(kept) = KEPT.get().and_then(Option::as_ref) {
            if since.elapsed() >= OUTLIVED {
                kept.ended.store(outlived(kept.ended.load(Relaxed)), Relaxed);
            }
            write(kept, false);
        }
    }
}

fn write(kept: &Kept, under_way: bool) {
    let line = written(&kept.program, Told { ended: kept.ended.load(Relaxed), under_way });
    if let Err(e) = std::fs::write(&kept.path, line)
        && WRITING.fetch_add(1, Relaxed) == 0
    {
        tracing::warn!(error = %e, path = %kept.path.display(), "host ray tracing: the first traces are not kept (said once)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run of the program: whether it held back, and the line it leaves, ending in its first traces or not. One that
    /// holds back does not come to the mark.
    fn run(line: &mut String, hangs: bool) -> bool {
        let (mut ended, hold) = decided(read(line, "a-1"));
        if !hold && !hangs {
            ended = outlived(ended);
        }
        *line = written("a-1", Told { ended, under_way: hangs && !hold });
        hold
    }

    #[test]
    fn nothing_is_held_back_while_all_is_well() {
        let mut line = String::new();
        for _ in 0..5 {
            assert!(!run(&mut line, false));
        }
    }

    #[test]
    fn after_a_hang_one_run_holds_back_and_after_two_all_do() {
        let mut line = String::new();
        assert!(!run(&mut line, true));
        assert!(run(&mut line, false));
        // Once more without.
        assert!(!run(&mut line, true));
        for _ in 0..5 {
            assert!(run(&mut line, false));
        }
        // Another program starts over.
        assert_eq!(decided(read(&line, "b-2")), (0, false));
    }

    /// Closed by the player in those seconds, now and then: never held back but the once.
    #[test]
    fn runs_that_come_out_of_it_take_ends_off_the_count() {
        let mut line = String::new();
        for _ in 0..4 {
            assert!(!run(&mut line, true));
            assert!(run(&mut line, false));
            assert!(!run(&mut line, false));
        }
    }

    #[test]
    fn a_broken_line_says_nothing() {
        for line in ["", "a-1", "a-1 x tracing", "a-1 1", "\0\0\0\0"] {
            assert_eq!(read(line, "a-1"), Told::default(), "{line:?}");
        }
        let told = Told { ended: 3, under_way: true };
        assert_eq!(read(&written("a-1", told), "a-1"), told);
    }
}
