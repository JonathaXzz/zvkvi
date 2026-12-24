//! A look at what the card spends its time on, a few seconds of every half
//! minute, in every run (`LARP_CARD_LOOK`): what a frame that takes longer
//! than its neighbours has more of than they do.
//!
//! [`crate::cardzones`] times every pipeline's work in a run made for that
//! (`LARP_CARD_TIMES`), which costs the run some of what it measures. A
//! look takes that module's coarser marks instead (dispatches by their
//! program, draws by their set of targets, the layer's own lists), and only
//! while it lasts: between looks a list pays two loads for each draw. Each
//! list's marks are kept with the frame its recording began in, so what is
//! printed is by frame and not by second:
//!
//! - the typical frame, as the median of each kind of work over the frames
//!   looked at, the heaviest kinds first;
//! - the frames that took longest from their first list to the next frame's,
//!   each with the kinds that took more in it than they typically do, and
//!   how much of it no list of ours or the title's covers (the queue idle,
//!   or work of frame generation's own, whose lists take no timestamps).
//! - the title's families of programs (one name, a program for each
//!   material), each added up: how long, how many of its programs ran and
//!   how many barrier calls stood among them, which no single one of
//!   hundreds of small programs shows.
//!
//! The report is put together on a thread of its own, a second after the
//! look, once the frames' last lists have landed.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Whether lists begun now take timestamps for a look, and whether any did.
static TAKING: AtomicBool = AtomicBool::new(false);
static EVER: AtomicBool = AtomicBool::new(false);
/// Frames presented since the start: the number of the one being recorded.
static FRAME: AtomicU32 = AtomicU32::new(0);
/// Timestamp heaps that may still be made in this frame. The first look
/// needs one for each list there is; made all at once they would be a
/// hitch of their own.
static ROOM: AtomicU32 = AtomicU32::new(0);
const HEAPS_A_FRAME: u32 = 6;

/// The frames after a look in which its lists still land.
const LANDING: u32 = 24;
/// Marks kept at most, for a look over far more work than any seen.
const MOST: usize = 400_000;

static LOOK: Mutex<Option<Look>> = Mutex::new(None);

/// What a look has gathered.
struct Look {
    /// The first frame looked at and, once it is over, the one behind the last.
    first: u32,
    end: Option<u32>,
    names: HashMap<String, u32>,
    /// Frame, host queue, kind, barrier calls behind it, ticks.
    marks: Vec<(u32, u8, u32, u32, u64)>,
    /// Frame, host queue, first and last timestamp of each list.
    lists: Vec<(u32, u8, u64, u64)>,
    /// Of each list, the kind that took longest in it.
    mostly: Vec<u32>,
    /// By the kind [`crate::cardzones::mark`] was given: ticks, commands.
    costs: HashMap<u64, (u64, u32)>,
    /// `crate::shortsends`'s counts at the start, and at the end what was
    /// added.
    ended: [u64; 2],
    /// Frames with a list that had no heap of timestamps.
    short: HashSet<u32>,
    /// Between the presents, in milliseconds.
    presents: BTreeMap<u32, f32>,
    /// Lists that had no room for all their marks, and the marks: their work
    /// goes under each list's last one.
    full: (u32, u64),
}

impl Look {
    fn new(first: u32) -> Self {
        Look {
            first,
            end: None,
            names: HashMap::new(),
            marks: Vec::new(),
            lists: Vec::new(),
            mostly: Vec::new(),
            costs: HashMap::new(),
            ended: crate::shortsends::counts(),
            short: HashSet::new(),
            presents: BTreeMap::new(),
            full: (0, 0),
        }
    }

    /// [`landed`] for a frame looked at.
    fn landed<'a>(&mut self, queue: u8, frame: u32, missed: u32, marks: impl Iterator<Item = Marked<'a>>, t: &[u64]) {
        if t.len() < 2 {
            return;
        }
        if self.marks.len() >= MOST {
            self.short.insert(frame);
            return;
        }
        if missed > 0 {
            self.full.0 += 1;
            self.full.1 += u64::from(missed);
        }
        let mut most = (0, 0);
        for (mark, t) in marks.zip(t.windows(2)) {
            let next = self.names.len() as u32;
            let kind = match self.names.get(mark.name) {
                Some(&kind) => kind,
                None => *self.names.entry(mark.name.to_owned()).or_insert(next),
            };
            let ticks = t[1].saturating_sub(t[0]);
            self.marks.push((frame, queue, kind, mark.waits, ticks));
            most = most.max((ticks, kind));
            // (What a list has no room for runs under its last mark.)
            if missed == 0 {
                let cost = self.costs.entry(mark.what).or_default();
                *cost = (cost.0 + ticks, cost.1 + mark.works.max(1));
            }
        }
        self.lists.push((frame, queue, t[0], t[t.len() - 1]));
        self.mostly.push(most.1);
    }
}

/// A mark of a list that has landed: the kind it was given
/// ([`crate::cardzones::mark`]), its name, and the barrier calls and the
/// commands behind it.
pub(crate) struct Marked<'a> {
    pub(crate) what: u64,
    pub(crate) name: &'a str,
    pub(crate) waits: u32,
    pub(crate) works: u32,
}

fn look() -> std::sync::MutexGuard<'static, Option<Look>> {
    LOOK.lock().unwrap_or_else(|e| e.into_inner())
}

#[inline(always)]
pub(crate) fn taking() -> bool {
    TAKING.load(Relaxed)
}

#[inline(always)]
pub(crate) fn ever() -> bool {
    EVER.load(Relaxed)
}

/// The frame being recorded, for the lists begun in it.
pub(crate) fn number() -> u32 {
    FRAME.load(Relaxed)
}

/// `LARP_CARD_LOOK`: `off`, or the seconds a look lasts and how many apart
/// looks begin, `5/30` unless set.
fn parse(text: Option<&str>) -> Option<(Duration, Duration)> {
    const USUAL: (u64, u64) = (5, 30);
    let text = text.map_or("", str::trim);
    if ["off", "0", "false", "no"].iter().any(|no| text.eq_ignore_ascii_case(no)) {
        return None;
    }
    let (long, apart) = text
        .split_once('/')
        .and_then(|(long, apart)| Some((long.trim().parse().ok()?, apart.trim().parse().ok()?)))
        .filter(|&(long, apart): &(u64, u64)| long >= 1 && apart > long && apart <= 3600)
        .unwrap_or(USUAL);
    Some((Duration::from_secs(long), Duration::from_secs(apart)))
}

/// When looks begin and end: the presenting thread's.
struct Turns {
    long: Duration,
    apart: Duration,
    began: Instant,
    last: Instant,
    /// Frames until a look that is over is read.
    landing: u32,
}

/// A timestamp heap may be made for a list now; else the frame is counted
/// as one not seen whole.
pub(crate) fn may_make() -> bool {
    let room = ROOM.fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1)).is_ok();
    if !room && let Some(look) = look().as_mut() {
        look.short.insert(number());
    }
    room
}

/// At each frame presented, on the presenting thread.
pub(crate) fn frame() {
    static TURNS: OnceLock<Option<Mutex<Turns>>> = OnceLock::new();
    let turns = TURNS.get_or_init(|| {
        let set = std::env::var("LARP_CARD_LOOK").ok();
        let turns = parse(set.as_deref());
        match turns {
            Some((long, apart)) => {
                tracing::info!("a look at the card's time: {} s of every {} (LARP_CARD_LOOK)", long.as_secs(), apart.as_secs());
            }
            None => tracing::info!("a look at the card's time: off (LARP_CARD_LOOK)"),
        }
        turns.map(|(long, apart)| {
            let now = Instant::now();
            Mutex::new(Turns { long, apart, began: now, last: now, landing: 0 })
        })
    });
    let Some(turns) = turns else {
        return;
    };
    let mut turns = turns.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let took = now.duration_since(turns.last).as_secs_f32() * 1e3;
    turns.last = now;
    let done = FRAME.fetch_add(1, Relaxed);
    ROOM.store(HEAPS_A_FRAME, Relaxed);
    if taking() {
        let over = now.duration_since(turns.began) >= turns.long;
        if let Some(look) = look().as_mut() {
            look.presents.insert(done, took);
            if over {
                look.end = Some(done);
                let now = crate::shortsends::counts();
                look.ended = [now[0] - look.ended[0], now[1] - look.ended[1]];
            }
        }
        if over {
            TAKING.store(false, Relaxed);
            turns.landing = LANDING;
        }
    } else if turns.landing > 0 {
        turns.landing -= 1;
        if turns.landing == 0
            && let Some(look) = look().take()
            && let Some(hz) = crate::host::host().and_then(|h| h.queue_clock(crate::queues::GRAPHICS)).map(|(_, hz)| hz)
        {
            // (No report where no thread is to be had.)
            let _ = std::thread::Builder::new().name("card look".to_owned()).spawn(move || print(&look, hz));
        }
    } else if now.duration_since(turns.began) >= turns.apart {
        turns.began = now;
        *look() = Some(Look::new(done + 1));
        EVER.store(true, Relaxed);
        TAKING.store(true, Relaxed);
    }
}

/// `program`'s name in a mark, with the family the title's name for it says it
/// is of.
pub(crate) fn of_family(program: &str, family: &str) -> String {
    format!("{program} ({family})")
}

/// The family in a name made by [`of_family`].
fn family(name: &str) -> Option<&str> {
    Some(name.strip_suffix(')')?.rsplit_once(" (")?.1).filter(|f| !f.contains(' '))
}

/// A list begun in `frame` ran on host queue `queue`: its marks, their
/// timestamps with the close's behind them, and the marks it had no room for.
pub(crate) fn landed<'a>(queue: usize, frame: u32, missed: u32, marks: impl Iterator<Item = Marked<'a>>, t: &[u64]) {
    if let Some(look) = look().as_mut().filter(|l| frame >= l.first && l.end.is_none_or(|end| frame < end)) {
        look.landed(queue as u8, frame, missed, marks, t);
    }
}

/// A frame looked at, in milliseconds.
struct Frame {
    number: u32,
    /// From its first list on the graphics queue to the next frame's.
    whole: f64,
    /// Between its present and the one before.
    present: f64,
    /// Of `whole`, what no list on the graphics queue covers.
    bare: f64,
    /// By kind, both queues' (the compute queue's under a kind of their own).
    kinds: HashMap<(u8, u32), Work>,
}

/// What a frame has of a kind of work: how long, in how many stretches, and
/// the barrier calls behind them.
#[derive(Clone, Copy, Default)]
struct Work {
    ms: f64,
    runs: u32,
    waits: u32,
}

impl Work {
    fn add(&mut self, other: Work) {
        self.ms += other.ms;
        self.runs += other.runs;
        self.waits += other.waits;
    }
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
}

/// The stretches some list covers, in order, none touching another.
fn busy(mut spans: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    spans.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::new();
    for (start, end) in spans {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    merged
}

/// The frames of a look that were seen whole: all of their lists with
/// timestamps, and the next frame's first one known.
fn frames(look: &Look, hz: u64) -> Vec<Frame> {
    let ms = |ticks: u64| ticks as f64 * 1e3 / hz as f64;
    let mut spans: BTreeMap<u32, Vec<(u64, u64)>> = BTreeMap::new();
    for &(frame, queue, start, end) in &look.lists {
        if usize::from(queue) == crate::queues::GRAPHICS && end >= start && start != 0 {
            spans.entry(frame).or_default().push((start, end));
        }
    }
    let busy = busy(spans.values().flatten().copied().collect());
    let mut kinds: HashMap<u32, HashMap<(u8, u32), Work>> = HashMap::new();
    for &(frame, queue, kind, waits, ticks) in &look.marks {
        kinds.entry(frame).or_default().entry((queue, kind)).or_default().add(Work { ms: ms(ticks), runs: 1, waits });
    }
    let first = |frame: u32| spans.get(&frame).and_then(|s| s.iter().map(|s| s.0).min());
    let mut seen = Vec::new();
    for &number in spans.keys() {
        let (Some(from), Some(to)) = (first(number), first(number + 1)) else {
            continue;
        };
        if to <= from || look.short.contains(&number) {
            continue;
        }
        // The stretch from this frame's first list to the next one's, less
        // what lists of any frame cover of it: the first list of a frame is
        // sent ahead, and most of the frame before runs after it.
        let covered: u64 = busy.iter().map(|&(s, e)| e.min(to).saturating_sub(s.max(from))).sum();
        seen.push(Frame {
            number,
            whole: ms(to - from),
            present: look.presents.get(&number).copied().map_or(0.0, f64::from),
            bare: ms((to - from).saturating_sub(covered)),
            kinds: kinds.remove(&number).unwrap_or_default(),
        });
    }
    seen
}

/// The kinds typically heaviest that are printed, the frames that took
/// longest, and the kinds of each.
const KINDS: usize = 60;
const LONGEST: usize = 4;
const MORE: usize = 6;
/// The families of programs that are printed.
const FAMILIES: usize = 20;

/// The families typically heaviest, of more than one program each: what a
/// frame spends in all of a family's programs, how many of them ran and the
/// barrier calls behind them, each by the median of the frames.
fn families(seen: &[Frame], names: &[&str]) -> Vec<String> {
    let mut of: HashMap<&str, HashSet<u32>> = HashMap::new();
    let mut frames: Vec<HashMap<&str, Work>> = Vec::with_capacity(seen.len());
    for frame in seen {
        let mut sums: HashMap<&str, Work> = HashMap::new();
        for (&(_, kind), &work) in &frame.kinds {
            if let Some(family) = family(names[kind as usize]) {
                of.entry(family).or_default().insert(kind);
                sums.entry(family).or_default().add(work);
            }
        }
        frames.push(sums);
    }
    let typical = |family: &str, get: fn(&Work) -> f64| {
        median(&mut frames.iter().map(|f| f.get(family).map_or(0.0, get)).collect::<Vec<_>>())
    };
    let mut heaviest: Vec<(&str, f64)> =
        of.iter().filter(|(_, kinds)| kinds.len() > 1).map(|(&family, _)| (family, typical(family, |w| w.ms))).collect();
    heaviest.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
    heaviest
        .iter()
        .take(FAMILIES)
        .filter(|(_, ms)| *ms >= 0.05)
        .map(|(family, ms)| {
            format!(
                "{family} {ms:.2} ({:.0} runs, {:.0} barrier calls)",
                typical(family, |w| f64::from(w.runs)),
                typical(family, |w| f64::from(w.waits)),
            )
        })
        .collect()
}

/// How long the graphics queue's lists were, which nothing of another queue
/// comes between (`crate::shortsends`): how many a frame has, those of over
/// 2 ms, and what the longest are made of.
fn lengths(look: &Look, seen: &[Frame], hz: u64, names: &[&str]) -> String {
    const LONG: f64 = 2.0;
    const LISTED: usize = 6;
    let whole: HashSet<u32> = seen.iter().map(|f| f.number).collect();
    let mut frames: HashMap<u32, (f64, f64, f64)> = HashMap::new();
    let mut long: HashMap<u32, (u32, f64)> = HashMap::new();
    for (&(frame, queue, start, end), &mostly) in look.lists.iter().zip(&look.mostly) {
        if usize::from(queue) != crate::queues::GRAPHICS || !whole.contains(&frame) {
            continue;
        }
        let ms = end.saturating_sub(start) as f64 * 1e3 / hz as f64;
        let of = frames.entry(frame).or_default();
        (of.0, of.2) = (of.0 + 1.0, of.2.max(ms));
        if ms > LONG {
            of.1 += 1.0;
            let kind = long.entry(mostly).or_default();
            *kind = (kind.0 + 1, kind.1.max(ms));
        }
    }
    let typical = |get: fn(&(f64, f64, f64)) -> f64| median(&mut frames.values().map(get).collect::<Vec<_>>());
    let mut long: Vec<_> = long.into_iter().collect();
    long.sort_by(|a, b| b.1.1.total_cmp(&a.1.1).then(a.0.cmp(&b.0)));
    let long: Vec<String> = long
        .iter()
        .take(LISTED)
        .map(|&(kind, (n, ms))| format!("{} up to {ms:.1} ({:.2} a frame)", names[kind as usize], f64::from(n) / frames.len().max(1) as f64))
        .collect();
    let presents = look.presents.len().max(1) as f64;
    format!(
        "a look at the card's time: lists: {:.0} a frame, {:.0} of over {LONG} ms, the longest {:.1} ms, by the median; those of \
         over {LONG} ms by what takes most of them: {}; {:.1} ended early and {:.1} sends more a frame (LARP_FG_SHORT_SENDS)",
        typical(|f| f.0),
        typical(|f| f.1),
        typical(|f| f.2),
        if long.is_empty() { "none".to_owned() } else { long.join("; ") },
        look.ended[0] as f64 / presents,
        look.ended[1] as f64 / presents,
    )
}

/// The report of a look, or why there is none.
fn report(look: &Look, hz: u64) -> Result<Vec<String>, String> {
    let mut seen = frames(look, hz);
    if seen.len() < 10 {
        return Err(format!("{} frames seen whole of {}", seen.len(), look.presents.len()));
    }
    let mut names = vec![""; look.names.len()];
    for (name, &kind) in &look.names {
        names[kind as usize] = name;
    }
    let name = |(queue, kind): (u8, u32)| {
        let tag = if usize::from(queue) == crate::queues::GRAPHICS { "" } else { " (compute queue)" };
        format!("{}{tag}", names[kind as usize])
    };
    let all: HashSet<(u8, u32)> = seen.iter().flat_map(|f| f.kinds.keys().copied()).collect();
    let typical: HashMap<(u8, u32), f64> = all
        .into_iter()
        .map(|kind| (kind, median(&mut seen.iter().map(|f| f.kinds.get(&kind).map_or(0.0, |w| w.ms)).collect::<Vec<_>>())))
        .collect();
    let of = |get: fn(&Frame) -> f64| median(&mut seen.iter().map(get).collect::<Vec<_>>());
    let (whole, bare) = (of(|f| f.whole), of(|f| f.bare));
    let mut heaviest: Vec<_> = typical.iter().filter(|(_, ms)| **ms > 0.0).collect();
    heaviest.sort_by(|a, b| b.1.total_cmp(a.1));
    let listed: Vec<String> = heaviest.iter().take(KINDS).map(|(kind, ms)| format!("{} {ms:.2}", name(**kind))).collect();
    let rest: f64 = heaviest.iter().skip(KINDS).map(|(_, ms)| **ms).sum();
    let mut lines = vec![format!(
        "a look at the card's time (LARP_CARD_LOOK), ms a frame by the median of {} frames: {whole:.1} from one frame's first \
         list to the next one's, {bare:.1} of it in no list (idle, or frame generation's own work): {}; the other {} kinds \
         {rest:.2}",
        seen.len(),
        listed.join("; "),
        heaviest.len().saturating_sub(KINDS),
    )];
    let families = families(&seen, &names);
    if !families.is_empty() {
        lines.push(format!("a look at the card's time: families of programs, ms a frame by the median: {}", families.join("; ")));
    }
    if look.full.0 > 0 {
        lines.push(format!(
            "a look at the card's time: {} lists had no room for {} more marks: what ran there is under each one's last mark",
            look.full.0, look.full.1
        ));
    }
    lines.push(lengths(look, &seen, hz, &names));
    seen.sort_by(|a, b| b.whole.total_cmp(&a.whole));
    for f in seen.iter().take(LONGEST).filter(|f| f.whole > whole * 1.2) {
        let mut more: Vec<_> =
            f.kinds.iter().map(|(kind, w)| (*kind, w.ms, w.ms - typical.get(kind).copied().unwrap_or(0.0))).collect();
        more.sort_by(|a, b| b.2.total_cmp(&a.2));
        let more: Vec<String> = more
            .iter()
            .take(MORE)
            .filter(|(_, _, by)| *by > 0.2)
            .map(|(kind, ms, by)| format!("{} {ms:.2} (+{by:.2})", name(*kind)))
            .collect();
        lines.push(format!(
            "a look at the card's time: frame {} took {:.1} ms ({:.1} between presents), {:.1} in no list (+{:.1}); more than \
             typical: {}",
            f.number,
            f.whole,
            f.present,
            f.bare,
            f.bare - bare,
            if more.is_empty() { "nothing by itself".to_owned() } else { more.join("; ") }
        ));
    }
    Ok(lines)
}

fn print(look: &Look, hz: u64) {
    let hz = hz.max(1);
    for (&what, &(ticks, commands)) in &look.costs {
        crate::shortsends::learn(what, ticks as f64 * 1e3 / hz as f64, commands);
    }
    match report(look, hz) {
        Ok(lines) => lines.iter().for_each(|line| tracing::info!("{line}")),
        Err(why) => tracing::info!("a look at the card's time: nothing to say of it ({why})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_says_how_long_and_how_far_apart() {
        let s = Duration::from_secs;
        assert_eq!(parse(None), Some((s(5), s(30))));
        assert_eq!(parse(Some("on")), Some((s(5), s(30))));
        assert_eq!(parse(Some(" 2/20 ")), Some((s(2), s(20))));
        assert_eq!(parse(Some("20/2")), Some((s(5), s(30))));
        assert_eq!(parse(Some("Off")), None);
        assert_eq!(parse(Some("0")), None);
    }

    /// Frames of a list on the graphics queue each, 10 ms of `shade` and
    /// 5 ms of `blur`, 5 ms in no list; frame 7 with 30 ms of `shade`.
    fn gathered() -> Look {
        let mut look = Look::new(0);
        look.names = HashMap::from([("shade".to_owned(), 0), ("blur".to_owned(), 1)]);
        let mut at = 1000;
        for frame in 0..20 {
            let shade = if frame == 7 { 30 } else { 10 };
            look.marks.push((frame, crate::queues::GRAPHICS as u8, 0, 0, shade));
            look.marks.push((frame, crate::queues::GRAPHICS as u8, 1, 0, 5));
            look.lists.push((frame, crate::queues::GRAPHICS as u8, at, at + shade + 5));
            look.mostly.push(0);
            look.presents.insert(frame, 20.0);
            at += shade + 10;
        }
        look
    }

    #[test]
    fn the_long_frame_is_told_by_what_it_had_more_of() {
        let look = gathered();
        let seen = frames(&look, 1000);
        // (The last one's end is not known.)
        assert_eq!(seen.len(), 19);
        assert!(seen.iter().all(|f| (f.bare - 5.0).abs() < 1e-9));
        let lines = report(&look, 1000).unwrap();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("20.0 from one frame") && lines[0].contains("shade 10.00; blur 5.00"), "{}", lines[0]);
        assert!(lines[1].contains("lists: 1 a frame, 1 of over 2 ms, the longest 15.0 ms"), "{}", lines[1]);
        assert!(lines[1].contains("most of them: shade up to 35.0 (1.00 a frame)"), "{}", lines[1]);
        assert!(lines[2].contains("frame 7 took 40.0 ms") && lines[2].contains("shade 30.00 (+20.00)"), "{}", lines[2]);
        assert!(!lines[2].contains("blur"));
    }

    /// Each frame's first list is sent ahead and runs before the main one of
    /// the frame before: what that one covers is not told as in no list.
    #[test]
    fn a_list_that_runs_after_the_next_frames_first_one_is_not_idle_time() {
        let mut look = Look::new(0);
        look.names = HashMap::from([("shade".to_owned(), 0)]);
        for frame in 0..12u32 {
            let at = 1000 + u64::from(frame) * 20;
            look.lists.push((frame, crate::queues::GRAPHICS as u8, at, at + 2));
            look.lists.push((frame, crate::queues::GRAPHICS as u8, at + 22, at + 37));
            look.marks.push((frame, crate::queues::GRAPHICS as u8, 0, 0, 17));
        }
        let seen = frames(&look, 1000);
        assert_eq!(seen.len(), 11);
        // 20 ms from one first list to the next: 2 of it, 15 of the main
        // list of the frame before, 3 in none. (The first has none before.)
        assert_eq!(seen[0].bare, 18.0);
        assert!(seen[1..].iter().all(|f| (f.bare - 3.0).abs() < 1e-9));
    }

    /// Hundreds of small programs of one name are told as one family, with
    /// what ran and what waited; a family of one program is not told apart,
    /// and a list without room for its marks is said to be one.
    #[test]
    fn a_familys_programs_are_added_up() {
        assert_eq!(family(&of_family("compute 0123456789abcdef", "CS_RaytracingResolve")), Some("CS_RaytracingResolve"));
        assert_eq!(family("layer: upscaler (XeSS)"), Some("XeSS"));
        assert_eq!(family("draws 1920x1080, 1 target"), None);
        let mut look = Look::new(0);
        let at = |frame: u32| 1000 + u64::from(frame) * 1000;
        for frame in 0..12u32 {
            let names: Vec<String> = (0..300).map(|i| of_family(&format!("compute {i:016x}"), "CS_Resolve")).collect();
            let mark = |what, name, waits| Marked { what, name, waits, works: 2 };
            let marks = names.iter().map(|n| mark(1, n.as_str(), 1)).chain([mark(2, "compute ff (CS_Alone)", 7)]);
            let t: Vec<u64> = (0..=300).map(|i| at(frame) + i * 2).chain([at(frame) + 650]).collect();
            look.presents.insert(frame, 20.0);
            look.landed(crate::queues::GRAPHICS as u8, frame, 3, marks, &t);
        }
        assert_eq!(look.full, (12, 36));
        // Of lists with work under the wrong mark nothing is learned.
        assert!(look.costs.is_empty());
        let marks = [(1, 0), (2, 3), (1, 4)].map(|(what, works)| Marked { what, name: "a", waits: 0, works });
        look.landed(crate::queues::GRAPHICS as u8, 12, 0, marks.into_iter(), &[10, 30, 90, 100]);
        assert_eq!((look.costs[&1], look.costs[&2]), ((30, 5), (60, 3)));
        let lines = report(&look, 1000).unwrap();
        assert!(lines[1].ends_with("by the median: CS_Resolve 600.00 (300 runs, 300 barrier calls)"), "{}", lines[1]);
        assert!(lines[2].contains("12 lists had no room for 36 more marks"), "{}", lines[2]);
    }

    #[test]
    fn a_frame_not_seen_whole_is_left_out() {
        let mut look = gathered();
        look.short.insert(7);
        assert_eq!(report(&look, 1000).unwrap().len(), 2);
        look.lists.truncate(8);
        assert!(report(&look, 1000).is_err());
    }
}
