//! The console's DirectStorage (`XCRDAPI.dll`): a factory that opens files
//! and creates request queues and status arrays the title polls. Its
//! interfaces have grown since 2020 (new interface ids, new slots); the
//! slots here are the ones the title calls, read from its call
//! sites. Slots nobody has needed yet log their offset.
//!
//! Submitted requests of every queue run on one pool of workers, as the
//! console's hardware runs them: in parallel, started in queue order,
//! queues served by weighted round robin over their priorities (about 10x
//! per level, counted in bytes), with at most the staging buffer's worth of
//! compressed source in flight. Each request reads its source (a file or
//! memory), inflates zlib data and/or unpacks BCPack data, and writes the
//! destination, an address (a request whose destination is physical pages
//! fails, [`execute`]). Completion is what stays
//! in order: a status entry is written once every request enqueued before
//! it on its queue has finished, with the first failure (in queue order)
//! since the previous status entry, or success.
//!
//! A BCPack request from a file is served from the decoded-result store
//! when it holds the same request's bytes, and its decoded bytes are kept
//! there when not ([`store`]); every other request is decoded.
//! Diagnostics builds count the requests and their time ([`stats`]).
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::{CStr, c_char, c_void};
use std::os::windows::fs::FileExt;
use std::os::windows::io::FromRawHandle;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};

use larp_formats::bcpack::{self, Tables};
use larp_gpu::mips::Destination;

mod direct;
mod retry;
mod stats;
mod store;

use stats::{Phase, Served, Stamp};

use super::xasync::{E_INVALIDARG, E_NOTIMPL, E_PENDING};
use super::xgameruntime::{Guid, HRESULT, Methods, Object, S_OK, add_ref, missing, put};
use crate::{HleModule, hle_export};

/// The factory interface the title asks for.
const FACTORY: Guid = Guid::new(
    0x6295_9d11,
    0xd45f,
    0x4884,
    [0xa0, 0xa3, 0xf7, 0x86, 0x2e, 0xa2, 0x43, 0xae],
);
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_HANDLE_EOF)`: the source ends early.
const END_OF_FILE: HRESULT = 0x8007_0026_u32 as i32;
/// `HRESULT_FROM_WIN32(ERROR_INVALID_DATA)`: a bad compressed stream.
const INVALID_DATA: HRESULT = 0x8007_000D_u32 as i32;

type Out = *mut *mut c_void;

static FACTORY_OBJECT: Object = Object::new("dstorage factory", &FACTORY_VTABLE);

pub extern "system" fn DStorageGetFactory(iid: *const Guid, out: Out) -> HRESULT {
    // SAFETY: the title passes a GUID (null tolerated).
    match unsafe { iid.as_ref() } {
        Some(&iid) if iid == FACTORY => {
            put(out, std::ptr::from_ref(&FACTORY_OBJECT).cast_mut().cast())
        }
        iid => {
            tracing::warn!(iid = ?iid.map(Guid::to_string), "DStorageGetFactory: unknown interface");
            E_NOINTERFACE
        }
    }
}

/// One of our objects with state: the runtime's object header (method
/// table first), a reference count, then `T`.
#[repr(C)]
struct Instance<T> {
    base: Object,
    refs: AtomicU32,
    state: T,
}

impl<T> Instance<T> {
    fn create(base: Object, state: T) -> *mut c_void {
        Box::into_raw(Box::new(Instance {
            base,
            refs: AtomicU32::new(1),
            state,
        }))
        .cast()
    }
}

extern "system" fn add_ref_instance<T>(this: *const Instance<T>) -> u32 {
    // SAFETY: an instance we created and the title still holds.
    unsafe { &*this }.refs.fetch_add(1, Ordering::Relaxed) + 1
}

extern "system" fn release<T>(this: *mut Instance<T>) -> u32 {
    // SAFETY: as above.
    let left = unsafe { &*this }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        // SAFETY: the last reference; created by `Instance::create`.
        drop(unsafe { Box::from_raw(this) });
    }
    left
}

fn iid_text(iid: *const Guid) -> String {
    // SAFETY: the title passes a GUID (null tolerated).
    unsafe { iid.as_ref() }.map_or_else(|| "null".into(), Guid::to_string)
}

/// `HRESULT_FROM_WIN32` of a host error.
fn from_win32(error: &std::io::Error) -> HRESULT {
    error
        .raw_os_error()
        .map_or(E_INVALIDARG, |e| (0x8007_0000 | (e as u32 & 0xffff)) as i32)
}

// The factory.

type Factory = *const Object;

/// Opens `path` for reading; the file object owns the handle.
extern "system" fn open_file(_: Factory, path: *const u16, iid: *const Guid, out: Out) -> HRESULT {
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_SHARE_READ: u32 = 1;
    const OPEN_EXISTING: u32 = 3;
    if path.is_null() {
        return E_INVALIDARG;
    }
    // Goes through `files`, so paths on our virtual drives work too.
    let handle = super::files::CreateFileW(
        path,
        GENERIC_READ,
        FILE_SHARE_READ,
        std::ptr::null(),
        OPEN_EXISTING,
        0,
        std::ptr::null_mut(),
    );
    // SAFETY: the title passes a NUL-terminated path.
    let name = unsafe {
        let len = (0..).take_while(|&i| *path.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(path, len))
    };
    if handle as isize == -1 {
        let error = std::io::Error::last_os_error();
        tracing::warn!(path = name, %error, "dstorage: opening a file failed");
        return from_win32(&error);
    }
    tracing::debug!(path = name, iid = iid_text(iid), "dstorage: file opened");
    // SAFETY: a handle we just opened and nobody else owns.
    let file = unsafe { std::fs::File::from_raw_handle(handle) };
    let id = store::FileId::of(&name, &file);
    let file = Instance::create(Object::new("dstorage file", &FILE_VTABLE), File::new(file, id));
    put(out, file)
}

/// `(capacity, name, iid, out)`.
extern "system" fn create_status_array(
    _: Factory,
    capacity: u32,
    name: *const c_char,
    iid: *const Guid,
    out: Out,
) -> HRESULT {
    tracing::debug!(
        capacity,
        name = text(name),
        iid = iid_text(iid),
        "dstorage: status array"
    );
    let array = Instance::create(
        Object::new("dstorage status array", &STATUS_VTABLE),
        StatusArray::new(capacity as usize, barrier_prio_on()),
    );
    put(out, array)
}

/// The queue's description: as in 2020 (source type, capacity, priority,
/// name), plus a field the title sets to 1.
#[repr(C)]
struct QueueDesc {
    source_type: u64,
    capacity: u16,
    priority: i8,
    name: *const c_char,
    unknown: u64,
}

extern "system" fn create_queue(
    _: Factory,
    desc: *const QueueDesc,
    iid: *const Guid,
    out: Out,
) -> HRESULT {
    // SAFETY: the title passes its description (null tolerated).
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        return E_INVALIDARG;
    };
    let name = text(desc.name);
    tracing::debug!(
        source = desc.source_type,
        capacity = desc.capacity,
        priority = desc.priority,
        name,
        unknown = desc.unknown,
        iid = iid_text(iid),
        "dstorage: queue"
    );
    let Some(scheduler) = scheduler() else {
        return E_OUTOFMEMORY;
    };
    let mut lanes = scheduler.lock();
    let id = lanes.next_id;
    lanes.next_id += 1;
    let lane = Lane::new(desc.priority, desc.capacity);
    lanes.lanes.insert(id, lane);
    drop(lanes);
    put(
        out,
        Instance::create(Object::new("dstorage queue", &QUEUE_VTABLE), Queue { id }),
    )
}

fn staging_override() -> Option<u64> {
    static OVERRIDE: OnceLock<Option<u64>> = OnceLock::new();
    *OVERRIDE.get_or_init(|| {
        std::env::var("LARP_DSTORAGE_STAGING_MB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(|mb| mb.clamp(16, 1024) << 20)
    })
}

/// Machine-adaptive staging floor (bytes) so area-load decode bursts are not
/// throttled to the console's 32 MiB limit on PCs with sufficient RAM.
///
/// ZvkVI: 128 MiB from 14 GiB on (16 GB PCs report 15). The console's
/// 32 MiB throttled area loads (cars and buildings arriving late while
/// driving): it bounds the compressed source in flight, not the decoded
/// bytes, so doubling it costs at most 64 MiB of RAM at the peak.
fn staging_floor(ram_gib: Option<u64>) -> u64 {
    match ram_gib {
        Some(gb) if gb >= 14 => 128 << 20,
        Some(gb) if gb >= 10 => 64 << 20,
        Some(_) => STAGING,
        None => 64 << 20,
    }
}

/// The title asks for 32 MiB and stops if this fails.
extern "system" fn set_staging_buffer_size(_: Factory, size: u32) -> HRESULT {
    let floor = staging_floor(total_ram_gib());
    let effective = staging_override().unwrap_or_else(|| u64::from(size).max(floor));
    tracing::debug!(requested = size, effective, "dstorage: staging buffer size");
    if let Some(scheduler) = scheduler() {
        scheduler.lock().staging = effective;
    }
    S_OK
}

fn text(name: *const c_char) -> String {
    if name.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated name from the title.
    unsafe { CStr::from_ptr(name) }
        .to_string_lossy()
        .into_owned()
}

static FACTORY_VTABLE: Methods<16> = Methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),            // 0x18 (2020: queue creation)
    open_file as *const (),               // 0x20
    create_status_array as *const (),     // 0x28
    missing::<6> as *const (),            // 0x30 (2020: CPU affinity)
    missing::<7> as *const (),            // 0x38 (2020: debug flags)
    set_staging_buffer_size as *const (), // 0x40
    missing::<9> as *const (),
    create_queue as *const (), // 0x50
    missing::<11> as *const (),
    missing::<12> as *const (),
    missing::<13> as *const (),
    missing::<14> as *const (),
    missing::<15> as *const (),
]);

// Files.

struct File {
    file: std::fs::File,
    /// Per-worker reopened handles so concurrent `seek_read` calls don't
    /// serialize on Windows' kernel `FILE_OBJECT` lock (#3951, ~4x faster).
    readers: Mutex<Vec<Reader>>,
    no_readers: AtomicBool,
    /// Its file system refused an unbuffered read ([`direct::refused`]).
    buffered: AtomicBool,
    /// What the decoded-result store knows it by (`None`: its size and
    /// time could not be read; nothing of it is stored).
    id: Option<store::FileId>,
}

/// One worker's handle on a title file, and whether it is read past the file
/// cache ([`direct`]).
struct Reader {
    file: std::fs::File,
    direct: bool,
}

impl Reader {
    fn seek_read(&self, out: &mut [u8], offset: u64) -> std::io::Result<usize> {
        if self.direct { direct::seek_read(&self.file, out, offset) } else { self.file.seek_read(out, offset) }
    }
}

impl File {
    fn new(file: std::fs::File, id: Option<store::FileId>) -> Self {
        Self {
            file,
            readers: Mutex::new(Vec::new()),
            no_readers: AtomicBool::new(false),
            buffered: AtomicBool::new(false),
            id,
        }
    }

    fn reader(&self) -> Option<Reader> {
        let direct = direct::wanted() && !self.buffered.load(Ordering::Relaxed);
        {
            let mut readers = self.readers.lock().unwrap_or_else(|e| e.into_inner());
            while let Some(reader) = readers.pop() {
                // (One from before the file system refused them is dropped.)
                if reader.direct == direct {
                    return Some(reader);
                }
            }
        }
        if self.no_readers.load(Ordering::Relaxed) {
            return None;
        }
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_NO_BUFFERING, FILE_SHARE_READ, ReOpenFile};
        const GENERIC_READ: u32 = 0x8000_0000;
        let flags = if direct { FILE_FLAG_NO_BUFFERING } else { 0 };
        // SAFETY: `self.file` is an open handle; the reopened handle is owned by us.
        let handle = unsafe { ReOpenFile(self.file.as_raw_handle(), GENERIC_READ, FILE_SHARE_READ, flags) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            if !self.no_readers.swap(true, Ordering::Relaxed) {
                tracing::debug!(error = %std::io::Error::last_os_error(), "dstorage: ReOpenFile failed; using shared handle");
            }
            return None;
        }
        // SAFETY: freshly opened handle owned exclusively by this `File`.
        Some(Reader { file: unsafe { std::fs::File::from_raw_handle(handle) }, direct })
    }
}

static FILE_VTABLE: Methods<8> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<File> as *const (),
    release::<File> as *const (),
    missing::<3> as *const (),
    missing::<4> as *const (),
    missing::<5> as *const (),
    missing::<6> as *const (),
    missing::<7> as *const (),
]);

// Status arrays.

struct StatusArray {
    entries: Box<[AtomicI32]>,
    /// When the title first found each entry pending ([`StatusArray::result`]):
    /// a hint to the scheduler only ([`Lanes::polled_realtime`]). Empty when
    /// `LARP_DSTORAGE_BARRIER_PRIO=0`.
    first_poll: Box<[AtomicU64]>,
}

impl StatusArray {
    fn new(capacity: usize, track_polls: bool) -> Self {
        let count = if track_polls { capacity } else { 0 };
        Self {
            entries: (0..capacity).map(|_| AtomicI32::new(S_OK)).collect(),
            first_poll: (0..count).map(|_| AtomicU64::new(0)).collect(),
        }
    }

    /// Marks entry `index` pending; false for one out of range.
    fn begin(&self, index: usize) -> bool {
        let Some(entry) = self.entries.get(index) else { return false };
        if let Some(first) = self.first_poll.get(index) {
            // Unique odd tokens tell the unpolled generations apart: a poll
            // delayed across a completion and a reuse must lose its exchange.
            static NEXT: AtomicU64 = AtomicU64::new(1);
            first.store(NEXT.fetch_add(2, Ordering::Relaxed), Ordering::Release);
        }
        entry.store(E_PENDING, Ordering::Release);
        true
    }

    fn result(&self, index: usize, now: impl FnOnce() -> u64) -> HRESULT {
        let Some(entry) = self.entries.get(index) else { return E_INVALIDARG };
        let Some(first) = self.first_poll.get(index) else { return entry.load(Ordering::Acquire) };
        let token = first.load(Ordering::Acquire);
        let result = entry.load(Ordering::Acquire);
        if result == E_PENDING && token & 1 != 0 {
            let _ = first.compare_exchange(token, now() << 1, Ordering::Relaxed, Ordering::Relaxed);
        }
        result
    }
}

fn poll_clock_us() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    // Zero is kept for an entry that was never enqueued.
    1 + START.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64
}

/// `LARP_DSTORAGE_BARRIER_PRIO` (on by default, `0` off): the real-time queues
/// go in the order their reads came, and the reads before a status entry the
/// title polls go ahead of them at once ([`Lanes::polled_realtime`]).
/// The title streams through a ring of 16 slots, each a real-time queue of
/// its own, and takes the slots back strictly in order: shares by bytes gave
/// every newer slot its turns ahead of the oldest one's last reads, and the
/// whole ring waited for those. The other real-time queues it polls are the
/// synchronous reads of a packfile: it does nothing else until their entry is
/// written, so left behind on a busy disk they are a stop of the whole game.
/// From VODKA 0.9.0-rc.4 (#3791 by @nvdw1) and 0.9.1 (the order; on an RTX
/// 3070 about 30% less late texture detail a kilometre downtown, 22% at
/// 180 km/h), GPL-3.0-or-later.
fn barrier_prio_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| barrier_prio_for(std::env::var("LARP_DSTORAGE_BARRIER_PRIO").ok().as_deref()))
}

fn barrier_prio_for(value: Option<&str>) -> bool {
    !value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"))
}

type Array = *mut Instance<StatusArray>;

/// The result of the requests before entry `index`: pending, the first
/// failure, or success.
extern "system" fn status_result(this: Array, index: u32) -> HRESULT {
    // SAFETY: an array we created and the title still holds.
    unsafe { &*this }.state.result(index as usize, poll_clock_us)
}

/// The title polls this (entry 0, a `Sleep(1)` loop) and never
/// reads the result itself.
extern "system" fn is_complete(this: Array, index: u32) -> bool {
    status_result(this, index) != E_PENDING
}

static STATUS_VTABLE: Methods<5> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<StatusArray> as *const (),
    release::<StatusArray> as *const (),
    is_complete as *const (),   // 0x18
    status_result as *const (), // 0x20
]);

// Queues.

/// A queue object: its lane in the scheduler.
struct Queue {
    id: u64,
}

impl Drop for Queue {
    fn drop(&mut self) {
        close_lane(self.id);
    }
}

type QueueRef = *const Instance<Queue>;

/// Every queue's requests, run by a pool of workers.
struct Scheduler {
    lanes: Mutex<Lanes>,
    /// Requests to start, or staging space freed.
    work: Condvar,
    /// A request finished (for full queues and `close`).
    finished: Condvar,
}

/// Priority weights per class (low, normal, high and real-time), as the
/// console's: about 10x per level, counted against request sizes.
const COST: [u64; 4] = [1000, 100, 10, 1];
/// The console's default staging buffer.
const STAGING: u64 = 32 << 20;
/// Maximum smaller requests that may bypass a blocked minimum-virtual-time
/// winner before `Lanes::start` pauses bypasses so in-flight staging drains.
const MAX_HOL_BYPASS: usize = 4;
/// The class's own winner keeps at least every fourth real-time turn from
/// the lanes the title polls ([`Lanes::polled_realtime`]).
const MAX_BARRIER_OVERRIDES: u8 = 3;
/// The console's real-time class ([`Lane::new`]).
const REALTIME: usize = 3;

#[derive(Clone, Copy)]
struct BlockedWinner {
    lane: u64,
    seq: u64,
    bypasses: usize,
}

struct Lanes {
    lanes: HashMap<u64, Lane>,
    next_id: u64,
    /// Submission order over all queues.
    next_seq: u64,
    /// Bytes of staging held by running requests, and the limit.
    staged: u64,
    staging: u64,
    /// A start waited for staging space since the last finish.
    starved: bool,
    /// Blocked minimum-virtual-time winner and its bypass count for HoL fairness.
    blocked: Option<BlockedWinner>,
    /// `LARP_DSTORAGE_BARRIER_PRIO` ([`Lanes::polled_realtime`]), and the
    /// turns in a row it took from the weighted winner.
    barrier_prio: bool,
    barrier_overrides: u8,
    /// Weighted round robin: each class's virtual time (bytes × cost), and
    /// the time of the last start; within a class, the lane clock of the
    /// last start.
    clock: [u64; 4],
    now: u64,
    lane_now: [u64; 4],
}

/// A queue's requests in the scheduler.
struct Lane {
    class: usize,
    capacity: usize,
    /// Bytes started, for round robin among the lanes of a class.
    clock: u64,
    /// Enqueued, not yet submitted.
    unsubmitted: Vec<Command>,
    /// Submitted, by sequence number: reads not started (with when they
    /// were submitted, and their destination: [`Command::Read`]), status
    /// entries not written, reads running, and failures not yet reported.
    reads: VecDeque<(u64, QueuedRequest, Stamp, Option<Destination>)>,
    statuses: VecDeque<(u64, Status)>,
    /// Reads running, each with its destination range if it names an
    /// address ([`Request::address_destination`]).
    running: BTreeMap<u64, Option<(usize, usize)>>,
    failures: BTreeMap<u64, HRESULT>,
    closed: bool,
}

// SAFETY: requests point into title memory and our own objects, which stay
// valid until the title has seen them complete; status arrays count their
// references atomically.
unsafe impl Send for Lane {}

/// A read a worker runs.
struct Job {
    lane: u64,
    seq: u64,
    request: QueuedRequest,
    /// Its destination ([`Command::Read`]), taken when it has run.
    into: Option<Destination>,
    staging: u64,
    queued: Stamp,
}

// SAFETY: as for `Lane`.
unsafe impl Send for Job {}

#[cfg(windows)]
fn total_ram_gib() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut mem = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `dwLength` is initialized to the struct size and Windows fills the buffer.
    (unsafe { GlobalMemoryStatusEx(&mut mem) } != 0).then_some(mem.ullTotalPhys >> 30)
}

#[cfg(not(windows))]
fn total_ram_gib() -> Option<u64> {
    None
}

/// Physical-RAM worker tiers for DirectStorage decompression workers.
///
/// Unset `LARP_DSTORAGE_WORKERS` shares system RAM with concurrent host
/// D3D12 pipeline compilation and DirectStorage staging. Bounding default
/// decompression workers to `memory_cap(ram_gib)` (4 at <=12 GiB, 6 at <=24 GiB,
/// 8 above or if unknown; `GlobalMemoryStatusEx` rounds `ullTotalPhys >> 30`
/// down, so 16/24/32/64 GiB hosts typically report 15/23/31/63 GiB) and
/// `cpu_cap` (clamped at 4 below 10 logical threads, half at 10–11, 8 at 12+) keeps decode concurrency
/// responsive without oversubscribing memory or CPU while workers run at
/// `THREAD_PRIORITY_BELOW_NORMAL`. Explicit `LARP_DSTORAGE_WORKERS` /
/// `DARNER_DSTORAGE_WORKERS` stays uncapped by RAM (`clamp(1, 64)`).
///
/// ZvkVI: 6 at 13-16 GiB (was 4). With 4 a 16 GB PC with an 8-core CPU
/// decoded with half its spare cores while the world streamed in, and a
/// SATA SSD got a queue of 4 reads; the staging bound above still limits
/// the compressed bytes in flight.
fn memory_cap(ram_gib: Option<u64>) -> usize {
    match ram_gib {
        Some(gb) if gb <= 12 => 4,
        Some(gb) if gb <= 16 => 6,
        Some(gb) if gb <= 24 => 6,
        Some(_) => 8,
        None => 8,
    }
}

fn dstorage_workers_for(ram_gib: Option<u64>, parallelism: usize) -> usize {
    // Cap default workers at 8 on 12+ logical threads (avoiding 12/16/24-worker
    // contention during area loads) while scaling down on smaller CPUs/RAM.
    let cpu_cap = if parallelism >= 12 {
        8
    } else if parallelism >= 8 {
        (parallelism / 2).max(4)
    } else {
        parallelism.clamp(1, 4)
    };
    cpu_cap.min(memory_cap(ram_gib))
}

/// The scheduler, with its workers started on first use; `None` if not
/// even one worker could start.
fn scheduler() -> Option<&'static Scheduler> {
    static SCHEDULER: OnceLock<Option<Scheduler>> = OnceLock::new();
    static STARTED: std::sync::Once = std::sync::Once::new();
    let scheduler = SCHEDULER
        .get_or_init(|| {
            Some(Scheduler {
                lanes: Mutex::new(Lanes {
                    lanes: HashMap::new(),
                    next_id: 0,
                    next_seq: 0,
                    staged: 0,
                    staging: staging_override().unwrap_or_else(|| staging_floor(total_ram_gib())),
                    starved: false,
                    blocked: None,
                    barrier_prio: barrier_prio_on(),
                    barrier_overrides: 0,
                    clock: [0; 4],
                    now: 0,
                    lane_now: [0; 4],
                }),
                work: Condvar::new(),
                finished: Condvar::new(),
            })
        })
        .as_ref()?;
    STARTED.call_once(|| {
        let parallelism = std::thread::available_parallelism().map_or(4, |n| n.get());
        let ecores = crate::modules::placement::background_ecores_count();
        let workers = std::env::var("LARP_DSTORAGE_WORKERS")
            .or_else(|_| std::env::var("DARNER_DSTORAGE_WORKERS"))
            .ok()
            .and_then(|n| n.trim().parse::<usize>().ok())
            .map_or_else(
                || {
                    let base = dstorage_workers_for(total_ram_gib(), parallelism);
                    if ecores >= 4 { base.min(ecores) } else { base }
                },
                |n| n.clamp(1, 64),
            );
        let started = (0..workers)
            .filter(|i| {
                std::thread::Builder::new()
                    .name(format!("dstorage {i}"))
                    .spawn(|| work(scheduler))
                    .is_ok()
            })
            .count();
        tracing::debug!(workers = started, "dstorage: workers");
        #[cfg(feature = "diagnostics")]
        larp_gpu::on_report(stats::report);
    });
    Some(scheduler)
}

impl Scheduler {
    fn lock(&self) -> MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Keeps BCPack requests' decoded bytes in `dir` (a folder of the cache)
/// across runs ([`store`]).
pub fn use_cache(dir: std::path::PathBuf) {
    store::open(dir);
}

/// Requests waiting for a worker and running, over every queue.
#[cfg(feature = "diagnostics")]
fn depth_now() -> (usize, usize) {
    let Some(scheduler) = scheduler() else {
        return (0, 0);
    };
    let lanes = scheduler.lock();
    lanes
        .lanes
        .values()
        .fold((0, 0), |(w, r), l| (w + l.reads.len(), r + l.running.len()))
}

/// A worker: runs the next read of the most deserving queue.
fn work(scheduler: &'static Scheduler) {
    crate::modules::placement::bind_background_ecores(true);
    #[cfg(windows)]
    // SAFETY: pseudo-handle is valid for the current thread; keep decompression at NORMAL
    // so Windows never starves world/map streaming behind game threads on 6C/12T CPUs (#185),
    // while audio workers stay protected at HIGHEST / TIME_CRITICAL.
    unsafe {
        windows_sys::Win32::System::Threading::SetThreadPriority(
            windows_sys::Win32::System::Threading::GetCurrentThread(),
            windows_sys::Win32::System::Threading::THREAD_PRIORITY_NORMAL,
        );
    }
    let mut lanes = scheduler.lock();
    loop {
        let Some(mut job) = lanes.start() else {
            lanes = scheduler.work.wait(lanes).unwrap_or_else(|e| e.into_inner());
            continue;
        };
        drop(lanes);
        stats::started(job.queued);
        let result = execute(&job.request, job.into.as_ref());
        // Release source staging budget before synchronous mip landing so another
        // queued read can enter staging without waiting on GPU upload scheduling.
        if matches!(job.into, Some(Destination::Buffer(_))) && job.staging > 0 {
            let mut lanes = scheduler.lock();
            lanes.release_staging(&mut job);
            if std::mem::take(&mut lanes.starved) {
                scheduler.work.notify_all();
            }
        }
        // A read into a mip handle's transient buffer: its bytes are in
        // (or failed), and the buffer it completes is detiled and its copy
        // queued here, before the status entry after it is written
        // (`Lanes::finish`): a view the title writes after the status never
        // names a level whose copy is not queued. Its hold on the buffer's
        // memory goes with it.
        if let Some(into) = job.into.take() {
            larp_gpu::mips::landed(into, result.is_ok());
        }
        stats::finished(&job.request, *result.as_ref().unwrap_or(&Served::Failed));
        say_reads();
        // Release the file handle before taking the scheduler lock and before
        // `Lanes::finish` publishes status completion (larp #5461).
        job.request.release_file();
        lanes = scheduler.lock();
        lanes.finish(&job, result.map(drop));
        if std::mem::take(&mut lanes.starved) {
            scheduler.work.notify_all();
        }
        scheduler.finished.notify_all();
        // The read is finished and published; before the next one the worker
        // leaves the processors to the translators a submission waits for
        // (`LARP_DSTORAGE_YIELD_MS`, off by default).
        if yield_cap_ms() != 0 && larp_gpu::list::translators_awaited() {
            drop(lanes);
            yield_to_translators();
            lanes = scheduler.lock();
        }
    }
}

// Ported code: VIctory Bogdy V2.4 (ByBogdy/victory-bogdy engine/v1 d38b4ba2,
// `crates/bogdy-hle/src/modules/dstorage.rs`, GPL-3.0), adapted and renamed;
// its scheduling credits the recompdev fork.

/// Reads of the title's files since the last line of [`say_reads`]: how
/// many, their bytes and the time they took (over all workers).
static FILE_READS: AtomicU64 = AtomicU64::new(0);
static FILE_BYTES: AtomicU64 = AtomicU64::new(0);
static FILE_US: AtomicU64 = AtomicU64::new(0);
/// The longest single read of the title's files and of the store since that
/// line: a disk that stops for a moment shows here, beside a hitch.
static FILE_MAX_US: AtomicU64 = AtomicU64::new(0);
static STORE_MAX_US: AtomicU64 = AtomicU64::new(0);

/// Once a minute with reads in it: what came from the title's disk and what
/// from the store, so a log tells whether the streaming waited for the disk.
fn say_reads() {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    static NEXT: AtomicU64 = AtomicU64::new(60);
    static BEFORE: Mutex<(u64, u64, u64)> = Mutex::new((0, 0, 0));
    let now = START.get_or_init(std::time::Instant::now).elapsed().as_secs();
    let next = NEXT.load(Ordering::Relaxed);
    if now < next || NEXT.compare_exchange(next, now + 60, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let (reads, bytes, us) = (
        FILE_READS.swap(0, Ordering::Relaxed),
        FILE_BYTES.swap(0, Ordering::Relaxed),
        FILE_US.swap(0, Ordering::Relaxed),
    );
    let (hits, hit_bytes) = store::served();
    let held = store::held();
    let was = std::mem::replace(&mut *BEFORE.lock().unwrap_or_else(|e| e.into_inner()), (hits, hit_bytes, held));
    tracing::info!(
        reads,
        read_mb = bytes >> 20,
        read_avg_us = us / reads.max(1),
        read_max_ms = FILE_MAX_US.swap(0, Ordering::Relaxed) / 1000,
        store_hits = hits - was.0,
        store_mb = (hit_bytes - was.1) >> 20,
        store_max_ms = STORE_MAX_US.swap(0, Ordering::Relaxed) / 1000,
        stored_mb = held.saturating_sub(if was.2 == 0 { held } else { was.2 }) >> 20,
        store_held_mb = held >> 20,
        "dstorage: the last minute's reads of the title's files, and those the store served in their place"
    );
}

/// `LARP_DSTORAGE_YIELD_MS=N` (unset or 0: off; 20 at most): after each read,
/// a decompression worker waits (in 0.25 ms steps, at most N ms) while a
/// title thread is blocked on list translators, so the workers do not share
/// the processors with the threads the frame waits for. Reads are only
/// delayed, never dropped or reordered. (VIctory Bogdy runs AMD with 4.)
fn yield_cap_ms() -> u64 {
    static CAP: OnceLock<u64> = OnceLock::new();
    *CAP.get_or_init(|| {
        let ms = yield_ms_for(std::env::var("LARP_DSTORAGE_YIELD_MS").ok().as_deref());
        if ms != 0 {
            tracing::info!(ms, "dstorage: workers yield to the list translators while a submission waits (LARP_DSTORAGE_YIELD_MS)");
        }
        ms
    })
}

fn yield_ms_for(asked: Option<&str>) -> u64 {
    asked.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0).min(20)
}

fn yield_to_translators() {
    let end = std::time::Instant::now() + std::time::Duration::from_millis(yield_cap_ms());
    while larp_gpu::list::translators_awaited() && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_micros(250));
    }
}

impl Lanes {
    /// Of the real-time lanes but the class's own `winner`, the one whose next
    /// read stands before a status entry the title has polled the longest.
    /// Reads after the entry do not count: they do not help it complete. The
    /// ring's slots behind the oldest are not polled (the title looks at them
    /// in order), so what this finds is a synchronous read.
    fn polled_realtime(&self, winner: u64, fits: impl Fn(u64) -> bool) -> Option<u64> {
        self.lanes
            .iter()
            .filter_map(|(&id, lane)| {
                if lane.class != REALTIME || id == winner {
                    return None;
                }
                let (seq, request, ..) = lane.reads.front()?;
                let (barrier, status) = lane.statuses.front()?;
                if seq >= barrier || !fits(staging_bytes(request)) {
                    return None;
                }
                Some((status.first_poll()?, *seq, id))
            })
            .min()
            .map(|(_, _, id)| id)
    }

    /// Starts the next read of the class with the least virtual time, from
    /// its lane that has started the fewest bytes (of the real-time class, with
    /// [`barrier_prio_on`], the read that came first), if the staging buffer
    /// has room for it (or nothing else holds any). If the winning lane's
    /// front request exceeds remaining staging, allows up to `MAX_HOL_BYPASS`
    /// smaller front requests from other lanes to bypass, then pauses bypasses
    /// until in-flight staging drains enough for the blocked winner (or
    /// `staged == 0` for oversized requests).
    fn start(&mut self) -> Option<Job> {
        if let Some(blocked) = self.blocked {
            let still_front = self
                .lanes
                .get(&blocked.lane)
                .and_then(|l| l.reads.front())
                .is_some_and(|(seq, ..)| *seq == blocked.seq);
            if !still_front {
                self.blocked = None;
            }
        }

        let clock = self.clock;
        let staged = self.staged;
        let staging = self.staging;
        let in_order = self.barrier_prio;
        let key = |l: &Lane, seq: u64| {
            let share = if in_order && l.class == REALTIME { 0 } else { l.clock };
            (clock[l.class], l.class, share, seq)
        };
        let fits = |bytes: u64| staged == 0 || staged.saturating_add(bytes) <= staging;

        let (_, winner_id, winner_seq, winner_staging) = self
            .lanes
            .iter()
            .filter_map(|(&id, l)| {
                let (seq, req, _, _) = l.reads.front()?;
                Some((key(l, *seq), id, *seq, staging_bytes(req)))
            })
            .min_by_key(|&(k, _, _, _)| k)?;

        let winner_fits = fits(winner_staging);
        let id = if winner_fits {
            if self.blocked.is_some_and(|b| b.seq == winner_seq) {
                self.blocked = None;
            }
            winner_id
        } else {
            // Preserve accumulated bypasses if another blocked leader takes
            // over while `staged > 0` so alternating leaders cannot starve.
            let bypasses = self.blocked.map_or(0, |b| b.bypasses);
            if self.blocked.is_none_or(|b| b.seq != winner_seq) {
                self.blocked = Some(BlockedWinner {
                    lane: winner_id,
                    seq: winner_seq,
                    bypasses,
                });
            }
            if bypasses >= MAX_HOL_BYPASS {
                self.starved = true;
                stats::refused();
                return None;
            }
            let Some(bypass_id) = self
                .lanes
                .iter()
                .filter_map(|(&id, l)| {
                    let (seq, req, _, _) = l.reads.front()?;
                    fits(staging_bytes(req)).then_some((key(l, *seq), id))
                })
                .min_by_key(|&(k, _)| k)
                .map(|(_, id)| id)
            else {
                self.starved = true;
                stats::refused();
                return None;
            };
            if let Some(blocked) = &mut self.blocked {
                blocked.bypasses += 1;
            }
            bypass_id
        };
        // Never in place of a staging bypass or of another class's turn. The
        // read is charged as any, but reads submitted meanwhile still start
        // from the winner's virtual time.
        let ordinary = id;
        let mut id = id;
        let mut arrival_floor = None;
        if self.barrier_prio && winner_fits && self.lanes[&ordinary].class == REALTIME {
            let polled = if self.barrier_overrides < MAX_BARRIER_OVERRIDES {
                self.polled_realtime(ordinary, fits)
            } else {
                None
            };
            if let Some(polled) = polled {
                arrival_floor = Some(self.lanes[&ordinary].clock);
                self.barrier_overrides += 1;
                id = polled;
            } else {
                self.barrier_overrides = 0;
            }
        }
        let lane = self.lanes.get_mut(&id)?;
        let class = lane.class;
        let (seq, request, queued, into) = lane.reads.pop_front()?;
        let staging = staging_bytes(&request);
        lane.running.insert(seq, request.address_destination());
        self.staged += staging;
        let size = u64::from(request.destination_size.max(request.source_size)).max(1);
        self.now = self.clock[class];
        self.clock[class] += size * COST[class];
        self.lane_now[class] = arrival_floor.unwrap_or(lane.clock);
        lane.clock += size;
        Some(Job {
            lane: id,
            seq,
            request,
            into,
            staging,
            queued,
        })
    }

    fn release_staging(&mut self, job: &mut Job) {
        self.staged -= std::mem::take(&mut job.staging);
    }

    fn finish(&mut self, job: &Job, result: Result<(), HRESULT>) {
        self.staged -= job.staging;
        if let Some(lane) = self.lanes.get_mut(&job.lane) {
            lane.running.remove(&job.seq);
            if let Err(hr) = result {
                lane.failures.insert(job.seq, hr);
            }
            lane.flush();
        }
    }

    /// Moves a queue's enqueued commands to the workers (on the title's
    /// Submit, or because the queue fills).
    fn submit(&mut self, id: u64) {
        let Some(class) = self.lanes.get(&id).map(|l| l.class) else {
            return;
        };
        // A class that had nothing waiting starts from now, not from the
        // credit it left behind.
        if !self
            .lanes
            .values()
            .any(|l| l.class == class && !l.reads.is_empty())
        {
            self.clock[class] = self.clock[class].max(self.now);
        }
        let Some(lane) = self.lanes.get_mut(&id) else {
            return;
        };
        if lane.reads.is_empty() {
            lane.clock = lane.clock.max(self.lane_now[class]);
        }
        let now = Stamp::now();
        for command in std::mem::take(&mut lane.unsubmitted) {
            let seq = self.next_seq;
            self.next_seq += 1;
            match command {
                Command::Read(request, into) => lane.reads.push_back((seq, request, now, into)),
                Command::Status(mut status) => {
                    status.submitted = now;
                    lane.statuses.push_back((seq, status));
                }
            }
        }
        lane.flush();
        stats::depth(self.lanes.values().map(|l| l.reads.len()).sum());
    }
}

impl Lane {
    fn new(priority: i8, capacity: u16) -> Lane {
        Lane {
            // 4 priority classes: -1=Low(0), 0=Normal(1), 1=High(2), 2=Realtime(3) (larpcity #4014).
            class: priority.clamp(-1, 2).wrapping_add(1) as usize,
            capacity: usize::from(capacity),
            clock: 0,
            unsubmitted: Vec::new(),
            reads: VecDeque::new(),
            statuses: VecDeque::new(),
            running: BTreeMap::new(),
            failures: BTreeMap::new(),
            closed: false,
        }
    }

    /// Requests and status entries held, submitted or not.
    fn entries(&self) -> usize {
        self.unsubmitted.len() + self.reads.len() + self.statuses.len() + self.running.len()
    }

    /// Writes the status entries whose earlier reads have all finished.
    fn flush(&mut self) {
        while let Some(&(seq, _)) = self.statuses.front() {
            let waiting = self.reads.front().map(|r| r.0);
            if waiting.into_iter().chain(self.running.first_key_value().map(|r| *r.0)).any(|s| s < seq) {
                return;
            }
            let Some((_, status)) = self.statuses.pop_front() else {
                return;
            };
            let later = self.failures.split_off(&seq);
            let first = std::mem::replace(&mut self.failures, later)
                .into_values()
                .next();
            status
                .entry()
                .store(first.unwrap_or(S_OK), Ordering::Release);
            stats::status_written(status.submitted);
        }
    }
}

/// Staging bytes a request holds while it runs: what it buffers between
/// the file and the destination. Raw reads go straight to their
/// destination, memory sources need none (as on the console).
fn staging_bytes(request: &Request) -> u64 {
    let buffered = request.options & (ZLIB | BCPACK) != 0;
    if buffered && request.options & MEMORY_SOURCE == 0 {
        u64::from(request.source_size)
    } else {
        0
    }
}

/// Notifies `larp_gpu::mips` that an unrun read's transient mip buffer failed
/// so its buffer and open mip-change counter are released. Must be called
/// without holding the scheduler lock.
fn drop_unrun(command: Command) {
    if let Command::Read(_, Some(into)) = command {
        larp_gpu::mips::landed(into, false);
    }
}

/// Ends a queue: what was not started is dropped, and this waits for the
/// reads already running (they write title memory).
fn close_lane(id: u64) {
    let Some(scheduler) = scheduler() else {
        return;
    };
    let mut dropped = Vec::new();
    let mut dropped_requests = Vec::new();
    let mut lanes = scheduler.lock();
    let Some(lane) = lanes.lanes.get_mut(&id) else {
        return;
    };
    lane.closed = true;
    for command in lane.unsubmitted.drain(..) {
        if let Command::Read(r, into) = command {
            dropped_requests.push(r);
            if let Some(into) = into {
                dropped.push(into);
            }
        }
    }
    for (_, r, _, into) in lane.reads.drain(..) {
        dropped_requests.push(r);
        if let Some(into) = into {
            dropped.push(into);
        }
    }
    lane.statuses.clear(); // releases their arrays
    while lanes.lanes.get(&id).is_some_and(|l| !l.running.is_empty()) {
        lanes = scheduler
            .finished
            .wait(lanes)
            .unwrap_or_else(|e| e.into_inner());
    }
    lanes.lanes.remove(&id);
    scheduler.finished.notify_all();
    drop(lanes);
    drop(dropped_requests);
    for into in dropped {
        larp_gpu::mips::landed(into, false);
    }
}

/// A read request as the title builds it, 0x48 bytes.
#[repr(C)]
#[derive(Clone, Copy)]
struct Request {
    options: u64,
    /// An address, or with `PAGE_DESTINATION` an array of 64 KiB page
    /// numbers (such a request fails, [`execute`]).
    destination: *mut c_void,
    /// With `PAGE_DESTINATION`, the low 16 bits are where in the first page
    /// the destination starts.
    _page_offset: u64,
    destination_size: u32,
    /// Our file object, or with `MEMORY_SOURCE` an address.
    source: *const c_void,
    offset: u64,
    source_size: u32,
    /// Compressed size between two decompression stages; unused here.
    intermediate_size: u32,
    /// Matched by cancellation; the title leaves it 0.
    tag: u64,
    name: *const c_char,
}

impl Request {
    /// The range of title memory the read writes, if it names it by address
    /// (not with `PAGE_DESTINATION`).
    fn address_destination(&self) -> Option<(usize, usize)> {
        (self.options & PAGE_DESTINATION == 0).then_some((self.destination as usize, self.destination_size as usize))
    }

    /// Our file object for a file-backed request (`None` for memory sources,
    /// unsupported options that never dereference `source`, or null; larp #5461).
    fn file_source(&self) -> Option<*mut Instance<File>> {
        (self.options & !(ZLIB | BCPACK) == 0 && !self.source.is_null())
            .then(|| self.source.cast_mut().cast())
    }
}

/// A queued read request, holding a reference on its file source (if any) so
/// releasing an `IDStorageFile` after enqueueing cannot free it while the
/// request is still queued or running (larp #5461).
struct QueuedRequest {
    request: Request,
}

impl QueuedRequest {
    fn new(request: Request) -> Self {
        if let Some(file) = request.file_source() {
            add_ref_instance(file);
        }
        Self { request }
    }

    /// Releases the held file reference early (outside the scheduler lock and
    /// before status completion is published).
    fn release_file(&mut self) {
        if let Some(file) = self.request.file_source() {
            self.request.source = std::ptr::null();
            release(file);
        }
    }
}

impl Drop for QueuedRequest {
    fn drop(&mut self) {
        self.release_file();
    }
}

impl std::ops::Deref for QueuedRequest {
    type Target = Request;

    fn deref(&self) -> &Request {
        &self.request
    }
}

/// Whether a read the layer serves, enqueued and not finished or dropped,
/// writes title memory in `[at, at + len)` by address: the streaming
/// allocator's question before it hands a released block out again
/// (`larp_gpu::pager` `install`).
pub fn destination_in_flight(at: usize, len: usize) -> bool {
    let Some(scheduler) = scheduler() else {
        return false;
    };
    let end = at.saturating_add(len.max(1));
    let meets = |d: Option<(usize, usize)>| d.is_some_and(|(a, n)| a < end && at < a.saturating_add(n.max(1)));
    let lanes = scheduler.lock();
    lanes.lanes.values().any(|l| {
        l.unsubmitted.iter().any(|c| matches!(c, Command::Read(r, _) if meets(r.address_destination())))
            || l.reads.iter().any(|r| meets(r.1.address_destination()))
            || l.running.values().any(|&d| meets(d))
    })
}

// Request options.
/// Inflate zlib (RFC 1950) data.
const ZLIB: u64 = 1;
/// Bits 1-4: decode BCPack data of this BC format number (0: none).
const BCPACK: u64 = 0xf << 1;
/// The destination is physical pages: the title's streaming pager's pool
/// named its pages so, and it does not run (`larp_gpu::pager`), so every
/// read names its destination by address. A request with it fails, said
/// once ([`execute`]).
const PAGE_DESTINATION: u64 = 1 << 21;
const MEMORY_SOURCE: u64 = 1 << 22;
// Bits 5-20 select a further transform, bit 23 a source in physical pages;
// The title's packages need neither, so requests with them fail.

enum Command {
    /// A read, with where its address destination lies, asked at its
    /// enqueue (`larp_gpu::mips::destination`; none for page
    /// destinations): from then on the request names that memory, and one
    /// in a mip handle's transient buffer holds the buffer's memory until
    /// the request has run (`larp_gpu::mips::landed`) or is dropped
    /// unrun (a queue closed).
    Read(QueuedRequest, Option<Destination>),
    Status(Status),
}


/// A status entry to write, holding a reference on its array.
struct Status {
    array: Array,
    index: u32,
    /// When the title submitted it.
    submitted: Stamp,
}

impl Drop for Status {
    fn drop(&mut self) {
        release(self.array);
    }
}

impl Status {
    fn state(&self) -> &StatusArray {
        // SAFETY: we hold a reference; the index was checked when enqueued.
        &unsafe { &*self.array }.state
    }

    fn entry(&self) -> &AtomicI32 {
        &self.state().entries[self.index as usize]
    }

    /// When the title first found the entry pending ([`poll_clock_us`]).
    fn first_poll(&self) -> Option<u64> {
        let stamp = self.state().first_poll.get(self.index as usize)?.load(Ordering::Relaxed);
        (stamp != 0 && stamp & 1 == 0).then_some(stamp >> 1)
    }
}

extern "system" fn enqueue_request(this: QueueRef, request: *const Request) {
    // SAFETY: the title passes its request (null tolerated).
    let Some(&request) = (unsafe { request.as_ref() }) else {
        return;
    };
    let into = request
        .address_destination()
        .map(|(at, len)| larp_gpu::mips::destination(at, len));
    queue(this, Command::Read(QueuedRequest::new(request), into));
}

extern "system" fn enqueue_status(this: QueueRef, array: Array, index: u32) {
    // SAFETY: the title passes an array we created (null tolerated).
    let Some(state) = (unsafe { array.as_ref() }).map(|a| &a.state) else {
        return;
    };
    if !state.begin(index as usize) {
        tracing::warn!(index, "dstorage: status entry out of range");
        return;
    }
    add_ref_instance(array);
    queue(
        this,
        Command::Status(Status {
            array,
            index,
            submitted: Stamp::now(),
        }),
    );
}

/// Adds a command to the queue; blocks while the queue is full. A queue's
/// requests start at the title's Submit and not before.
///
/// The title fills a batch of up to 4,095 requests into a queue of 4,159
/// (`g_xmem_stream_batch_request_limit` 4095, set by sub_1428CB7D0; the
/// queue line in the log says its capacity) and only at its own Submit
/// (`xmem_pager_submit_vfn` 0x1400E88F0) makes their destinations: first
/// `xmem_pager_flush` 0x140F2C470 maps the batch's pages in its CPU window
/// (`XMemMapPhysicalPagesScatter`) and its GPU window (the page-mapping
/// copies) and writes each mapped page's physical frame into
/// `g_xmem_pager_page_frames` (`xmem_pager_set_page_frame` 0x1455AA6A0,
/// called only there), the array a page-destination request names; then
/// it enqueues the status entry and submits. A request started before
/// that reads the page array of the last mapping of those pages (no code
/// clears an entry when a page is unmapped: `xmem_pager_take_page_frame`
/// 0x14221BA60 leaves it) or zeros (`filled`), and an address destination
/// in the CPU window is written before its pages are mapped there: the
/// bytes go to the pages of the range's previous owner, and the pages the
/// title's resource gets keep what they held. The title sees the request
/// complete all the same and places the resource.
///
/// A queue submits on its own only when it is full and the title could
/// otherwise wait for room forever (never with the title's batches, which
/// fit).
fn queue(this: QueueRef, command: Command) {
    // SAFETY: a queue we created and the title still holds.
    let id = unsafe { &*this }.state.id;
    let Some(scheduler) = scheduler() else {
        drop_unrun(command);
        return;
    };
    let mut lanes = scheduler.lock();
    loop {
        let Some(lane) = lanes.lanes.get(&id).filter(|l| !l.closed) else {
            drop(lanes);
            drop_unrun(command);
            return; // closed: dropped (a status releases its array; mip reads land failed)
        };
        // One slot stays free, as the console's count of empty slots says.
        if lane.entries() + 1 < lane.capacity.max(2) {
            break;
        }
        // Full with commands the title has not submitted: nothing would
        // ever make room. They go now.
        if !lane.unsubmitted.is_empty() {
            lanes.submit(id);
            scheduler.work.notify_all();
            continue;
        }
        lanes = scheduler
            .finished
            .wait(lanes)
            .unwrap_or_else(|e| e.into_inner());
    }
    let Some(lane) = lanes.lanes.get_mut(&id) else {
        drop(lanes);
        drop_unrun(command);
        return;
    };
    lane.unsubmitted.push(command);
}

extern "system" fn submit(this: QueueRef) {
    let _zone = larp_tracy::zone!("dstorage: the title submits");
    // SAFETY: as above.
    let id = unsafe { &*this }.state.id;
    let Some(scheduler) = scheduler() else {
        return;
    };
    let mut lanes = scheduler.lock();
    let pending = lanes.lanes.get(&id).map_or(0, |l| l.unsubmitted.len());
    tracing::trace!(commands = pending, "dstorage: submit");
    lanes.submit(id);
    scheduler.work.notify_all();
}

/// Ends the queue whatever its reference count: what was not started never
/// completes, and this returns once the reads already running have
/// finished. The title calls this, not `Release`.
extern "system" fn close(this: QueueRef) {
    // SAFETY: as above.
    close_lane(unsafe { &*this }.state.id);
}

/// Says why a request failed; its result.
fn fail(request: &Request, hr: HRESULT, why: &str) -> HRESULT {
    tracing::warn!(
        options = format_args!("{:#x}", request.options),
        offset = request.offset,
        source_size = request.source_size,
        destination_size = request.destination_size,
        intermediate_size = request.intermediate_size,
        tag = request.tag,
        name = text(request.name),
        hr = format_args!("{:#010x}", hr as u32),
        "dstorage: request failed: {why}"
    );
    hr
}

/// Reads, inflates and/or unpacks, and writes one request; how it was
/// served.
fn execute(request: &Request, into: Option<&Destination>) -> Result<Served, HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: request", "{} B", request.destination_size);
    let options = request.options;
    let fail = |hr: HRESULT, why: &str| fail(request, hr, why);
    if options & PAGE_DESTINATION != 0 {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                options = format_args!("{options:#x}"),
                destination_size = request.destination_size,
                name = text(request.name),
                "dstorage: requests that name their destination by physical pages are not supported: they fail \
                 with their destinations unwritten"
            );
        });
        return Err(E_NOTIMPL);
    }
    if options & !(ZLIB | BCPACK | MEMORY_SOURCE) != 0 {
        return Err(fail(E_NOTIMPL, "unsupported options"));
    }
    if request.source.is_null() || request.destination.is_null() {
        return Err(fail(E_INVALIDARG, "no source or destination"));
    }
    let bc = ((options & BCPACK) >> 1) as u8;
    let size = request.destination_size as usize;
    if options & (ZLIB | BCPACK) == 0 {
        if request.source_size > request.destination_size {
            return Err(fail(E_INVALIDARG, "source larger than destination"));
        }
        let size = request.source_size as usize;
        // A file read into a title address is the kernel's write, and the
        // kernel does not fault into the GPU side's guard: a block guarded
        // again between `kernel_write_begins` and the read (the guard over all
        // the views of a page protects other views from other threads) made
        // the read fail with ERROR_INVALID_USER_BUFFER, and the title stops
        // at the failed request (runs amd-C and amd-C2, seconds after the
        // world's first frame). It is read beside and copied in: our copy
        // faults into the guard like the title's own writes.
        let bounce = options & MEMORY_SOURCE == 0;
        return stats::timed(Phase::Write, || {
            into_destination(request, into, size, |out| {
                if !bounce {
                    return read_into(request, out).map(|()| size);
                }
                let mut data = vec![0; size];
                read_into(request, &mut data)?;
                out.copy_from_slice(&data);
                Ok(size)
            })
        })
        .map(|()| Served::Plain)
        .map_err(|hr| fail(hr, "copying"));
    }
    let tables = if bc != 0 { Some(bcpack_tables()?) } else { None };
    // The store: a request it holds (BCPack, or zlib from another disk) is written from
    // there, through the same destination path as a decode.
    let wanted = store::wanted(request, file_id(request));
    let began = std::time::Instant::now();
    let stored = wanted.as_ref().and_then(|w| stats::timed(Phase::Store, || w.get()));
    if stored.is_some() {
        STORE_MAX_US.fetch_max(began.elapsed().as_micros() as u64, Ordering::Relaxed);
    }
    if let (Some(wanted), Some(stored)) = (&wanted, stored) {
        let bytes = stored.bytes();
        if store::check() {
            let mut decoded = vec![0; size];
            let n = unpacked_source(request, bc)
                .and_then(|source| unpack(request, bc, tables, &source, &mut decoded))
                .ok();
            wanted.checked(request, bytes, n.map(|n| &decoded[..n]));
        }
        let n = bytes.len().min(size);
        stats::timed(Phase::Write, || {
            into_destination(request, into, size, |out| {
                out[..n].copy_from_slice(&bytes[..n]);
                Ok(n)
            })
        })?;
        return Ok(Served::Stored);
    }
    let source = unpacked_source(request, bc)?;
    let mut kept = None;
    stats::timed(Phase::Write, || {
        into_destination(request, into, size, |out| {
            let n = unpack(request, bc, tables, &source, out)?;
            if let Some(wanted) = &wanted {
                kept = stats::timed(Phase::Store, || wanted.keep(&out[..n]));
            }
            Ok(n)
        })
    })?;
    if let (Some(wanted), Some(kept)) = (wanted, kept) {
        wanted.put(kept);
    }
    tracing::trace!(
        options = format_args!("{options:#x}"),
        offset = request.offset,
        size,
        "dstorage: request done"
    );
    Ok(Served::Decoded)
}

/// The store's name for a request's file (none for a memory source).
fn file_id(request: &Request) -> Option<&store::FileId> {
    if request.options & MEMORY_SOURCE != 0 {
        return None;
    }
    // SAFETY: a file object we created; the title keeps it open until the
    // request completes.
    unsafe { &*request.source.cast::<Instance<File>>() }
        .state
        .id
        .as_ref()
}

/// A compressed request's source as the last stage takes it: read, and
/// with zlib before BCPack (the console's order) inflated.
fn unpacked_source(request: &Request, bc: u8) -> Result<Cow<'static, [u8]>, HRESULT> {
    let source = read_source(request).map_err(|hr| fail(request, hr, "reading the source"))?;
    if bc != 0 && request.options & ZLIB != 0 {
        let mut packed = vec![0; request.intermediate_size as usize];
        let n = inflate(&source, &mut packed).map_err(|hr| fail(request, hr, "zlib"))?;
        packed.truncate(n);
        return Ok(Cow::Owned(packed));
    }
    Ok(source)
}

/// The last stage into `out` (the destination's size): BCPack with
/// `tables`, else zlib. Returns the bytes it produced.
fn unpack(request: &Request, bc: u8, tables: Option<&Tables>, source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    match tables {
        Some(tables) => stats::timed(Phase::Unpack, || bcpack::decode(bc, source, out, tables))
            .map(|()| out.len())
            .map_err(|e| fail(request, INVALID_DATA, &e.to_string())),
        // A plain file read that does not inflate is read again past the
        // file cache before the request fails (`retry`). A failed retry
        // keeps the first decoder's result.
        None => inflate(source, out).or_else(|hr| {
            retry::recover(request, source, out).map_err(|why| {
                tracing::debug!(why, "dstorage: archive retry did not recover the record");
                fail(request, hr, "zlib")
            })
        }),
    }
}

/// Inflates a zlib stream into `out`, returning the bytes written. A stream
/// that ends short of `out` passes: the title's chunks fill it exactly, and
/// nothing says that is required.
fn inflate(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: inflate");
    stats::timed(Phase::Inflate, || inflate_into(source, out))
}

/// Whether `libdeflate` is used for whole-buffer zlib decompression (default ON;
/// set `LARP_INFLATE=zlib` to fall back to `zlib-rs`).
fn use_libdeflate() -> bool {
    static USE: OnceLock<bool> = OnceLock::new();
    *USE.get_or_init(|| {
        let on = !matches!(
            std::env::var("LARP_INFLATE").as_deref().map(str::trim),
            Ok("zlib") | Ok("zlib-rs") | Ok("0")
        );
        if on {
            tracing::info!("dstorage: zlib streams inflated with libdeflate 1.27 (set LARP_INFLATE=zlib for zlib-rs)");
        }
        on
    })
}

fn inflate_into(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    if use_libdeflate() {
        return inflate_libdeflate(source, out);
    }
    inflate_zlib(source, out)
}

fn inflate_libdeflate(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    thread_local! {
        static DECOMP: std::cell::RefCell<Option<larp_deflate::Decompressor>> =
            std::cell::RefCell::new(larp_deflate::Decompressor::new());
    }
    DECOMP.with_borrow_mut(|slot| {
        let Some(d) = slot.as_mut() else {
            return inflate_zlib(source, out);
        };
        let out_len = out.len();
        let mut scratch = [0u8; 1];
        let dest = if out_len == 0 { &mut scratch[..] } else { out };
        match d.zlib(source, dest) {
            Ok(written) if written <= out_len => Ok(written),
            other => {
                tracing::debug!(?other, "dstorage: libdeflate zlib stream");
                Err(INVALID_DATA)
            }
        }
    })
}

fn inflate_zlib(source: &[u8], out: &mut [u8]) -> Result<usize, HRESULT> {
    thread_local! {
        static INFLATE: std::cell::RefCell<zlib_rs::Inflate> =
            std::cell::RefCell::new(zlib_rs::Inflate::new(true, 15));
    }
    INFLATE.with_borrow_mut(|state| {
        state.reset(true);
        // `Inflate::decompress` cannot distinguish a valid empty stream from
        // an insufficient buffer when `avail_out == 0`, so use a 1-byte scratch
        // destination and verify `written <= out_len` afterward.
        let out_len = out.len();
        let mut scratch = [0u8; 1];
        let dest = if out_len == 0 { &mut scratch[..] } else { out };
        let (mut in_pos, mut out_pos) = (0usize, 0usize);
        let status = loop {
            match state.decompress(
                &source[in_pos..],
                &mut dest[out_pos..],
                zlib_rs::InflateFlush::NoFlush,
            ) {
                Ok(zlib_rs::Status::StreamEnd) => break Ok(zlib_rs::Status::StreamEnd),
                Ok(zlib_rs::Status::Ok) => {
                    let next_in = state.total_in() as usize;
                    let next_out = state.total_out() as usize;
                    if next_in == in_pos && next_out == out_pos {
                        break Ok(zlib_rs::Status::BufError);
                    }
                    in_pos = next_in;
                    out_pos = next_out;
                }
                other => break other,
            }
        };
        let written = state.total_out() as usize;
        match status {
            Ok(zlib_rs::Status::StreamEnd) if written <= out_len => Ok(written),
            other => {
                tracing::debug!(?other, "dstorage: zlib stream");
                Err(INVALID_DATA)
            }
        }
    })
}

/// The BCPack format's constant tables, parsed once for the process. If
/// they do not parse every BCPack request fails: one warning, then debug.
fn bcpack_tables() -> Result<&'static Tables, HRESULT> {
    static TABLES: OnceLock<Result<Tables, String>> = OnceLock::new();
    static WARNED: AtomicBool = AtomicBool::new(false);
    match TABLES.get_or_init(load_bcpack_tables) {
        Ok(tables) => Ok(tables),
        Err(why) if !WARNED.swap(true, Ordering::Relaxed) => {
            tracing::warn!("dstorage: BCPack requests fail: {why}");
            Err(E_NOTIMPL)
        }
        Err(_) => {
            tracing::trace!("dstorage: BCPack request failed: no tables");
            Err(E_NOTIMPL)
        }
    }
}

/// The tables larp ships with.
fn load_bcpack_tables() -> Result<Tables, String> {
    Tables::builtin().map_err(|e| format!("the built-in BCPack tables: {e}"))
}

/// A compressed request's source: borrowed from memory, or read from the
/// file.
fn read_source(request: &Request) -> Result<Cow<'static, [u8]>, HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: read the source");
    let size = request.source_size as usize;
    if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the title's source holds `size` bytes until completion.
        let bytes = unsafe { std::slice::from_raw_parts(request.source.cast(), size) };
        return Ok(Cow::Borrowed(bytes));
    }
    let mut bytes = vec![0; size];
    read_into(request, &mut bytes)?;
    Ok(Cow::Owned(bytes))
}

/// Fills `out` (the source size) from the request's file or memory.
fn read_into(request: &Request, out: &mut [u8]) -> Result<(), HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: read");
    stats::timed(Phase::Read, || read_from(request, out))
}

/// The waits between reads that Windows refused for want of a resource, in ms.
const RETRY_WAITS: [u64; 8] = [2, 5, 10, 20, 50, 100, 300, 1000];

/// ERROR_NO_SYSTEM_RESOURCES (1450), ERROR_NONPAGED_SYSTEM_RESOURCES (1451),
/// ERROR_PAGED_SYSTEM_RESOURCES (1452), ERROR_WORKING_SET_QUOTA (1453),
/// ERROR_COMMITMENT_LIMIT (1455), ERROR_NOT_ENOUGH_MEMORY (8),
/// ERROR_OUTOFMEMORY (14): a read that may succeed a moment later.
fn transient(error: &std::io::Error) -> bool {
    matches!(error.raw_os_error(), Some(8 | 14 | 1450 | 1451 | 1452 | 1453 | 1455))
}

fn retried(error: &std::io::Error) {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        tracing::warn!(%error, "dstorage: Windows refused a read for want of a resource; it is read again after a wait (said once)");
    }
}

fn read_from(request: &Request, out: &mut [u8]) -> Result<(), HRESULT> {
    if request.options & MEMORY_SOURCE != 0 {
        // SAFETY: the title's source holds `out.len()` bytes until completion.
        out.copy_from_slice(unsafe { std::slice::from_raw_parts(request.source.cast(), out.len()) });
        return Ok(());
    }
    // SAFETY: a file object we created; the title keeps it open.
    let entry = &unsafe { &*request.source.cast::<Instance<File>>() }.state;
    let mut owned = entry.reader();
    let mut done = 0;
    let mut waited = 0;
    let began = std::time::Instant::now();
    let result = loop {
        if done == out.len() {
            break Ok(());
        }
        let (rest, at) = (&mut out[done..], request.offset + done as u64);
        let read = match &owned {
            Some(reader) => reader.seek_read(rest, at),
            None => entry.file.seek_read(rest, at),
        };
        match read {
            Ok(0) => break Err(END_OF_FILE),
            Ok(n) => done += n,
            // A file system that takes no unbuffered read: this file goes
            // through the file cache from now on.
            Err(error) if owned.as_ref().is_some_and(|r| r.direct) && direct::refused(&error) => {
                if !entry.buffered.swap(true, Ordering::Relaxed) {
                    tracing::warn!(%error, "dstorage: a file cannot be read past the Windows file cache; it is read through it");
                }
                owned = entry.reader();
            }
            // Windows out of a kernel resource for the moment (seen on PCs
            // short of memory as hundreds of failed reads, then the title's
            // assertion): wait and read again, for about two seconds at most.
            Err(error) if transient(&error) && waited < RETRY_WAITS.len() => {
                retried(&error);
                std::thread::sleep(std::time::Duration::from_millis(RETRY_WAITS[waited]));
                waited += 1;
            }
            Err(error) => break Err(from_win32(&error)),
        }
    };
    FILE_READS.fetch_add(1, Ordering::Relaxed);
    FILE_BYTES.fetch_add(done as u64, Ordering::Relaxed);
    let us = began.elapsed().as_micros() as u64;
    FILE_US.fetch_add(us, Ordering::Relaxed);
    FILE_MAX_US.fetch_max(us, Ordering::Relaxed);
    if let Some(reader) = owned {
        entry.readers.lock().unwrap_or_else(|e| e.into_inner()).push(reader);
    }
    result
}

/// Runs `fill` on the destination's first `len` bytes; `fill` returns how
/// many it produced. GPU-visible destinations are host memory like the
/// rest (GPU address = CPU address), so the address is written in place.
/// `into` is where the destination lies, asked at the request's enqueue
/// ([`Command::Read`]). One inside a mip handle's transient buffer
/// (`larp_gpu::mips::read_into`) is the layer's own memory: written
/// there, with nothing announced. One that is a handle, or that runs past
/// such a buffer, is no memory to write: the request fails.
fn into_destination(
    request: &Request,
    into: Option<&Destination>,
    len: usize,
    fill: impl FnOnce(&mut [u8]) -> Result<usize, HRESULT>,
) -> Result<(), HRESULT> {
    let _zone = larp_tracy::zone!("dstorage: into the destination");
    match into {
        Some(Destination::Title) => {}
        Some(Destination::Buffer(_)) => {
            // SAFETY: the buffer holds the request's `destination_size`
            // bytes, at least `len`, and the request's hold keeps them until
            // it has run.
            let whole = request.destination_size as usize;
            let out = unsafe { std::slice::from_raw_parts_mut(request.destination.cast::<u8>(), whole) };
            let written = fill(&mut out[..len])?;
            // Every byte of the destination is written: those the request
            // does not bring are zeros. The buffer's bytes are not zeroed
            // when it is made (`larp_gpu::mips`, a pooled buffer holds an
            // earlier read's), and its detiling reads every byte.
            zero_rest(out, written);
            return Ok(());
        }
        // (None: a page destination, which `execute` fails before.)
        Some(Destination::Refused) | None => return Err(E_INVALIDARG),
    }
    // Opens the guarded blocks. `fill` writes from user mode (a file read is
    // read beside first, see `execute`), so a block guarded again meanwhile
    // faults into the guard instead of failing the write.
    larp_gpu::kernel_write_begins(request.destination as usize, len);
    // SAFETY: the title's destination holds `destination_size` bytes, at
    // least `len`, and nothing else writes it until completion.
    let out = unsafe { std::slice::from_raw_parts_mut(request.destination.cast::<u8>(), len) };
    let done = fill(out);
    // The GPU side is told the bytes changed once they are in: `fill` reads
    // the file and decodes, and told before it a submission or a texture
    // drain that began meanwhile took the destination half written, with
    // nothing to tell it again. (After a failure too: part may be written.)
    larp_gpu::kernel_wrote(request.destination as usize, len);
    done.map(drop)
}

/// Zeroes `out` from `written` on (nothing when the bytes written fill it).
fn zero_rest(out: &mut [u8], written: usize) {
    if let Some(rest) = out.get_mut(written..) {
        rest.fill(0);
    }
}

/// Slots by the 2020 order, which the argument shapes at
/// the title's call sites match (0x18, 0x20, 0x30 and 0x40 are called).
static QUEUE_VTABLE: Methods<12> = Methods([
    missing::<0> as *const (),
    add_ref_instance::<Queue> as *const (),
    release::<Queue> as *const (),
    enqueue_request as *const (), // 0x18
    enqueue_status as *const (),  // 0x20
    missing::<5> as *const (),    // 0x28 (2020: fence signal)
    submit as *const (),          // 0x30
    missing::<7> as *const (),    // 0x38 (2020: cancel by tag)
    close as *const (),           // 0x40
    missing::<9> as *const (),    // 0x48 (2020: error event)
    missing::<10> as *const (),   // 0x50 (2020: error record)
    missing::<11> as *const (),   // 0x58 (2020: queue info)
]);

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "dstorage",
        dlls: &["xcrdapi.dll"],
        exports: vec![hle_export!(DStorageGetFactory)],
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    /// A title file request, from its opening to the bytes, by several
    /// workers at once: past the file cache, and through it once its file
    /// system is known to refuse the other.
    #[test]
    fn a_title_file_is_read_past_the_file_cache_by_every_worker() {
        let path = std::env::temp_dir().join(format!("zvkvi-title-{}.rpf", std::process::id()));
        let bytes: Vec<u8> = (0..3_000_123u32).map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes()[2]).collect();
        std::fs::write(&path, &bytes).unwrap();
        let wide: Vec<u16> = path.to_string_lossy().encode_utf16().chain([0]).collect();
        let mut opened: *mut c_void = std::ptr::null_mut();
        let iid = Guid::new(0, 0, 0, [0; 8]);
        assert_eq!(open_file(std::ptr::null_mut(), wide.as_ptr(), &iid, &mut opened), S_OK);
        // SAFETY: the object `open_file` made, released below.
        let entry = &unsafe { &*opened.cast::<Instance<File>>() }.state;
        let read_all = || {
            let source = opened as usize;
            std::thread::scope(|scope| {
                for worker in 0..6u64 {
                    let bytes = &bytes;
                    scope.spawn(move || {
                        for turn in 0..40u64 {
                            let len = [1usize, 4_096, 28_000, 65_536, 1_500_000][(turn % 5) as usize];
                            let at = (worker * 7_919 + turn * 104_729) % (bytes.len() - len) as u64;
                            let request = Request {
                                options: 0,
                                destination: std::ptr::null_mut(),
                                _page_offset: 0,
                                destination_size: len as u32,
                                source: source as *const c_void,
                                offset: at,
                                source_size: len as u32,
                                intermediate_size: 0,
                                tag: 0,
                                name: std::ptr::null(),
                            };
                            let mut out = vec![0; len];
                            read_from(&request, &mut out).unwrap();
                            assert!(out == bytes[at as usize..at as usize + len], "{len} bytes at {at}");
                        }
                    });
                }
            });
        };
        read_all();
        assert!(entry.readers.lock().unwrap().iter().all(|r| r.direct == direct::wanted()));
        assert!(!entry.readers.lock().unwrap().is_empty());
        entry.buffered.store(true, Ordering::Relaxed);
        read_all();
        assert!(entry.readers.lock().unwrap().iter().any(|r| !r.direct));
        assert!(!entry.reader().unwrap().direct);
        release::<File>(opened.cast());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn yield_switch_is_off_by_default_and_capped() {
        assert_eq!(yield_ms_for(None), 0);
        assert_eq!(yield_ms_for(Some("no")), 0);
        assert_eq!(yield_ms_for(Some(" 4 ")), 4);
        assert_eq!(yield_ms_for(Some("500")), 20);
    }

    #[test]
    fn reads_refused_for_want_of_a_resource_are_tried_again() {
        assert!(transient(&std::io::Error::from_raw_os_error(1450)));
        assert!(transient(&std::io::Error::from_raw_os_error(1455)));
        assert!(!transient(&std::io::Error::from_raw_os_error(2)));
        assert!(!transient(&std::io::Error::from_raw_os_error(38)));
        assert!(RETRY_WAITS.iter().sum::<u64>() < 2000);
    }

    /// A mip buffer's destination is written whole: what the request does
    /// not bring is zeros, whatever the buffer held before.
    #[test]
    fn the_rest_of_a_buffer_destination_is_zeroed() {
        let mut out = [0xA5u8; 16];
        zero_rest(&mut out, 10);
        assert_eq!(out[..10], [0xA5; 10]);
        assert_eq!(out[10..], [0; 6]);
        let mut full = [0xA5u8; 4];
        zero_rest(&mut full, 4);
        assert_eq!(full, [0xA5; 4]);
        zero_rest(&mut full, 9);
        assert_eq!(full, [0xA5; 4]);
    }

    #[test]
    fn dstorage_workers_are_capped_by_installed_memory() {
        assert_eq!(dstorage_workers_for(Some(12), 16), 4);
        assert_eq!(dstorage_workers_for(Some(15), 16), 6);
        assert_eq!(dstorage_workers_for(Some(16), 16), 6);
        assert_eq!(dstorage_workers_for(Some(17), 16), 6);
        assert_eq!(dstorage_workers_for(Some(23), 16), 6);
        assert_eq!(dstorage_workers_for(Some(24), 16), 6);
        assert_eq!(dstorage_workers_for(Some(25), 16), 8);
        assert_eq!(dstorage_workers_for(Some(31), 24), 8);
        assert_eq!(dstorage_workers_for(Some(32), 16), 8);
        assert_eq!(dstorage_workers_for(Some(63), 32), 8);
        assert_eq!(dstorage_workers_for(Some(128), 32), 8);
        assert_eq!(dstorage_workers_for(None, 12), 8);
        assert_eq!(dstorage_workers_for(Some(32), 10), 5);
        assert_eq!(dstorage_workers_for(Some(32), 8), 4);
        assert_eq!(dstorage_workers_for(Some(32), 7), 4);
        assert_eq!(dstorage_workers_for(Some(32), 6), 4);
        assert_eq!(dstorage_workers_for(Some(32), 4), 4);
        assert_eq!(dstorage_workers_for(Some(16), 0), 1);

        assert_eq!(staging_floor(Some(8)), 32 << 20);
        assert_eq!(staging_floor(Some(12)), 64 << 20);
        assert_eq!(staging_floor(Some(15)), 128 << 20);
        assert_eq!(staging_floor(Some(31)), 128 << 20);
    }

    fn test_lanes(staging: u64) -> Lanes {
        Lanes {
            lanes: HashMap::new(),
            next_id: 0,
            next_seq: 0,
            staged: 0,
            staging,
            starved: false,
            blocked: None,
            barrier_prio: false,
            barrier_overrides: 0,
            clock: [0; 4],
            now: 0,
            lane_now: [0; 4],
        }
    }

    fn test_req(source_size: u32, options: u64) -> Request {
        Request {
            options,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            destination_size: source_size,
            source: std::ptr::null(),
            offset: 0,
            source_size,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        }
    }

    fn push_read(lanes: &mut Lanes, id: u64, source_size: u32) {
        lanes
            .lanes
            .get_mut(&id)
            .unwrap()
            .unsubmitted
            .push(Command::Read(QueuedRequest::new(test_req(source_size, ZLIB)), None));
        lanes.submit(id);
    }

    fn push_status(lanes: &mut Lanes, id: u64) -> Status {
        let state = StatusArray::new(1, lanes.barrier_prio);
        assert!(state.begin(0));
        let array: Array = Instance::create(Object::new("dstorage status array", &STATUS_VTABLE), state).cast();
        let status = || Status { array, index: 0, submitted: Stamp::now() };
        let observer = status();
        add_ref_instance(array);
        lanes.lanes.get_mut(&id).unwrap().unsubmitted.push(Command::Status(status()));
        lanes.submit(id);
        observer
    }

    /// Lane 1 is the class's winner; lane 2 has `reads` reads, then a status.
    fn realtime_barrier(reads: usize, enabled: bool) -> (Lanes, Status) {
        let mut lanes = test_lanes(STAGING);
        lanes.barrier_prio = enabled;
        for id in [1, 2] {
            lanes.lanes.insert(id, Lane::new(2, 128));
        }
        push_read(&mut lanes, 1, 32);
        for _ in 0..reads {
            push_read(&mut lanes, 2, 32);
        }
        let status = push_status(&mut lanes, 2);
        (lanes, status)
    }

    #[test]
    fn barrier_priority_is_on_unless_asked_off() {
        for on in [None, Some(""), Some("1"), Some("junk")] {
            assert!(barrier_prio_for(on), "{on:?}");
        }
        for off in ["0", "off", "false", " NO "] {
            assert!(!barrier_prio_for(Some(off)), "{off}");
        }
    }

    #[test]
    fn the_first_pending_poll_is_stamped_once_a_use_even_when_a_poll_is_delayed() {
        let state = StatusArray::new(1, true);
        assert_eq!(state.result(0, || unreachable!()), S_OK);
        assert_eq!(state.result(1, || unreachable!()), E_INVALIDARG);
        assert!(!state.begin(1));
        assert!(state.begin(0));
        // The entry completes and is used again between the look and the stamp.
        let delayed = state.result(0, || {
            state.entries[0].store(S_OK, Ordering::Release);
            assert!(state.begin(0));
            10
        });
        assert_eq!(delayed, E_PENDING);
        assert_eq!(state.first_poll[0].load(Ordering::Relaxed) & 1, 1);
        assert_eq!(state.result(0, || 20), E_PENDING);
        assert_eq!(state.result(0, || unreachable!()), E_PENDING);
        assert_eq!(state.first_poll[0].load(Ordering::Relaxed), 20 << 1);
        state.entries[0].store(END_OF_FILE, Ordering::Release);
        assert_eq!(state.result(0, || unreachable!()), END_OF_FILE);
        let off = StatusArray::new(1, false);
        assert!(off.first_poll.is_empty() && off.begin(0));
        assert_eq!(off.result(0, || unreachable!()), E_PENDING);
    }

    #[test]
    fn a_polled_real_time_lane_goes_ahead_of_the_winner_at_once() {
        for (enabled, polled, reads, expected) in [
            (false, true, 1, 1),
            (true, false, 1, 1),
            (true, true, 1, 2),
            (true, true, 32, 2),
            (true, true, 40, 2),
        ] {
            let (mut lanes, status) = realtime_barrier(reads, enabled);
            // A read on the other side of the barrier.
            push_read(&mut lanes, 2, 32);
            assert_eq!(status.first_poll(), None);
            if polled {
                assert!(!is_complete(status.array, 0));
            }
            let job = lanes.start().unwrap();
            assert_eq!(job.lane, expected, "{enabled} {polled} {reads}");
            assert_eq!(lanes.barrier_overrides, u8::from(expected == 2));
            lanes.finish(&job, Ok(()));
        }
        // Another class's barrier is not favoured.
        for class in 0..REALTIME {
            let (mut lanes, status) = realtime_barrier(1, true);
            lanes.lanes.get_mut(&1).unwrap().class = class;
            assert!(!is_complete(status.array, 0));
            lanes.clock = [0; 4];
            lanes.clock[REALTIME] = 1;
            assert_eq!(lanes.start().unwrap().lane, 1);
        }
    }

    #[test]
    fn real_time_slots_drain_in_order_and_a_polled_synchronous_read_goes_at_once() {
        // The older slot (lane 1) keeps its turn ahead of a newer one (lane 2),
        // whatever it has started already.
        let mut lanes = test_lanes(1024);
        lanes.barrier_prio = true;
        for id in [1, 2, 3] {
            lanes.lanes.insert(id, Lane::new(2, 128));
        }
        for _ in 0..8 {
            push_read(&mut lanes, 1, 64);
        }
        let head = push_status(&mut lanes, 1);
        let first = lanes.start().unwrap();
        assert_eq!(first.lane, 1);
        lanes.finish(&first, Ok(()));
        push_read(&mut lanes, 2, 16);
        let second = lanes.start().unwrap();
        assert_eq!(second.lane, 1);
        lanes.finish(&second, Ok(()));

        // A small polled lane goes at once, also while the winner is polled.
        assert_eq!(head.state().result(0, || 10_000), E_PENDING);
        push_read(&mut lanes, 3, 16);
        let small = push_status(&mut lanes, 3);
        assert_eq!(small.state().result(0, || 10_000), E_PENDING);
        let ahead = lanes.start().unwrap();
        assert_eq!((ahead.lane, lanes.barrier_overrides), (3, 1));
        lanes.finish(&ahead, Ok(()));

        // So does a long one, but for every fourth turn, the winner's.
        for _ in 0..40 {
            push_read(&mut lanes, 3, 16);
        }
        let long = push_status(&mut lanes, 3);
        assert_eq!(long.state().result(0, || 10_000), E_PENDING);
        lanes.barrier_overrides = 0;
        for expected in [3, 3, 3, 1] {
            let job = lanes.start().unwrap();
            assert_eq!(job.lane, expected);
            lanes.finish(&job, Ok(()));
        }
        assert_eq!(lanes.barrier_overrides, 0);

        // Off: shares by bytes, as before.
        let mut shares = test_lanes(1024);
        for id in [1, 2] {
            shares.lanes.insert(id, Lane::new(2, 128));
        }
        for _ in 0..4 {
            push_read(&mut shares, 1, 64);
        }
        let first = shares.start().unwrap();
        assert_eq!(first.lane, 1);
        shares.finish(&first, Ok(()));
        push_read(&mut shares, 2, 16);
        let second = shares.start().unwrap();
        assert_eq!(second.lane, 2);
        shares.finish(&second, Ok(()));
    }

    #[test]
    fn the_winner_keeps_every_fourth_turn_and_nothing_is_lost() {
        let (mut lanes, status) = realtime_barrier(8, true);
        assert_eq!(status.state().result(0, || 20), E_PENDING);
        for expected in [2, 2, 2, 1] {
            let job = lanes.start().unwrap();
            assert_eq!(job.lane, expected);
            lanes.finish(&job, Ok(()));
        }
        assert_eq!(lanes.barrier_overrides, 0);
        assert_eq!(status_result(status.array, 0), E_PENDING);
        for _ in 0..5 {
            let job = lanes.start().unwrap();
            assert_eq!(job.lane, 2);
            lanes.finish(&job, Ok(()));
        }
        assert_eq!(status_result(status.array, 0), S_OK);
        assert!(lanes.start().is_none());
    }

    #[test]
    fn start_bypasses_head_of_line_blocking_across_lanes_and_allows_first_large_request() {
        let mut lanes = test_lanes(16 << 20);
        lanes.lanes.insert(1, Lane::new(1, 8));
        lanes.lanes.insert(2, Lane::new(0, 8));

        // First large request (> staging) is still allowed when staged == 0.
        push_read(&mut lanes, 1, 20 << 20);
        let mut large = lanes.start().expect("first large request allowed");
        assert_eq!(large.lane, 1);
        assert_eq!(lanes.staged, 20 << 20);
        lanes.release_staging(&mut large);
        assert_eq!(lanes.staged, 0);
        assert_eq!(large.staging, 0);
        lanes.finish(&large, Ok(()));
        assert_eq!(lanes.staged, 0);

        // Hold 10 MiB in flight; high-priority lane 1 wants 12 MiB (doesn't fit),
        // normal-priority lane 2 wants 4 MiB (fits) -> lane 2 starts instead of HoL blocking.
        push_read(&mut lanes, 2, 10 << 20);
        let hold = lanes.start().expect("10 MiB request fits");
        assert_eq!(lanes.staged, 10 << 20);

        push_read(&mut lanes, 1, 12 << 20);
        push_read(&mut lanes, 2, 4 << 20);

        let small = lanes.start().expect("smaller lane 2 request bypasses HoL");
        assert_eq!(small.lane, 2);
        assert_eq!(lanes.staged, 14 << 20);
        assert!(!lanes.starved);

        // Now only lane 1's 12 MiB remains and doesn't fit -> starved.
        assert!(lanes.start().is_none());
        assert!(lanes.starved);

        lanes.finish(&hold, Ok(()));
        lanes.finish(&small, Ok(()));
        assert_eq!(lanes.staged, 0);
        let now_fits = lanes.start().expect("lane 1 fits once staging freed");
        assert_eq!(now_fits.lane, 1);
        lanes.finish(&now_fits, Ok(()));
    }

    #[test]
    fn start_prevents_hol_starvation_under_sustained_small_requests() {
        // 1. Sustained stream of small requests while a holding job keeps staging > 0.
        let mut lanes = test_lanes(16 << 20);
        lanes.lanes.insert(1, Lane::new(1, 32));
        lanes.lanes.insert(2, Lane::new(0, 64));

        push_read(&mut lanes, 2, 10 << 20);
        let hold = lanes.start().expect("10 MiB hold starts");
        assert_eq!(lanes.staged, 10 << 20);

        push_read(&mut lanes, 1, 12 << 20);
        for _ in 0..8 {
            push_read(&mut lanes, 2, 2 << 20);
        }

        let mut bypasses = 0usize;
        for _ in 0..(MAX_HOL_BYPASS + 4) {
            if let Some(job) = lanes.start() {
                assert_eq!(job.lane, 2, "only small fitting requests may bypass hold");
                bypasses += 1;
                lanes.finish(&job, Ok(()));
                push_read(&mut lanes, 2, 2 << 20);
            } else {
                assert!(lanes.starved);
                break;
            }
        }
        assert_eq!(bypasses, MAX_HOL_BYPASS);

        lanes.finish(&hold, Ok(()));
        assert_eq!(lanes.staged, 0);
        let large = lanes
            .start()
            .expect("blocked large winner starts immediately after drain");
        assert_eq!(large.lane, 1);
        assert_eq!(large.staging, 12 << 20);
        lanes.finish(&large, Ok(()));

        // 2. Partial drain where hold finishes while a 6 MiB bypass stays in flight:
        //    subsequent 6 MiB requests cannot keep staged >= 6 MiB forever.
        let mut lanes = test_lanes(16 << 20);
        lanes.lanes.insert(1, Lane::new(1, 32));
        lanes.lanes.insert(2, Lane::new(0, 64));

        push_read(&mut lanes, 2, 8 << 20);
        let hold = lanes.start().expect("8 MiB hold starts");
        push_read(&mut lanes, 1, 12 << 20);
        push_read(&mut lanes, 2, 6 << 20);
        push_read(&mut lanes, 2, 6 << 20);

        let mut in_flight = lanes.start().expect("first 6 MiB bypasses hold");
        assert_eq!(in_flight.lane, 2);
        lanes.finish(&hold, Ok(()));
        assert_eq!(lanes.staged, 6 << 20);

        let mut total_bypasses = 1usize;
        for _ in 0..MAX_HOL_BYPASS {
            push_read(&mut lanes, 2, 6 << 20);
            if let Some(next) = lanes.start() {
                assert_eq!(next.lane, 2);
                total_bypasses += 1;
                lanes.finish(&in_flight, Ok(()));
                in_flight = next;
            } else {
                assert!(lanes.starved);
                break;
            }
        }
        assert_eq!(total_bypasses, MAX_HOL_BYPASS);
        assert!(lanes.start().is_none());
        assert!(lanes.starved);

        lanes.finish(&in_flight, Ok(()));
        assert_eq!(lanes.staged, 0);
        let large = lanes
            .start()
            .expect("12 MiB winner starts once remaining bypass drains");
        assert_eq!(large.lane, 1);
        lanes.finish(&large, Ok(()));

        // 3. Oversized winner (> staging) still starts at staged == 0 even with small stream.
        let mut lanes = test_lanes(16 << 20);
        lanes.lanes.insert(1, Lane::new(1, 32));
        lanes.lanes.insert(2, Lane::new(0, 64));

        push_read(&mut lanes, 2, 10 << 20);
        let hold = lanes.start().expect("10 MiB hold starts");
        push_read(&mut lanes, 1, 20 << 20);
        for _ in 0..8 {
            push_read(&mut lanes, 2, 2 << 20);
        }

        for _ in 0..MAX_HOL_BYPASS {
            let job = lanes.start().expect("bypass within budget");
            assert_eq!(job.lane, 2);
            lanes.finish(&job, Ok(()));
            push_read(&mut lanes, 2, 2 << 20);
        }
        assert!(lanes.start().is_none());
        assert!(lanes.starved);

        lanes.finish(&hold, Ok(()));
        assert_eq!(lanes.staged, 0);
        let oversized = lanes
            .start()
            .expect("oversized request starts when staged == 0");
        assert_eq!(oversized.lane, 1);
        assert_eq!(lanes.staged, 20 << 20);
        lanes.finish(&oversized, Ok(()));

        let resumed = lanes
            .start()
            .expect("small stream resumes once oversized finishes");
        assert_eq!(resumed.lane, 2);
        lanes.finish(&resumed, Ok(()));
    }
}
