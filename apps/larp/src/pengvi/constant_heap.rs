//! Watches the title's heap for per-instance shader constants: a bitmap allocator (`+0xf9f00`)
//! over 18 MiB of 16-byte units. When it finds no run of free units the title does not fail: it
//! marks the whole heap used, hands out the bytes before it, and freezes for seconds before it
//! stops. PengVIn gives such a request from an overflow of its own (its `constant_heap`,
//! GPL-3.0-or-later); this only says how near a run comes to it, once a minute, with what the
//! fixes that count have seen. `LARP_HEAP_WATCH=off` leaves it out.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use super::holds;

/// The allocator's end: `mov [rcx], rax / mov qword [rcx+8], 0`; and the free's first
/// instruction, `lea rax, [rdx+r8-1]`. The heap's globals are those of the build with both.
const GIVEN: (usize, [u8; 11]) = (0xf_a09a, [0x48, 0x89, 0x01, 0x48, 0xc7, 0x41, 0x08, 0x00, 0x00, 0x00, 0x00]);
const FREE: (usize, [u8; 5]) = (0x4fb_0330, [0x4a, 0x8d, 0x44, 0x02, 0xff]);
/// The bitmap's address (a set bit is a free unit), its 32-bit words, the heap's units, and
/// whether the title has made it.
const BITMAP: usize = 0x760_e170;
const WORDS: usize = 0x760_e178;
const UNITS: usize = 0x760_e17c;
const MADE: usize = 0x760_e1e0;
/// More words than any such heap has: globals that say so are not the heap's.
const MOST_WORDS: u32 = 1 << 22;

const EVERY: Duration = Duration::from_millis(500);
const TOLD_EVERY: Duration = Duration::from_secs(60);

/// Units in all and those free now, once the title has made the heap.
///
/// # Safety
/// The image at `base` is the build [`watch`] compared and stays mapped.
unsafe fn units(base: usize) -> Option<[u32; 2]> {
    // SAFETY: the title's own globals inside its image, written once before `MADE` is set.
    let (made, bitmap, words, units) = unsafe {
        (
            ((base + MADE) as *const u8).read_volatile(),
            ((base + BITMAP) as *const usize).read_volatile(),
            ((base + WORDS) as *const u32).read_volatile(),
            ((base + UNITS) as *const u32).read_volatile(),
        )
    };
    if made == 0 || bitmap == 0 || words == 0 || words > MOST_WORDS {
        return None;
    }
    // SAFETY: `words` 32-bit words the title made once and never gives back; it changes their
    // bits with locked instructions, beside which an atomic read may sit.
    let bitmap = unsafe { std::slice::from_raw_parts(bitmap as *const AtomicU32, words as usize) };
    Some([units, free_in(bitmap)])
}

fn free_in(bitmap: &[AtomicU32]) -> u32 {
    bitmap.iter().map(|word| word.load(Ordering::Relaxed).count_ones()).sum()
}

/// Starts the thread that looks at the heap twice a second and says its lowest once a minute.
///
/// # Safety
/// The title's image is mapped at `base` for `size` bytes and stays mapped.
pub(super) unsafe fn watch(base: usize, size: usize) {
    let mode = std::env::var("LARP_HEAP_WATCH").unwrap_or_default();
    if ["off", "0"].iter().any(|off| mode.trim().eq_ignore_ascii_case(off)) {
        return;
    }
    // SAFETY: the caller's promise.
    if MADE >= size || !unsafe { holds(base, size, GIVEN.0, &GIVEN.1) && holds(base, size, FREE.0, &FREE.1) } {
        tracing::warn!("title patch: the constant heap is not watched: the title's bytes are not the ones expected (another build?)");
        return;
    }
    let look = move || {
        let mut lowest: Option<[u32; 2]> = None;
        let mut told = Instant::now();
        loop {
            std::thread::sleep(EVERY);
            // SAFETY: the build compared above, mapped for the rest of the process.
            if let Some(now) = unsafe { units(base) }
                && lowest.is_none_or(|[_, free]| now[1] < free)
            {
                lowest = Some(now);
            }
            if told.elapsed() < TOLD_EVERY {
                continue;
            }
            told = Instant::now();
            if let Some([units, free]) = lowest.take() {
                let [archetype_loads, archetype_waits, archetype_waited_ms, interiors_without_bounds, uploads_too_early] =
                    super::counts();
                tracing::info!(
                    free,
                    units,
                    free_percent = u64::from(free) * 100 / u64::from(units.max(1)),
                    archetype_loads,
                    archetype_waits,
                    archetype_waited_ms,
                    interiors_without_bounds,
                    uploads_too_early,
                    "constant heap: its lowest in the last minute"
                );
            }
        }
    };
    if let Err(error) = std::thread::Builder::new().name("constant heap watch".to_owned()).spawn(look) {
        tracing::warn!(%error, "title patch: the constant heap is not watched: no thread for it");
    }
}

#[cfg(test)]
#[test]
fn the_free_units_are_the_set_bits() {
    let bitmap = [0u32, u32::MAX, 0b101].map(AtomicU32::new);
    assert_eq!(free_in(&bitmap), 34);
}
