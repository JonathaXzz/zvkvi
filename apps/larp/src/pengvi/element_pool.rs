//! A take from one of the title's element pools that comes back empty instead of stopping the
//! title. From larp-more-better's `poolfull` (GPL-3.0-or-later).
//!
//! The take (`+0xc3_2580`) pops the pool's free list. With no element free, or no memory made for
//! the pool, it stops at a break (`+0xc3_2642`). It has another way out, for a key it is not
//! given, which returns none (`+0xc3_263b`), and what comes of all four calls of it (`+0x66_5418`,
//! `+0x66_55f4`, `+0x1bd_8ccd`, `+0x549_d228`) is tested for none before it is used. So the break
//! becomes a jump to that way out. No instruction jumps to the two bytes behind the break.

use super::{Outcome, rewrite};

/// `xor edi, edi / jmp +0A6h / int3 / xor edi, edi`.
const AT: usize = 0xc3_263b;
const STOPS: [u8; 10] = [0x31, 0xff, 0xe9, 0xa6, 0x00, 0x00, 0x00, 0xcc, 0x31, 0xff];
/// The break a jump back to the first of them.
const GIVES_NONE: [u8; 10] = [0x31, 0xff, 0xe9, 0xa6, 0x00, 0x00, 0x00, 0xeb, 0xf7, 0xcc];

/// # Safety
/// As [`super::Fix`].
pub(super) unsafe fn install(base: usize, size: usize) -> Outcome {
    // SAFETY: the caller's promise; the bytes stand for the old ones whole (above).
    unsafe { rewrite(base, size, AT, &STOPS, &GIVES_NONE) }
}

#[cfg(test)]
#[test]
fn the_break_jumps_to_the_way_out_that_returns_none() {
    let brk = STOPS.iter().position(|&b| b == 0xcc).unwrap();
    assert_eq!(AT + brk, 0xc3_2642);
    assert_eq!(STOPS[..brk], GIVES_NONE[..brk]);
    assert_eq!(GIVES_NONE[brk], 0xeb);
    assert_eq!((brk + 2).wrapping_add_signed(isize::from(GIVES_NONE[brk + 1] as i8)), 0);
}
