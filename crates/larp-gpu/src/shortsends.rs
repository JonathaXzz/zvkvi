//! Short sends to the card while frames are generated (`LARP_FG_SHORT_SENDS`).
//!
//! A generated picture is shown from a queue of its own: a copy into the window's next back buffer and a present, a
//! fraction of a millisecond. The card has one graphics engine for both queues and goes from one's work to the other's
//! between command lists only, never inside one, be it draws or dispatches; and of the lists handed over in one
//! `ExecuteCommandLists` the driver makes a few pieces, not one each. A picture whose time comes while a long piece runs
//! waits for its end, and the pictures behind it follow at once.
//!
//! Measured on an RX 6800 XT (Adrenalin 26.11.2) with XeSS frame generation at 6x over a frame of 37 ms in 60 lists, two
//! of them of 10 and 6 ms, sent in five calls: 52% of the pictures came within a quarter of the even step and 14% closer
//! than half of it. With no list and no send longer than 2 ms: 93% and none, at the same frame rate. A list alone in its
//! call costs the card 12 to 17 us, which is why short ones still go together.
//!
//! So while frames are generated a list ends before the draw or dispatch that would take it past [`MOST`]
//! (`crate::list`, as it ends at a bottom-of-pipe write a queue may wait for), and a submission goes to the card in
//! calls no longer than that ([`execute`]). What work takes is learned by its kind from the looks at the card's time
//! (`crate::cardlook`): a dispatch by its program, a draw by its set of targets, the layer's own by its name. Before the
//! first look nothing is known, and nothing changes.

use std::cell::RefCell;
use std::sync::OnceLock;
use std::sync::atomic::{
    AtomicBool, AtomicU32, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

use windows::Win32::Graphics::Direct3D12::ID3D12CommandList;
use windows::core::Interface;

use crate::hostqueue::HostQueue;

/// The most a list and a send may take, in tenths of a microsecond: 2 ms.
const MOST: u32 = 20_000;
/// What is shorter than this is not worth an end of its own ahead of work that is long by itself: 0.5 ms.
const LEAST: u32 = MOST / 4;

/// Whether what takes `sum` ends before work that takes `takes`.
fn over(sum: u32, takes: u32) -> bool {
    sum >= LEAST && sum.saturating_add(takes) > MOST
}

/// What `LARP_FG_SHORT_SENDS` asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Asked {
    Off,
    /// While frames are generated.
    Usual,
    /// Always, and a list of its own for every draw and dispatch: for tests.
    Every,
}

fn parse(text: Option<&str>) -> Asked {
    match text.unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "0" | "off" | "false" | "no" => Asked::Off,
        "every" => Asked::Every,
        _ => Asked::Usual,
    }
}

fn asked() -> Asked {
    static ASKED: OnceLock<Asked> = OnceLock::new();
    *ASKED.get_or_init(|| parse(std::env::var("LARP_FG_SHORT_SENDS").ok().as_deref()))
}

/// Whether lists and sends are kept short now, and whether every draw and dispatch has a list of its own.
static ON: AtomicBool = AtomicBool::new(false);
static EVERY: AtomicBool = AtomicBool::new(false);

#[inline(always)]
pub(crate) fn on() -> bool {
    ON.load(Relaxed)
}

/// At the start, and at each frame presented.
pub(crate) fn frame() {
    let on = match asked() {
        Asked::Off => false,
        Asked::Usual => crate::xefg::shown_each() > 1 || crate::dlssfg::generated_each() > 0,
        Asked::Every => {
            EVERY.store(true, Relaxed);
            true
        }
    };
    if ON.swap(on, Relaxed) != on {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::info!(
                "short sends: no list and no send to the card over {} ms while frames are generated (LARP_FG_SHORT_SENDS=0: \
                 as the title makes them)",
                f64::from(MOST) / 1e4
            );
        });
    }
}

/// The kinds of work known: how many, and how far from its place one may lie.
const KINDS: usize = 1 << 13;
const REACH: usize = 16;

/// What one command of a kind of work takes, in tenths of a microsecond. Read by every recording thread, written by the
/// look's alone.
struct Costs([(AtomicU64, AtomicU32); KINDS]);

impl Costs {
    const fn new() -> Costs {
        Costs([const { (AtomicU64::new(0), AtomicU32::new(0)) }; KINDS])
    }

    fn places(kind: u64) -> impl Iterator<Item = usize> {
        let first = (kind.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 51) as usize;
        (0..REACH).map(move |i| (first + i) % KINDS)
    }

    fn of(&self, kind: u64) -> u32 {
        for place in Self::places(kind) {
            let (is, takes) = &self.0[place];
            match is.load(Acquire) {
                0 => break,
                known if known == kind => return takes.load(Relaxed),
                _ => {}
            }
        }
        0
    }

    /// `kind` took `tenths` a command in the last look: halfway there from what was known. Forgotten where its places
    /// are all taken by others.
    fn learn(&self, kind: u64, tenths: u32) {
        for place in Self::places(kind) {
            let (is, takes) = &self.0[place];
            match is.load(Relaxed) {
                0 => {
                    takes.store(tenths, Relaxed);
                    is.store(kind, Release);
                    return;
                }
                known if known == kind => {
                    takes.store(takes.load(Relaxed).midpoint(tenths), Relaxed);
                    return;
                }
                _ => {}
            }
        }
    }
}

static COSTS: Costs = Costs::new();

fn cost(kind: u64) -> u32 {
    if EVERY.load(Relaxed) {
        MOST
    } else if kind == 0 {
        0
    } else {
        COSTS.of(kind)
    }
}

/// For a test: a list of its own for every draw and dispatch, or as at a start.
#[cfg(test)]
pub(crate) fn every(yes: bool) {
    EVERY.store(yes || asked() == Asked::Every, Relaxed);
    ON.store(EVERY.load(Relaxed), Relaxed);
}

/// A look saw `commands` of a kind of work take `ms` in all.
pub(crate) fn learn(kind: u64, ms: f64, commands: u32) {
    if kind != 0 && commands != 0 && ms > 0.0 {
        COSTS.learn(kind, (ms * 1e4 / f64::from(commands)) as u32);
    }
}

/// What the work recorded into a host list is known to take. One thread records a list.
#[derive(Default)]
pub(crate) struct OnList {
    /// The kind of the last command, and what one of it takes.
    kind: AtomicU64,
    each: AtomicU32,
    sum: AtomicU32,
    /// The title's split barriers begun in it and not ended yet.
    halves: AtomicU32,
}

impl OnList {
    pub(crate) fn reset(&self) {
        self.kind.store(0, Relaxed);
        self.each.store(0, Relaxed);
        self.sum.store(0, Relaxed);
        self.halves.store(0, Relaxed);
    }

    fn each(&self, kind: u64) -> u32 {
        if self.kind.load(Relaxed) != kind {
            self.kind.store(kind, Relaxed);
            self.each.store(cost(kind), Relaxed);
        }
        self.each.load(Relaxed)
    }

    /// Whether the list has to end before a draw or dispatch of `kind`. Never between the halves of a split barrier.
    pub(crate) fn full(&self, kind: u64) -> bool {
        over(self.sum.load(Relaxed), self.each(kind)) && self.halves.load(Relaxed) == 0
    }

    /// A draw or dispatch of `kind` is recorded into it.
    pub(crate) fn add(&self, kind: u64) {
        self.takes_more(self.each(kind));
    }

    /// Work of the layer's own of `kind` is recorded into it.
    pub(crate) fn own(&self, kind: u64) {
        if on() {
            self.takes_more(COSTS.of(kind));
        }
    }

    fn takes_more(&self, tenths: u32) {
        self.sum.store(self.sum.load(Relaxed).saturating_add(tenths), Relaxed);
    }

    /// A barrier entry of the title's is recorded into it: the first half of a split one, the second, or neither.
    pub(crate) fn half(&self, first: bool, second: bool) {
        if first {
            self.halves.store(self.halves.load(Relaxed).saturating_add(1), Relaxed);
        } else if second {
            self.halves.store(self.halves.load(Relaxed).saturating_sub(1), Relaxed);
        }
    }

    pub(crate) fn takes(&self) -> u32 {
        self.sum.load(Relaxed)
    }
}

thread_local! {
    /// What the lists of the submission this thread prepares take, by their addresses. Those not here are of
    /// next to nothing, or not known.
    static TAKES: RefCell<Vec<(usize, u32)>> = const { RefCell::new(Vec::new()) };
}

/// A submission begins to be prepared on this thread.
pub(crate) fn submission() {
    TAKES.with_borrow_mut(Vec::clear);
}

/// `list` is one of the submission's and takes `tenths`.
pub(crate) fn takes(list: &impl Interface, tenths: u32) {
    if on() && tenths != 0 {
        TAKES.with_borrow_mut(|lists| lists.push((list.as_raw() as usize, tenths)));
    }
}

/// `list` is one of the layer's own for work of `kind`.
pub(crate) fn layer(list: &impl Interface, kind: u64) {
    if on() {
        takes(list, COSTS.of(kind));
    }
}

/// Where a send of lists that take `tenths` each ends and the next begins.
fn ends(tenths: impl Iterator<Item = u32>) -> impl Iterator<Item = usize> {
    let mut sum = 0u32;
    tenths.enumerate().filter_map(move |(i, takes)| {
        let ends = over(sum, takes);
        sum = if ends { takes } else { sum.saturating_add(takes) };
        ends.then_some(i)
    })
}

/// Hands `lists` of the submission this thread prepared to the graphics queue, in calls that are short.
///
/// # Safety
/// As `crate::residency::execute`.
pub(crate) unsafe fn execute(queue: &HostQueue, lists: &[Option<ID3D12CommandList>]) {
    let mut start = 0;
    if on() && lists.len() > 1 {
        TAKES.with_borrow(|known| {
            let takes = |list: &Option<ID3D12CommandList>| {
                let at = list.as_ref().map_or(0, |list| list.as_raw() as usize);
                known.iter().find(|(list, _)| *list == at).map_or(0, |(_, tenths)| *tenths)
            };
            for end in ends(lists.iter().map(takes)) {
                // SAFETY: the caller's lists, each handed over once and in order.
                unsafe { crate::residency::execute(queue, &lists[start..end]) };
                start = end;
                SENDS.fetch_add(1, Relaxed);
            }
        });
    }
    // SAFETY: as above.
    unsafe { crate::residency::execute(queue, &lists[start..]) };
}

/// Lists ended early, and calls made more than the title's submissions need.
static CUTS: AtomicU64 = AtomicU64::new(0);
static SENDS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn cut() {
    CUTS.fetch_add(1, Relaxed);
}

/// Since the start, for the look's report.
pub(crate) fn counts() -> [u64; 2] {
    [CUTS.load(Relaxed), SENDS.load(Relaxed)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch() {
        for off in ["0", "off", " False "] {
            assert_eq!(parse(Some(off)), Asked::Off);
        }
        assert_eq!(parse(Some("every")), Asked::Every);
        assert_eq!((parse(None), parse(Some("1"))), (Asked::Usual, Asked::Usual));
    }

    #[test]
    fn what_work_takes_is_learned_halfway_each_time_and_unknown_work_takes_nothing() {
        let costs = Box::new(Costs::new());
        assert_eq!(costs.of(7), 0);
        costs.learn(7, 100);
        costs.learn(8, 5);
        assert_eq!((costs.of(7), costs.of(8), costs.of(9)), (100, 5, 0));
        costs.learn(7, 300);
        assert_eq!(costs.of(7), 200);
    }

    /// As many kinds as a long session has, and far more: what is kept is right, and what is not reads as unknown.
    #[test]
    fn more_kinds_than_there_is_room_for_are_forgotten_not_mixed_up() {
        let costs = Box::new(Costs::new());
        let kind = |i: u64| 0x0000_01f4_0000_0000 + i * 0x140;
        for i in 1..=3000 {
            costs.learn(kind(i), i as u32);
        }
        assert!((1..=3000).all(|i| costs.of(kind(i)) == i as u32));
        for i in 3001..=20_000 {
            costs.learn(kind(i), i as u32);
        }
        assert!((1..=3000).all(|i| costs.of(kind(i)) == i as u32));
        assert!((3001..=20_000).all(|i| [0, i as u32].contains(&costs.of(kind(i)))));
    }

    /// A list with a kind of work known to it, and what one of it takes.
    fn of(tenths: u32) -> OnList {
        let list = OnList::default();
        list.kind.store(7, Relaxed);
        list.each.store(tenths, Relaxed);
        list
    }

    /// The commands of `tenths` each that go into a list before it ends.
    fn into_one(tenths: u32) -> usize {
        let list = of(tenths);
        (0..100_000).take_while(|_| !list.full(7) && { list.add(7); true }).count()
    }

    #[test]
    fn a_list_ends_before_what_would_make_it_long() {
        assert_eq!((into_one(10_000), into_one(9_999), into_one(7_000)), (2, 2, 2));
        assert_eq!((into_one(4_000), into_one(500)), (5, 40));
        // Long by itself: in a list of its own.
        assert_eq!((into_one(MOST), into_one(5 * MOST)), (1, 1));
        // Nothing known of it: never.
        assert_eq!(into_one(0), 100_000);
        // Hardly anything before long work goes along with it.
        let list = of(5 * MOST);
        list.takes_more(LEAST - 1);
        assert!(!list.full(7));
        list.takes_more(1);
        assert!(list.full(7));
    }

    #[test]
    fn no_list_ends_between_the_halves_of_a_split_barrier() {
        let list = of(MOST);
        list.add(7);
        assert!(list.full(7));
        list.half(true, false);
        list.half(false, false);
        list.half(true, false);
        list.half(false, true);
        assert!(!list.full(7));
        list.half(false, true);
        assert!(list.full(7));
        // The second half of one begun in another list.
        list.half(false, true);
        assert!(list.full(7));
        list.half(true, false);
        list.reset();
        assert_eq!((list.takes(), list.halves.load(Relaxed)), (0, 0));
    }

    #[test]
    fn a_submission_goes_out_in_short_sends() {
        let of = |ms: &[f64]| ends(ms.iter().map(|ms| (ms * 1e4) as u32).collect::<Vec<_>>().into_iter()).collect::<Vec<_>>();
        assert_eq!(of(&[]), []);
        assert_eq!(of(&[0.0; 9]), []);
        assert_eq!(of(&[0.4; 12]), [5, 10]);
        // The long ones alone, but for a little ahead of them; nothing comes behind one, known or not.
        assert_eq!(of(&[0.6, 10.0, 0.0, 0.6, 6.0]), [1, 2, 4]);
        assert_eq!(of(&[0.4, 10.0, 0.0, 0.4, 6.0]), [2]);
        assert_eq!(of(&[10.0, 0.0, 0.0]), [1]);
    }
}
