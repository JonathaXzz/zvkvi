//! The title's vehicle pool keeps its blocks in a list of nodes under a lock, but the per-object
//! update (`+0xbc0380`, called at `+0x82cd41`) takes that lock four times and lets it go between:
//! another thread that frees or allocates there meanwhile leaves the update with a node that is
//! no longer what it read, and the title stops on a broken list. Here the lock is held across the
//! whole update; it is the title's recursive one, so the update's own four takes nest. From
//! PengVIn's `vehicle_pool` (GPL-3.0-or-later).

use std::sync::atomic::{AtomicUsize, Ordering};

use super::{Outcome, holds, outcome};

/// The nodes' lock, a `sysCriticalSectionToken` in the image.
const LOCK_NODES: usize = 0x076b_8e70;
/// The title's acquire, `(lock in rcx)`, by its entry (`push r15..rbx / sub rsp, 28h`), which
/// [`super::spin_fixes`] leaves as it is.
const ACQUIRE: usize = 0x0000_4b40;
const ACQUIRE_HEAD: [u8; 12] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28];
/// The per-object update (`(object in rcx, size in edx, object + 0x50 in r8) -> rax`; its caller
/// passes nothing on the stack and tests `rax`) and its one call.
const UPDATE: usize = 0x00bc_0380;
const UPDATE_CALL: usize = 0x0082_cd41;
/// The title's release, `(lock in rcx)`: `mov rax, [rcx]; dec dword [rcx+10h]` (the recursion
/// count) at its start.
const RELEASE: usize = 0x04d9_dab0;
const RELEASE_HEAD: [u8; 6] = [0x48, 0x8b, 0x01, 0xff, 0x49, 0x10];

/// The acquire, the update, the release and the lock, absolute.
static AT: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

fn call_bytes(at: usize, to: usize) -> [u8; 5] {
    let rel = (to as i64 - (at as i64 + 5)) as i32;
    let mut b = [0xE8; 5];
    b[1..].copy_from_slice(&rel.to_le_bytes());
    b
}

/// # Safety
/// As [`super::Fix`].
pub(super) unsafe fn install(base: usize, size: usize) -> Outcome {
    let call = call_bytes(UPDATE_CALL, UPDATE);
    // SAFETY: the caller's promise.
    if LOCK_NODES + 0x20 > size
        || !unsafe {
            holds(base, size, UPDATE_CALL, &call)
                && holds(base, size, RELEASE, &RELEASE_HEAD)
                && holds(base, size, ACQUIRE, &ACQUIRE_HEAD)
        }
    {
        return Outcome::Differs;
    }
    for (to, rva) in AT.iter().zip([ACQUIRE, UPDATE, RELEASE, LOCK_NODES]) {
        to.store(base + rva, Ordering::Relaxed);
    }
    // SAFETY: the update's one call, compared above; `update` takes its register arguments,
    // passes them on and gives back its `rax`.
    outcome(unsafe { larp_loader::call_site(base + UPDATE_CALL, &call, update as *const () as usize) })
}

extern "system" fn update(object: usize, size: usize, part: usize, r9: usize) -> usize {
    let [acquire, original, release, lock] = AT.each_ref().map(|at| at.load(Ordering::Relaxed));
    // SAFETY: the title's acquire and release, `(lock in rcx)`, and the update as [`UPDATE`]
    // says (`r9` passed on as it came).
    let (acquire, original, release) = unsafe {
        (
            std::mem::transmute::<usize, extern "system" fn(usize)>(acquire),
            std::mem::transmute::<usize, extern "system" fn(usize, usize, usize, usize) -> usize>(original),
            std::mem::transmute::<usize, extern "system" fn(usize)>(release),
        )
    };
    acquire(lock);
    let result = original(object, size, part, r9);
    release(lock);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static SEEN: Mutex<Vec<[usize; 5]>> = Mutex::new(Vec::new());

    extern "system" fn acquire(lock: usize) {
        SEEN.lock().unwrap().push([1, lock, 0, 0, 0]);
    }
    extern "system" fn release(lock: usize) {
        SEEN.lock().unwrap().push([3, lock, 0, 0, 0]);
    }
    extern "system" fn original(object: usize, size: usize, part: usize, r9: usize) -> usize {
        SEEN.lock().unwrap().push([2, object, size, part, r9]);
        object + size
    }

    #[test]
    fn the_update_runs_under_the_nodes_lock_and_its_result_comes_back() {
        for (to, at) in AT.iter().zip([acquire as *const () as usize, original as *const () as usize, release as *const () as usize, 77]) {
            to.store(at, Ordering::Relaxed);
        }
        assert_eq!(update(1000, 24, 1080, 5), 1024);
        assert_eq!(*SEEN.lock().unwrap(), [[1, 77, 0, 0, 0], [2, 1000, 24, 1080, 5], [3, 77, 0, 0, 0]]);
        assert_eq!(call_bytes(UPDATE_CALL, UPDATE), [0xe8, 0x3a, 0x36, 0x39, 0x00]);
    }
}
