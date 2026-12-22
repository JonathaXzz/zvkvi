//! A job worker that found nothing looks at the linked queue, marks itself idle, looks at its own
//! queue once more and sleeps. A job put on the linked queue between the first look and the mark
//! finds no idle worker to wake, and waits until something else wakes one. Here the worker marks
//! itself idle first and then looks at both. From PengVIn's `job_workers` (GPL-3.0-or-later).

use super::{Outcome, holds, outcome};

const AT: usize = 0x221_c381;
/// ```text
/// mov rcx, [rdi+30h] / test rcx, rcx / je own / call pop / test rax, rax / jne took
/// own:  xor eax, eax / xchg [rsi+10h], eax            ; idle
///       mov rcx, rdi / call pop / test rax, rax / je sleep
///       mov rbx, rax / mov dword [rsi+10h], 1         ; busy again, with the job
/// ```
const BEFORE_SLEEP: [u8; 51] = [
    0x48, 0x8b, 0x4f, 0x30, 0x48, 0x85, 0xc9, 0x74, 0x0e, 0xe8, 0x61, 0x16, 0xb8, 0x02, 0x48, 0x85, 0xc0, 0x0f, 0x85,
    0xd2, 0xfe, 0xff, 0xff, 0x31, 0xc0, 0x87, 0x46, 0x10, 0x48, 0x89, 0xf9, 0xe8, 0x4b, 0x16, 0xb8, 0x02, 0x48, 0x85,
    0xc0, 0x74, 0x0f, 0x48, 0x89, 0xc3, 0xc7, 0x46, 0x10, 0x01, 0x00, 0x00, 0x00,
];
/// The mark, then the look at the linked queue: a job of it goes on as one of the own queue does,
/// through `mov rbx, rax` and the mark's undoing.
const IDLE_BEFORE_BOTH_POLLS: [u8; 28] = [
    0x31, 0xc0, 0x87, 0x46, 0x10, 0x48, 0x8b, 0x4f, 0x30, 0x48, 0x85, 0xc9, 0x74, 0x0e, 0xe8, 0x5c, 0x16, 0xb8, 0x02,
    0x48, 0x85, 0xc0, 0x0f, 0x85, 0x0d, 0x00, 0x00, 0x00,
];

/// # Safety
/// As [`super::Fix`].
pub(super) unsafe fn install(base: usize, size: usize) -> Outcome {
    // SAFETY: the caller's promise.
    if !unsafe { holds(base, size, AT, &BEFORE_SLEEP) } {
        return Outcome::Differs;
    }
    // SAFETY: whole instructions for whole instructions, compared above and entered only at
    // their first (the block's own branches are among them).
    outcome(unsafe { larp_loader::patch(base + AT, &BEFORE_SLEEP[..28], &IDLE_BEFORE_BOTH_POLLS) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic};

    fn decode(bytes: &[u8]) -> Vec<Instruction> {
        Decoder::with_ip(64, bytes, AT as u64, DecoderOptions::NONE).into_iter().collect()
    }

    #[test]
    fn the_mark_comes_before_both_looks_and_a_found_job_undoes_it() {
        let mut patched = BEFORE_SLEEP;
        patched[..28].copy_from_slice(&IDLE_BEFORE_BOTH_POLLS);
        let (old, new) = (decode(&BEFORE_SLEEP), decode(&patched));
        assert!(old.iter().chain(&new).all(|i| !i.is_invalid()));
        let calls = |code: &[Instruction]| -> Vec<u64> {
            code.iter().filter(|i| i.mnemonic() == Mnemonic::Call).map(|i| i.near_branch_target()).collect()
        };
        assert_eq!(calls(&old), [0x4d9_d9f0; 2]);
        assert_eq!(calls(&new), [0x4d9_d9f0; 2]);
        let at = |code: &[Instruction], m| code.iter().position(|i| i.mnemonic() == m).unwrap();
        assert!(at(&old, Mnemonic::Xchg) > at(&old, Mnemonic::Call));
        assert!(at(&new, Mnemonic::Xchg) < at(&new, Mnemonic::Call));
        // An empty linked queue goes on to the own queue's look; a job of the linked one to
        // `mov rbx, rax`, which the mark's undoing follows.
        let empty = new.iter().find(|i| i.mnemonic() == Mnemonic::Je).unwrap();
        assert_eq!(empty.near_branch_target(), AT as u64 + 28);
        let took = new.iter().find(|i| i.mnemonic() == Mnemonic::Jne).unwrap().near_branch_target();
        let then = new.iter().position(|i| i.ip() == took).unwrap();
        assert_eq!((new[then].mnemonic(), new[then].op0_register()), (Mnemonic::Mov, iced_x86::Register::RBX));
        assert_eq!((new[then + 1].mnemonic(), new[then + 1].immediate32()), (Mnemonic::Mov, 1));
    }
}
