//! Fixes of the title's own code, from PengVIn's `pengvin-game` (GPL-3.0-or-later) and, where a
//! module says so, from another port: places
//! where the title stops at a break or reads a null pointer on a PC with more threads and other
//! timing than the console's, and hot paths that hold its threads up. Each compares the bytes of
//! the one build it is for (retail `1.0.2.1`) and leaves the title as it is when they differ;
//! each goes in on its own.
//!
//! `LARP_PENGVI_FIXES=off` leaves all of them out, `LARP_PENGVI_FIXES=no-lock,no-frameheap`
//! those named ([`FIXES`]).

mod constant_heap;
mod element_pool;
mod entity_components;
mod job_workers;
#[cfg(test)]
mod page;
mod spin_fixes;
mod tupdate;
mod vehicle_nodes;
mod x3d_fixes;

/// What became of one fix.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    Placed,
    /// The title's bytes are not the ones it was written for.
    Differs,
    Failed(String),
}

/// A fix: its name in `LARP_PENGVI_FIXES`, what it does, and what puts it in place.
///
/// Safety of each function: the title's image is mapped at the first argument for as many bytes
/// as the second says, it stays mapped, and no title thread runs yet.
type Fix = (&'static str, &'static str, unsafe fn(usize, usize) -> Outcome);

const FIXES: [Fix; 15] = [
    ("lock", "critical section: reads the owner before it tries to take it", spin_fixes::critical_lock),
    ("jobpop", "job queue pop: pauses before each retry", spin_fixes::mpmc_pop),
    ("frameheap", "frame heap: allocates without 64-bit divisions", spin_fixes::frameheap),
    ("streambit", "streaming bit: read before it is set", tupdate::stream_bit),
    ("prefetch", "pre-render bucket: next record prefetched", tupdate::prefetch),
    ("idle", "job workers: idle before both queue checks", job_workers::install),
    ("contexts", "frame job contexts: 16 in place of 3", x3d_fixes::job_contexts::install),
    ("fwpool", "archetype load: one worker at a time", x3d_fixes::fw_pool_guard::install),
    ("interior", "interior bounds: a slot without them is skipped", x3d_fixes::interior_pool_aabb::install),
    ("cbuf", "global constants: no upload before their ring exists", x3d_fixes::global_cbuf_upload::install),
    ("component", "entity test: a missing component is inactive", entity_components::inactive),
    ("writhe", "ped test: a missing component is not writhing", entity_components::writhe),
    ("opacity", "inherited opacity: a missing source is none", entity_components::opacity),
    ("vehicle", "vehicle pool: its nodes locked over an object's update", vehicle_nodes::install),
    ("poolfull", "element pool: a full one gives none", element_pool::install),
];

/// Whether `LARP_PENGVI_FIXES`, as `mode`, leaves the fix `name` out.
fn left_out(mode: &str, name: &str) -> bool {
    mode.split(',').map(str::trim).any(|word| {
        word.eq_ignore_ascii_case("off")
            || word == "0"
            || word.get(..3).is_some_and(|no| no.eq_ignore_ascii_case("no-")) && word[3..].eq_ignore_ascii_case(name)
    })
}

/// Puts the fixes into the title image of `size` bytes at `base`. Call before the title runs.
pub fn install(base: usize, size: usize) {
    let mode = std::env::var("LARP_PENGVI_FIXES").unwrap_or_default();
    let (mut placed, mut out) = (Vec::new(), Vec::new());
    for (name, what, put) in FIXES {
        if left_out(&mode, name) {
            out.push(name);
            continue;
        }
        // SAFETY: the mapped image, and no title thread runs yet (this function's contract).
        match unsafe { put(base, size) } {
            Outcome::Placed => placed.push(name),
            Outcome::Differs => {
                tracing::warn!("title patch: {name} left out ({what}): the title's bytes are not the ones expected (another build?)");
            }
            Outcome::Failed(error) => tracing::warn!("title patch: {name} left out ({what}): {error}"),
        }
    }
    tracing::info!(
        placed = placed.len(),
        of = FIXES.len(),
        left_out = %out.join(" "),
        "title patch: PengVIn's fixes of the title's code: {}",
        placed.join(" ")
    );
    // SAFETY: the mapped image, which is never unmapped.
    unsafe { constant_heap::watch(base, size) };
}

/// What the fixes that count have seen since the start, for the log:
/// archetype loads, those that waited for another and the milliseconds they
/// did (of all threads), interior slots without bounds, uploads before their
/// ring.
fn counts() -> [u64; 5] {
    let [calls, waits, waited_us] = x3d_fixes::fw_pool_guard::stats();
    [calls, waits, waited_us / 1000, x3d_fixes::interior_pool_aabb::skipped(), x3d_fixes::global_cbuf_upload::skipped()]
}

/// Whether the image's bytes at `at` are `bytes`.
///
/// # Safety
/// `base..base + size` is mapped.
unsafe fn holds(base: usize, size: usize, at: usize, bytes: &[u8]) -> bool {
    if at.checked_add(bytes.len()).is_none_or(|end| end > size) {
        return false;
    }
    // SAFETY: inside the mapped image (checked against its size).
    unsafe { std::slice::from_raw_parts((base + at) as *const u8, bytes.len()) == bytes }
}

/// `new` over the `old` at `at`, if those are the image's bytes there.
///
/// # Safety
/// The image is mapped at `base` for `size` bytes, no title thread runs, and `new` may stand
/// for `old` whole.
unsafe fn rewrite(base: usize, size: usize, at: usize, old: &[u8], new: &[u8]) -> Outcome {
    // SAFETY: the caller's promise.
    if !unsafe { holds(base, size, at, old) } {
        return Outcome::Differs;
    }
    // SAFETY: compared just above; the caller's promise.
    outcome(unsafe { larp_loader::patch(base + at, old, new) })
}

fn outcome(done: Result<(), larp_loader::DetourError>) -> Outcome {
    match done {
        Ok(()) => Outcome::Placed,
        Err(e) => Outcome::Failed(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fix_is_left_out_by_its_name_or_with_all() {
        assert!(!left_out("", "lock"));
        assert!(!left_out("on", "lock"));
        assert!(left_out("off", "lock") && left_out("0", "opacity"));
        assert!(left_out("no-lock, NO-frameheap", "lock") && left_out("no-lock, NO-frameheap", "frameheap"));
        assert!(!left_out("no-lock,no-frameheap", "jobpop"));
        assert!(!left_out("é,no", "lock"));
    }

    #[test]
    fn no_two_fixes_have_one_name() {
        let names: std::collections::BTreeSet<_> = FIXES.iter().map(|f| f.0).collect();
        assert_eq!(names.len(), FIXES.len());
    }

    /// An image too short for any of them is left alone by all of them.
    #[test]
    fn a_short_image_is_left_alone() {
        let image = page::Mapping::anonymous(0x4000, page::Access::ReadWrite).unwrap();
        for (name, _, put) in FIXES {
            // SAFETY: a mapping of our own of that size; nothing runs it.
            assert_eq!(unsafe { put(image.addr(), 0x4000) }, Outcome::Differs, "{name}");
        }
        assert!(image.as_slice().unwrap().iter().all(|&b| b == 0));
    }

    /// All of them go into the retail build, its file laid out as the loader does and none of it
    /// run: `LARP_TEST_TITLE` names it.
    #[test]
    #[ignore = "needs the title's executable (LARP_TEST_TITLE)"]
    fn all_go_into_the_retail_build() {
        let file = std::fs::read(std::env::var("LARP_TEST_TITLE").unwrap()).unwrap();
        let u16_at = |at: usize| usize::from(u16::from_le_bytes(file[at..at + 2].try_into().unwrap()));
        let u32_at = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        let pe = u32_at(0x3c);
        let (sections, optional) = (u16_at(pe + 6), u16_at(pe + 20));
        let size = u32_at(pe + 24 + 56);
        let mut image = page::Mapping::anonymous(size, page::Access::ReadWrite).unwrap();
        let bytes = image.as_mut_slice().unwrap();
        for i in 0..sections {
            let at = pe + 24 + optional + 40 * i;
            let (len, to, from) = (u32_at(at + 16), u32_at(at + 12), u32_at(at + 20));
            bytes[to..to + len].copy_from_slice(&file[from..from + len]);
        }
        for (name, _, put) in FIXES {
            // SAFETY: a mapping of our own of that size; nothing runs it.
            assert_eq!(unsafe { put(image.addr(), size) }, Outcome::Placed, "{name}");
        }
        // Each compares before it writes, so none goes in twice.
        for (name, _, put) in FIXES {
            // SAFETY: as above.
            assert_eq!(unsafe { put(image.addr(), size) }, Outcome::Differs, "{name} again");
        }
    }
}
