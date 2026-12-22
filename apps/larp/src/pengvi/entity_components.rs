//! Three places read a component of an entity through a pointer the title takes to be there; with
//! an entity being taken down on another thread it is null, and the title stops. Here a missing
//! component reads as what an entity without it is. From PengVIn's `entity_components`
//! (GPL-3.0-or-later).

use super::{Outcome, holds, outcome};

/// `test byte [rax+20h], 1 / sete al`: whether an entity's component is inactive.
const INACTIVE_AT: usize = 0x69_af23;
const INACTIVE: [u8; 7] = [0xf6, 0x40, 0x20, 0x01, 0x0f, 0x94, 0xc0];
/// `mov al, [rax+0E5Dh] / and al, 40h / shr al, 6`: whether a ped writhes.
const WRITHE_AT: usize = 0x44f_41a4;
const WRITHE: [u8; 11] = [0x8a, 0x80, 0x5d, 0x0e, 0x00, 0x00, 0x24, 0x40, 0xc0, 0xe8, 0x06];
/// `test r15b, r15b / lea r13, [rdi+0C4h] / cmove r12, rbx / mov rax, [r12+28h]`: the entity an
/// opacity is inherited from; the next instruction reads through RAX.
const INHERIT_AT: usize = 0x8_f25b;
const INHERIT: [u8; 19] = [
    0x45, 0x84, 0xff, 0x4c, 0x8d, 0xaf, 0xc4, 0x00, 0x00, 0x00, 0x4c, 0x0f, 0x44, 0xe3, 0x49, 0x8b, 0x44, 0x24, 0x28,
];
/// `test rsi, rsi / je ...`: the same update without an inherited opacity. It reads R13 as it was
/// before the `lea`, and R12 not at all.
const LOCAL_AT: usize = 0x8_f2cd;
const LOCAL: [u8; 9] = [0x48, 0x85, 0xf6, 0x0f, 0x84, 0xec, 0x00, 0x00, 0x00];

/// `code` behind `test rax, rax / je +read_len`, which passes over its first instruction, and a
/// `ret`: with RAX null, ZF is set and AL is zero where the rest of it goes on.
fn component_test(code: &[u8], read_len: u8) -> Vec<u8> {
    let mut stub = vec![0x48, 0x85, 0xc0, 0x74, read_len];
    stub.extend(code);
    stub.push(0xc3);
    stub
}

/// [`INHERIT`] with a way out to [`LOCAL_AT`] when the source has no component: the `lea` only
/// behind the test, as that way needs R13.
fn opacity_stub(base: usize) -> Vec<u8> {
    let (test, rest) = INHERIT.split_at(3);
    let (destination, source) = rest.split_at(7);
    let local = larp_loader::absolute_jump(base + LOCAL_AT);
    let mut code = test.to_vec();
    code.extend(source);
    code.extend([0x48, 0x85, 0xc0, 0x75, local.len() as u8]); // test rax, rax; jne over the jump
    code.extend(local);
    code.extend(destination);
    code.extend(larp_loader::absolute_jump(base + INHERIT_AT + INHERIT.len()));
    code
}

/// # Safety
/// As [`super::Fix`].
unsafe fn test_first(base: usize, size: usize, at: usize, code: &[u8], read_len: u8) -> Outcome {
    // SAFETY: the caller's promise.
    if !unsafe { holds(base, size, at, code) } {
        return Outcome::Differs;
    }
    // SAFETY: whole instructions behind a call, compared above; the stub leaves AL as they do
    // and returns behind them.
    outcome(unsafe { larp_loader::call_stub(base + at, code, &component_test(code, read_len)) })
}

/// # Safety
/// As [`super::Fix`].
pub(super) unsafe fn inactive(base: usize, size: usize) -> Outcome {
    // SAFETY: the caller's promise.
    unsafe { test_first(base, size, INACTIVE_AT, &INACTIVE, 4) }
}

/// # Safety
/// As [`super::Fix`].
pub(super) unsafe fn writhe(base: usize, size: usize) -> Outcome {
    // SAFETY: the caller's promise.
    unsafe { test_first(base, size, WRITHE_AT, &WRITHE, 6) }
}

/// # Safety
/// As [`super::Fix`].
pub(super) unsafe fn opacity(base: usize, size: usize) -> Outcome {
    // SAFETY: the caller's promise.
    if !unsafe { holds(base, size, INHERIT_AT, &INHERIT) && holds(base, size, LOCAL_AT, &LOCAL) } {
        return Outcome::Differs;
    }
    // SAFETY: whole instructions entered only at their first, compared above; the stub leaves
    // by jumps to behind them or to `LOCAL_AT`, with the registers each reads.
    outcome(unsafe { larp_loader::jump_stub(base + INHERIT_AT, &INHERIT, &opacity_stub(base)) })
}

#[cfg(test)]
mod tests {
    use super::super::page::{Access, Mapping};
    use super::*;

    fn run(code: &[u8], component: usize) -> u8 {
        let mut map = Mapping::anonymous(0x1000, Access::ReadWrite).unwrap();
        let bytes = map.as_mut_slice().unwrap();
        bytes[..3].copy_from_slice(&[0x48, 0x89, 0xc8]); // mov rax, rcx
        bytes[3..3 + code.len()].copy_from_slice(code);
        map.protect(0..0x1000, Access::ReadExecute).unwrap();
        // SAFETY: a leaf of one argument that reads the component and returns AL.
        unsafe { std::mem::transmute::<usize, extern "system" fn(usize) -> u8>(map.addr())(component) }
    }

    #[test]
    fn a_missing_component_is_inactive_and_does_not_writhe() {
        let mut component = vec![0u8; 0x1000];
        for (code, read_len, at, bit, without) in [(&INACTIVE[..], 4, 0x20, 1, 1), (&WRITHE[..], 6, 0xe5d, 0x40, 0)] {
            let stub = component_test(code, read_len);
            let mut plain = code.to_vec();
            plain.push(0xc3);
            for value in [0, 0xff, bit, !bit] {
                component[at] = value;
                let address = component.as_ptr() as usize;
                assert_eq!(run(&stub, address), run(&plain, address), "{value:#x}");
            }
            assert_eq!(run(&stub, 0), without);
        }
    }

    /// The stub between code that calls it with the registers it reads and hands back which way
    /// it left, R12 and R13.
    #[test]
    fn an_opacity_without_a_source_is_the_entitys_own() {
        const BACK: usize = 0x100;
        const HERE: usize = 0x180;
        const STUB: usize = 0x200;
        // Two images: the way back lies behind INHERIT, the way out at LOCAL.
        let mut map = Mapping::anonymous(0x1000, Access::ReadWrite).unwrap();
        let base = map.addr();
        let mut stub = opacity_stub(0);
        // Aim its two jumps at this mapping.
        let ends: Vec<usize> = (0..stub.len() - 5).filter(|&i| stub[i..].starts_with(&[0xff, 0x25, 0, 0, 0, 0])).collect();
        assert_eq!(ends.len(), 2);
        for (at, (was, to)) in ends.iter().zip([(LOCAL_AT, HERE), (INHERIT_AT + INHERIT.len(), BACK)]) {
            assert_eq!(stub[at + 6..at + 14], (was as u64).to_le_bytes());
            stub[at + 6..at + 14].copy_from_slice(&((base + to) as u64).to_le_bytes());
        }
        let bytes = map.as_mut_slice().unwrap();
        bytes[BACK..BACK + 6].copy_from_slice(&[0xb8, 1, 0, 0, 0, 0xc3]);
        bytes[HERE..HERE + 6].copy_from_slice(&[0xb8, 2, 0, 0, 0, 0xc3]);
        bytes[STUB..STUB + stub.len()].copy_from_slice(&stub);
        map.protect(0..0x1000, Access::ReadExecute).unwrap();
        let with = {
            let mut e = [0u64; 16];
            e[5] = 0x1234;
            e
        };
        let without = [0u64; 16];
        let go = |parent: &[u64; 16], own: &[u64; 16], inherits: u64| -> (u64, u64, u64) {
            let (way, r12, r13): (u64, u64, u64);
            // SAFETY: the stub reads R15, R12 or RBX and RDI, writes RAX, R12, R13 and the
            // flags, and leaves to code that returns here; RBX is saved around it, and
            // neither argument is given in it.
            unsafe {
                std::arch::asm!(
                    "push rbx",
                    "mov rbx, rcx",
                    "call rdx",
                    "pop rbx",
                    in("rcx") own.as_ptr(),
                    in("rdx") base + STUB,
                    out("rax") way,
                    in("rdi") 0x1000u64,
                    inout("r12") parent.as_ptr() as u64 => r12,
                    inout("r13") 3u64 => r13,
                    in("r15") inherits,
                );
            }
            (way, r12, r13)
        };
        let at = |e: &[u64; 16]| e.as_ptr() as u64;
        assert_eq!(go(&with, &without, 1), (1, at(&with), 0x10c4));
        assert_eq!(go(&without, &with, 0), (1, at(&with), 0x10c4));
        // No component: the way out, R13 as it came.
        assert_eq!(go(&without, &with, 1).0, 2);
        assert_eq!(go(&without, &with, 1).2, 3);
        assert_eq!(go(&with, &without, 0).2, 3);
    }
}
