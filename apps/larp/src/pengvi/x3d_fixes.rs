//! Four places where the title stops at a break, or reads through a null pointer, on a PC whose
//! threads run otherwise than the console's. From PengVIn's `x3d_fixes`, which has them from
//! `mythical-larp` and `VIne-xmem` (GPL-3.0-or-later).
//!
//! 1. [`job_contexts`]: the pool of frame job contexts has three entries on the console; with
//!    more workers than that in frame jobs at once, the taker finds none and stops
//!    (`+0x8f67e7`). It gets sixteen.
//! 2. [`fw_pool_guard`]: eight workers go through the archetypes' load at once and race on its
//!    pools; one at a time goes through.
//! 3. [`interior_pool_aabb`]: a scan of the interiors reads the bounds of a slot whose pointer
//!    is not set yet; such a slot is passed over.
//! 4. [`global_cbuf_upload`]: the loading screen's drawing can ask for constants from a ring
//!    that another start-up job has not made yet; that upload is passed over, as the title's own
//!    way out for unchanged constants does.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::{Outcome, holds, outcome};

pub(super) mod job_contexts {
    use super::*;

    /// The pool's name in the title's table of pool sizes.
    const HASH: u32 = 0x2B86_8553;
    /// Entries at least (each is 38,496 bytes).
    const MIN: u32 = 16;
    /// `pool_size(table, buckets, hash, default) -> u32`, a leaf.
    const AT: usize = 0x50C_EF40;
    /// `test edx, edx / je +2Ah / mov r10d, edx`.
    const ENTRY: [u8; 7] = [0x85, 0xD2, 0x74, 0x2A, 0x41, 0x89, 0xD2];

    /// An entry of the title's table: chains by `hash % buckets`.
    #[repr(C)]
    struct PoolSize {
        hash: u32,
        size: i32,
        next: *const PoolSize,
    }

    extern "system" fn pool_size(table: *const *const PoolSize, buckets: u32, hash: u32, default: u32) -> u32 {
        let mut size = default;
        if buckets != 0 && !table.is_null() {
            // SAFETY: the title's table of `buckets` chains, walked as its own leaf does.
            unsafe {
                let mut entry = *table.add((hash % buckets) as usize);
                while !entry.is_null() {
                    if (*entry).hash == hash {
                        if (*entry).size != -1 {
                            size = (*entry).size as u32;
                        }
                        break;
                    }
                    entry = (*entry).next;
                }
            }
        }
        if hash == HASH { size.max(MIN) } else { size }
    }

    /// # Safety
    /// As [`super::super::Fix`].
    pub(in super::super) unsafe fn install(base: usize, size: usize) -> Outcome {
        // SAFETY: the caller's promise.
        if !unsafe { holds(base, size, AT, &ENTRY) } {
            return Outcome::Differs;
        }
        // SAFETY: the leaf's first bytes, compared above; `pool_size` has its signature and
        // does what it does.
        outcome(unsafe { larp_loader::replace(base + AT, &ENTRY, pool_size as *const () as usize) })
    }

    #[cfg(test)]
    #[test]
    fn only_the_job_contexts_get_more() {
        let leaf = PoolSize { hash: HASH, size: 3, next: std::ptr::null() };
        let other = PoolSize { hash: 0x1234_5678, size: 3, next: &leaf };
        let unset = PoolSize { hash: 9, size: -1, next: &other };
        let table = [&raw const unset];
        assert_eq!(pool_size(table.as_ptr(), 1, HASH, 1), MIN);
        assert_eq!(pool_size(table.as_ptr(), 1, 0x1234_5678, 1), 3);
        assert_eq!(pool_size(table.as_ptr(), 1, 9, 5), 5);
        assert_eq!(pool_size(table.as_ptr(), 1, 10, 7), 7);
        assert_eq!(pool_size(std::ptr::null(), 0, HASH, 40), 40);
        assert_eq!(pool_size(std::ptr::null(), 0, HASH, 3), MIN);
    }
}

pub(super) mod fw_pool_guard {
    use std::cell::Cell;
    use std::sync::{Mutex, TryLockError};

    use super::*;

    /// The load's worker, `(slot in ecx)`.
    const AT: usize = 0x524_7960;
    /// `push r15..rbx` (eight registers) / `sub rsp, 48h`.
    const ENTRY: [u8; 16] =
        [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x48];

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    static TURN: Mutex<()> = Mutex::new(());
    static CALLS: AtomicU64 = AtomicU64::new(0);
    static WAITS: AtomicU64 = AtomicU64::new(0);
    static WAITED_NS: AtomicU64 = AtomicU64::new(0);
    thread_local! {
        /// Whether this thread has the turn: a load that calls another goes through.
        static MINE: Cell<bool> = const { Cell::new(false) };
    }

    /// Calls, those that waited for another thread's, and how long they did in all, in
    /// microseconds.
    pub(in super::super) fn stats() -> [u64; 3] {
        [CALLS.load(Ordering::Relaxed), WAITS.load(Ordering::Relaxed), WAITED_NS.load(Ordering::Relaxed) / 1000]
    }

    /// `work`, by one thread at a time; inside itself on the same thread at once.
    pub(super) fn in_turn(work: impl FnOnce()) {
        CALLS.fetch_add(1, Ordering::Relaxed);
        if MINE.get() {
            return work();
        }
        let _turn = match TURN.try_lock() {
            Ok(turn) => turn,
            Err(TryLockError::Poisoned(turn)) => turn.into_inner(),
            Err(TryLockError::WouldBlock) => {
                WAITS.fetch_add(1, Ordering::Relaxed);
                let from = std::time::Instant::now();
                let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
                WAITED_NS.fetch_add(from.elapsed().as_nanos() as u64, Ordering::Relaxed);
                turn
            }
        };
        MINE.set(true);
        work();
        MINE.set(false);
    }

    extern "system" fn worker(slot: u32) {
        // SAFETY: `detour` stored the function as it was before the first call could come here.
        let original = unsafe { std::mem::transmute::<usize, extern "system" fn(u32)>(ORIGINAL.load(Ordering::Acquire)) };
        in_turn(|| original(slot));
    }

    /// # Safety
    /// As [`super::super::Fix`].
    pub(in super::super) unsafe fn install(base: usize, size: usize) -> Outcome {
        // SAFETY: the caller's promise.
        if !unsafe { holds(base, size, AT, &ENTRY) } {
            return Outcome::Differs;
        }
        // SAFETY: the compared prologue, whole instructions without an address of their own;
        // `worker` has the function's signature.
        outcome(unsafe { larp_loader::detour(base + AT, &ENTRY, &[], worker as *const () as usize, &ORIGINAL) })
    }

    #[cfg(test)]
    #[test]
    fn one_thread_at_a_time_and_the_same_one_again() {
        use std::sync::atomic::AtomicUsize;
        static INSIDE: AtomicUsize = AtomicUsize::new(0);
        static DONE: AtomicUsize = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for _ in 0..200 {
                        in_turn(|| {
                            assert_eq!(INSIDE.fetch_add(1, Ordering::SeqCst), 0);
                            in_turn(|| {
                                DONE.fetch_add(1, Ordering::SeqCst);
                            });
                            std::hint::spin_loop();
                            assert_eq!(INSIDE.fetch_sub(1, Ordering::SeqCst), 1);
                        });
                    }
                });
            }
        });
        assert_eq!(DONE.load(Ordering::SeqCst), 1600);
        assert!(!MINE.get());
        assert!(stats()[0] >= 3200);
    }
}

pub(super) mod interior_pool_aabb {
    use super::*;

    const CALL_AT: usize = 0x50E_7329;
    const CALL: [u8; 5] = [0xE8, 0xE2, 0x02, 0x00, 0x00];
    /// ```text
    /// mov rcx, [rbx+r13+188h] / call bounds / vmovaps xmm1, [rax] / vmovaps xmm2, [rax+10h]
    /// vcmpleps xmm0, xmm1, xmm2 / vmovmskps eax, xmm0 / not al / test al, 7 / jne next
    /// ```
    const AROUND_AT: usize = 0x50E_7321;
    const AROUND: [u8; 41] = [
        0x4A, 0x8B, 0x8C, 0x2B, 0x88, 0x01, 0x00, 0x00, 0xE8, 0xE2, 0x02, 0x00, 0x00, 0xC5, 0xF8, 0x28, 0x08, 0xC5, 0xF8,
        0x28, 0x50, 0x10, 0xC5, 0xF0, 0xC2, 0xC2, 0x02, 0xC5, 0xF8, 0x50, 0xC0, 0xF6, 0xD0, 0xA8, 0x07, 0x0F, 0x85, 0x9C,
        0x00, 0x00, 0x00,
    ];
    /// The function called: `lea rax, [rcx+70h] / ret`.
    const BOUNDS_AT: usize = 0x50E_7610;
    const BOUNDS: [u8; 5] = [0x48, 0x8D, 0x41, 0x70, 0xC3];

    /// Bounds that hold nothing: each lower one above its upper one, which the test behind the
    /// call passes over.
    #[repr(C, align(16))]
    struct Bounds([[f32; 4]; 2]);
    static NONE: Bounds = Bounds([[1.0, 1.0, 1.0, 0.0], [-1.0, -1.0, -1.0, 0.0]]);

    static SKIPPED: AtomicU64 = AtomicU64::new(0);

    /// Slots passed over since the start.
    pub(in super::super) fn skipped() -> u64 {
        SKIPPED.load(Ordering::Relaxed)
    }

    extern "system" fn bounds(interior: usize) -> usize {
        if interior != 0 {
            return interior + 0x70;
        }
        SKIPPED.fetch_add(1, Ordering::Relaxed);
        (&raw const NONE) as usize
    }

    /// # Safety
    /// As [`super::super::Fix`].
    pub(in super::super) unsafe fn install(base: usize, size: usize) -> Outcome {
        // SAFETY: the caller's promise.
        if !unsafe { holds(base, size, AROUND_AT, &AROUND) && holds(base, size, BOUNDS_AT, &BOUNDS) } {
            return Outcome::Differs;
        }
        // SAFETY: a direct call, compared above, to a function `bounds` stands in for.
        outcome(unsafe { larp_loader::call_site(base + CALL_AT, &CALL, bounds as *const () as usize) })
    }

    #[cfg(test)]
    #[test]
    fn a_slot_without_bounds_holds_nothing() {
        assert_eq!(AROUND[CALL_AT - AROUND_AT..][..5], CALL);
        let to = i32::from_le_bytes(CALL[1..].try_into().unwrap());
        assert_eq!((CALL_AT + 5).wrapping_add_signed(to as isize), BOUNDS_AT);
        assert_eq!(bounds(0x1234_5000), 0x1234_5070);
        let before = skipped();
        let none = bounds(0);
        assert_eq!((none % 16, skipped()), (0, before + 1));
        // SAFETY: the static bounds.
        let Bounds([low, high]) = unsafe { &*(none as *const Bounds) };
        assert!((0..3).all(|i| low[i] > high[i]));
    }
}

pub(super) mod global_cbuf_upload {
    use std::sync::atomic::{AtomicBool, fence};

    use super::*;

    /// `global_cbuf_upload(ctx, table, buffer)`.
    const AT: usize = 0x4E3_10F0;
    /// `push r14 / push rsi / push rdi / push rbp / push rbx / sub rsp, 70h`.
    const ENTRY: [u8; 10] = [0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x70];
    /// The ring's memory, and its state word, which its maker writes first.
    const RING: usize = 0x77A_E318;
    const RING_STATE: usize = 0x77A_E348;

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    static RING_AT: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
    static READY: AtomicBool = AtomicBool::new(false);
    static SKIPPED: AtomicU64 = AtomicU64::new(0);

    /// Uploads passed over since the start.
    pub(in super::super) fn skipped() -> u64 {
        SKIPPED.load(Ordering::Relaxed)
    }

    /// Whether an upload takes its memory from the ring: from a table, into no buffer of its own.
    fn from_ring(table: u64, buffer: u64) -> bool {
        table != 0 && buffer == 0
    }

    extern "system" fn upload(ctx: u64, table: u64, buffer: u64) -> u64 {
        // SAFETY: `detour` stored the function as it was before the first call could come here.
        let original =
            unsafe { std::mem::transmute::<usize, extern "system" fn(u64, u64, u64) -> u64>(ORIGINAL.load(Ordering::Acquire)) };
        if !from_ring(table, buffer) || READY.load(Ordering::Acquire) {
            return original(ctx, table, buffer);
        }
        let [ring, state] = RING_AT.each_ref().map(|at| at.load(Ordering::Relaxed) as *const u64);
        // SAFETY: two words of the mapped image (inside it, checked at `install`). The state is
        // written before the memory's address, so once that is there both are.
        let made = unsafe {
            let ring = ring.read_volatile();
            fence(Ordering::Acquire);
            ring != 0 && state.read_volatile() != 0
        };
        if !made {
            SKIPPED.fetch_add(1, Ordering::Relaxed);
            return 0;
        }
        READY.store(true, Ordering::Release);
        original(ctx, table, buffer)
    }

    /// # Safety
    /// As [`super::super::Fix`].
    pub(in super::super) unsafe fn install(base: usize, size: usize) -> Outcome {
        // SAFETY: the caller's promise.
        if RING_STATE + 8 > size || !unsafe { holds(base, size, AT, &ENTRY) } {
            return Outcome::Differs;
        }
        RING_AT[0].store(base + RING, Ordering::Relaxed);
        RING_AT[1].store(base + RING_STATE, Ordering::Relaxed);
        // SAFETY: the compared prologue, whole instructions without an address of their own;
        // `upload` has the function's signature.
        outcome(unsafe { larp_loader::detour(base + AT, &ENTRY, &[], upload as *const () as usize, &ORIGINAL) })
    }

    #[cfg(test)]
    #[test]
    fn only_an_upload_from_a_ring_not_made_is_passed_over() {
        extern "system" fn original(ctx: u64, table: u64, buffer: u64) -> u64 {
            ctx + table + buffer
        }
        static WORDS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
        ORIGINAL.store(original as *const () as usize, Ordering::Release);
        for (at, word) in RING_AT.iter().zip(&WORDS) {
            at.store(word.as_ptr() as usize, Ordering::Relaxed);
        }
        assert_eq!(upload(1, 0, 0), 1);
        assert_eq!(upload(1, 2, 4), 7);
        assert_eq!((upload(1, 2, 0), skipped()), (0, 1));
        WORDS[1].store(5, Ordering::Relaxed);
        assert_eq!((upload(1, 2, 0), skipped()), (0, 2));
        WORDS[0].store(9, Ordering::Relaxed);
        assert_eq!((upload(1, 2, 0), skipped()), (3, 2));
        assert!(READY.load(Ordering::Relaxed));
    }
}
