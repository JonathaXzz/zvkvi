//! The decoded-result store: the bytes a BCPack request with a file source
//! decoded to, kept across runs so that the same request again is a read
//! of the store and a copy, with no inflate and no BCPack decode.
//!
//! An entry is keyed by what decides its bytes: the file as the title
//! opened it (its path, size and modification time), the source offset and
//! size, the size between the zlib and BCPack stages (with zlib), the
//! options' decoding bits and the destination size. A request from a
//! memory source is never served, and a decode that failed is never
//! stored.
//!
//! Two files in `dstorage` of the cache: `data.bin`, records appended one
//! after another (magic, path length, key, path, decoded bytes), and
//! `index.bin`, one fixed record per entry (key, where its data record
//! starts, its lengths, the decoded bytes' CRC-32, the record's own CRC-32),
//! written after the data record. Both start with the store's identity: a
//! magic and the BLAKE3 of the store's format, the BCPack decoder's source
//! and tables, and this module's sources; another identity empties both.
//! At the start the index is read whole: a record whose CRC fails or that
//! points past the data is ignored, a torn record at the end and data no
//! record names (a run killed while writing) are cut off. A hit reads the
//! record and checks its magic, key, path and CRC before it is served; one
//! that fails is dropped from the index and decoded again.
//!
//! Entries are written by one thread from a queue of at most 256 MiB of
//! decoded bytes; a result that does not fit is not stored (counted). The
//! store stops taking entries at `LARP_DSTORAGE_CACHE_GB` of data
//! (256 by default). ZvkVI: unset, the default is also held to what the
//! store already has plus half of the disk's free space at the start
//! ([`disk_cap`]), so a long session never fills the system drive.
//!
//! ZvkVI: with `LARP_DSTORAGE_STORE_ZLIB=1`, zlib requests (the 64 KiB
//! records of the archives, by far most of what the title streams) are kept
//! as well when the title's files lie on another disk than the store. On a
//! SATA SSD those reads come at some 100 MB/s in the title's sizes, ten times
//! under an NVMe drive. Off by default: writing and reading them back beside
//! the page file stopped an NVMe disk without memory of its own every few
//! seconds, which was worse than the slow disk. The idea is
//! VIctory Bogdy's (`BOGDY_DSTORAGE_STORE_ZLIB`) and VODKA 0.9's (GPL-3.0).
//! They have a budget of their own, `LARP_DSTORAGE_ZLIB_GB` (40 by default,
//! never past half of what the cap leaves); past it nothing more of them is
//! kept, what is there still serves. The writer keeps to [`WRITE_MB_S`]; a
//! result its queue has no room for is stored at a later read of it.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fs::OpenOptions;
use std::hash::{BuildHasherDefault, Hasher};
use std::os::windows::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use super::{BCPACK, MEMORY_SOURCE, Request, ZLIB};

/// `LARP_DSTORAGE_CACHE_CHECK=1`, diagnostics builds: a hit is decoded
/// as well and the two compared.
pub(crate) fn check() -> bool {
    static CHECK: OnceLock<bool> = OnceLock::new();
    cfg!(feature = "diagnostics")
        && *CHECK.get_or_init(|| std::env::var_os("LARP_DSTORAGE_CACHE_CHECK").is_some_and(|v| v == "1"))
}

const MAGIC: &[u8; 16] = b"larp dstorage\0\0\0";
/// The layout of the two files.
const FORMAT: u32 = 1;
/// Magic and identity.
const HEADER: u64 = 48;
const KEY: usize = 48;
/// Key, data offset, path length, decoded length, decoded CRC, own CRC.
const INDEX_RECORD: usize = KEY + 8 + 4 + 4 + 4 + 4;
const RECORD_MAGIC: u32 = u32::from_le_bytes(*b"LDSR");
/// Magic, path length, key.
const RECORD_HEAD: usize = 4 + 4 + KEY;
/// Decoded bytes waiting for the writer.
/// (ZvkVI: 64 MiB, was 256: at [`WRITE_MB_S`] more would only sit in RAM.)
const QUEUE_BYTES: u64 = 64 << 20;
const DEFAULT_CAP_GB: u64 = 256;
/// Data records of zlib requests kept by default.
const DEFAULT_ZLIB_GB: u64 = 40;
/// zlib requests that decode to less are not kept: the record around them
/// and the index entry cost more than the read they save.
const ZLIB_MIN_BYTES: u32 = 16 << 10;
/// Bytes of the queue zlib results may fill; the rest is BCPack's, whose
/// decode costs far more.
const ZLIB_QUEUE_BYTES: u64 = 32 << 20;
/// Megabytes a second the writer puts on the disk at most
/// (`LARP_DSTORAGE_WRITE_MB_S`, 0 for no limit). Written as they came, the
/// zlib results were some 55 MB/s while the city streamed in, and the disk
/// then stopped every read on it, this store's and the page file's, for 50 to
/// 165 ms every few seconds: the whole game stopped with it (22 GB in seven
/// minutes, 21 December 2026). Measured beside 190 MB/s of reads on an NVMe
/// drive: 24 such stops in 40 s at 60 MB/s, none past 15 ms in 45 s at 8.
const WRITE_MB_S: u64 = 8;
/// Largest thread-local read/write scratch buffer retained between requests.
const SCRATCH_RETAIN_CAP: usize = 8 << 20;
/// Payloads up to this size are merged with their record header into one write.
const WRITE_MERGE_MAX: usize = 16 << 10;
/// Records read per chunk when loading `index.bin` at startup (~64 KiB).
const INDEX_CHUNK_RECORDS: usize = (64 << 10) / INDEX_RECORD;

const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;

/// Not opened yet, being read, serving, or failed to open (nothing served
/// or stored).
const OFF: u8 = 0;
const LOADING: u8 = 1;
const READY: u8 = 2;
const FAILED: u8 = 3;
static STATE: AtomicU8 = AtomicU8::new(OFF);
/// Cleared when a write fails or the cap is reached: nothing more is stored.
static WRITING: AtomicBool = AtomicBool::new(true);
static FULL: AtomicBool = AtomicBool::new(false);
/// The zlib requests' budget is used: no more of them are stored.
static ZLIB_FULL: AtomicBool = AtomicBool::new(false);
static PENDING: AtomicU64 = AtomicU64::new(0);

// Counts since the last report (the last two are the store's size).
static HITS: AtomicU64 = AtomicU64::new(0);
static HIT_BYTES: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
static BAD: AtomicU64 = AtomicU64::new(0);
static MEMORY: AtomicU64 = AtomicU64::new(0);
static UNREADY: AtomicU64 = AtomicU64::new(0);
static UNKNOWN_FILE: AtomicU64 = AtomicU64::new(0);
static STORED: AtomicU64 = AtomicU64::new(0);
static STORED_BYTES: AtomicU64 = AtomicU64::new(0);
static DUPLICATES: AtomicU64 = AtomicU64::new(0);
static DROPPED: AtomicU64 = AtomicU64::new(0);
static OVER_CAP: AtomicU64 = AtomicU64::new(0);
static CHECKED: AtomicU64 = AtomicU64::new(0);
static DIFFERENT: AtomicU64 = AtomicU64::new(0);
static ENTRIES: AtomicU64 = AtomicU64::new(0);
static DATA_END: AtomicU64 = AtomicU64::new(0);
/// Serial number of the volume the store is on (0: unknown).
static VOLUME: AtomicU32 = AtomicU32::new(0);
/// Every hit since the start, and its decoded bytes ([`served`]).
static SERVED: AtomicU64 = AtomicU64::new(0);
static SERVED_BYTES: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct KeyHasher(u64);

impl Hasher for KeyHasher {
    #[inline]
    fn finish(&self) -> u64 {
        let mut h = self.0;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0.rotate_left(5) ^ i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
}

/// A request key as the index holds it: 128 bits of the 48 bytes, which
/// halves the index in memory (hundreds of thousands of zlib records). The
/// record on disk has the whole key and is checked against it, so two keys
/// with one id cost a decode and never serve each other's bytes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Id(u64, u64);

type IndexMap = HashMap<Id, Loc, BuildHasherDefault<KeyHasher>>;

struct Store {
    data: PathBuf,
    cap: u64,
    /// The zlib requests' part of the cap, and what they hold of it.
    zlib_cap: u64,
    zlib_held: AtomicU64,
    /// By the request key's [`Id`]: where the entry's data record is.
    index: RwLock<IndexMap>,
    queue: Mutex<VecDeque<Entry>>,
    wake: Condvar,
}

impl Store {
    fn new(dir: &Path, cap: u64) -> Self {
        Self {
            data: dir.join("data.bin"),
            cap,
            zlib_cap: zlib_cap(cap, std::env::var("LARP_DSTORAGE_ZLIB_GB").ok().as_deref()),
            zlib_held: AtomicU64::new(0),
            index: RwLock::new(IndexMap::default()),
            queue: Mutex::new(VecDeque::new()),
            wake: Condvar::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Loc {
    offset: u64,
    path_len: u32,
    len: u32,
    crc: u32,
}

impl Loc {
    fn record_len(&self) -> u64 {
        (RECORD_HEAD + self.path_len as usize + self.len as usize) as u64
    }
}

struct Entry {
    key: Key,
    path: Box<str>,
    bytes: Kept,
}

static STORE: OnceLock<Store> = OnceLock::new();

/// The default cap on a disk with `free` bytes left while the store holds
/// `held`: what it has plus half of the rest, never above `default`, and at
/// least 4 GiB when that much is free.
fn disk_cap(default: u64, held: u64, free: u64) -> u64 {
    let room = held.saturating_add(free / 2).max((4u64 << 30).min(free));
    default.min(room)
}

/// The zlib requests' budget under a store of `cap` bytes: what is asked in
/// GB, else the default, which leaves BCPack at least half of the store.
fn zlib_cap(cap: u64, asked: Option<&str>) -> u64 {
    match asked.and_then(|v| v.trim().parse::<u64>().ok()) {
        Some(gb) => gb.saturating_mul(1 << 30).min(cap),
        None => (DEFAULT_ZLIB_GB << 30).min(cap / 2),
    }
}

/// The serial number of the volume `file` is on; 0 when Windows does not say.
fn volume_of(file: &std::fs::File) -> u32 {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: an open handle and a local the call fills.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return 0;
    }
    info.dwVolumeSerialNumber
}

/// `LARP_DSTORAGE_STORE_ZLIB`: whether zlib requests are kept (not unless asked).
fn zlib_asked() -> Option<bool> {
    static ASKED: OnceLock<Option<bool>> = OnceLock::new();
    *ASKED.get_or_init(|| parse_switch(std::env::var("LARP_DSTORAGE_STORE_ZLIB").ok().as_deref()))
}

fn parse_switch(raw: Option<&str>) -> Option<bool> {
    match raw?.trim().to_ascii_lowercase().as_str() {
        "1" | "on" | "true" | "yes" => Some(true),
        "0" | "off" | "false" | "no" => Some(false),
        _ => None,
    }
}

/// Whether the zlib requests of a file on volume `file` are kept by a store
/// on volume `store` (0: unknown, which counts as the same disk): only when
/// asked, and never on the disk the title reads them from.
fn keeps_zlib(asked: Option<bool>, file: u32, store: u32) -> bool {
    asked == Some(true) && file != 0 && store != 0 && file != store
}

/// Requests served since the start and the bytes they decoded to.
pub(crate) fn served() -> (u64, u64) {
    (SERVED.load(Relaxed), SERVED_BYTES.load(Relaxed))
}

/// Bytes of the data file, what this run stored included.
pub(crate) fn held() -> u64 {
    DATA_END.load(Relaxed)
}

/// Free bytes on the volume of `dir` (or of its nearest existing parent).
fn free_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let mut at = dir;
    while !at.exists() {
        at = at.parent()?;
    }
    let wide: Vec<u16> = at.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    // SAFETY: a NUL-terminated path; the out pointer is a local.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

fn parse_cap_bytes(raw: Option<&str>) -> u64 {
    raw.and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_CAP_GB)
        .saturating_mul(1 << 30)
}

/// Keeps decoded results in `dir` (a folder of the cache) across runs. The
/// store is read on a thread of its own; until it is, nothing is served.
pub(crate) fn open(dir: PathBuf) {
    let asked = std::env::var("LARP_DSTORAGE_CACHE_GB").ok();
    let mut cap = parse_cap_bytes(asked.as_deref());
    if asked.as_deref().map(str::trim).is_none_or(|v| v.parse::<u64>().is_err()) {
        let held = std::fs::metadata(dir.join("data.bin")).map_or(0, |m| m.len());
        if let Some(free) = free_bytes(&dir) {
            let limit = disk_cap(cap, held, free);
            if limit < cap {
                tracing::info!(
                    cap_gb = limit >> 30,
                    held_gb = held >> 30,
                    free_gb = free >> 30,
                    "dstorage store: capped by the disk's free space (LARP_DSTORAGE_CACHE_GB sets it)"
                );
            }
            cap = limit;
        }
    }
    let store = Store::new(&dir, cap);
    if STORE.set(store).is_err() {
        return;
    }
    STATE.store(LOADING, Release);
    let started = std::thread::Builder::new()
        .name("dstorage store".into())
        .spawn(move || {
            let Some(store) = STORE.get() else { return };
            // Hashing and writing what the workers decoded is never worth a
            // frame: the title's threads and the workers come first.
            // SAFETY: the pseudo-handle of this thread.
            unsafe {
                use windows_sys::Win32::System::Threading::{
                    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
                };
                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            match load(store, &dir) {
                Ok(files) => {
                    STATE.store(READY, Release);
                    write(store, files);
                }
                Err(error) => {
                    STATE.store(FAILED, Release);
                    tracing::warn!(dir = %dir.display(), %error, "dstorage store: cannot be opened; nothing is stored or served");
                }
            }
        });
    if started.is_err() {
        STATE.store(FAILED, Release);
    }
}

/// The store's identity: its format and the decoder (its source and
/// tables), which fix an entry's bytes. A change to what a key means or
/// to the stages before the decoder (`super::unpacked_source`) raises
/// [`FORMAT`].
fn identity() -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(&FORMAT.to_le_bytes());
    for part in larp_formats::bcpack::IDENTITY {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    // the A/B switch changes what the decoder writes for BC7
    hash.update(&[u8::from(larp_formats::bcpack::old_bc7_reading())]);
    *hash.finalize().as_bytes()
}

/// The open data and index files and where each ends.
struct Files {
    data: std::fs::File,
    index: std::fs::File,
    data_end: u64,
    index_end: u64,
}

fn read_all_at(file: &std::fs::File, mut out: &mut [u8], mut at: u64) -> std::io::Result<()> {
    while !out.is_empty() {
        match file.seek_read(out, at)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            n => {
                out = &mut out[n..];
                at += n as u64;
            }
        }
    }
    Ok(())
}

fn write_all_at(file: &std::fs::File, mut bytes: &[u8], mut at: u64) -> std::io::Result<()> {
    while !bytes.is_empty() {
        match file.seek_write(bytes, at)? {
            0 => return Err(std::io::ErrorKind::WriteZero.into()),
            n => {
                bytes = &bytes[n..];
                at += n as u64;
            }
        }
    }
    Ok(())
}

/// Opens the two files (emptied if another identity made them) and reads
/// the index.
fn load(store: &Store, dir: &Path) -> std::io::Result<Files> {
    let open = |name: &str| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            // A second process does not write the same store.
            .share_mode(FILE_SHARE_READ)
            .open(dir.join(name))
    };
    let (data, index) = (open("data.bin")?, open("index.bin")?);
    VOLUME.store(volume_of(&data), Relaxed);
    let mut header = [0u8; HEADER as usize];
    header[..16].copy_from_slice(MAGIC);
    header[16..].copy_from_slice(&identity());
    let ours = |file: &std::fs::File| {
        let mut found = [0u8; HEADER as usize];
        read_all_at(file, &mut found, 0).is_ok() && found == header
    };
    if !(ours(&data) && ours(&index)) {
        let had = data.metadata()?.len();
        data.set_len(0)?;
        index.set_len(0)?;
        write_all_at(&data, &header, 0)?;
        write_all_at(&index, &header, 0)?;
        tracing::info!(
            dir = %dir.display(),
            emptied_mb = had >> 20,
            "dstorage store: new (another decoder, format or none before)"
        );
        return Ok(Files {
            data,
            index,
            data_end: HEADER,
            index_end: HEADER,
        });
    }
    let data_len = data.metadata()?.len();
    let index_len = index.metadata()?.len();
    let whole = (index_len - HEADER) as usize / INDEX_RECORD;
    let mut map = IndexMap::with_capacity_and_hasher(whole, Default::default());
    let (mut data_end, mut bad, mut zlib) = (HEADER, 0u64, 0u64);
    let mut chunk = vec![0u8; INDEX_CHUNK_RECORDS.min(whole.max(1)) * INDEX_RECORD];
    let mut remaining = whole;
    let mut at = HEADER;
    while remaining > 0 {
        let take = remaining.min(INDEX_CHUNK_RECORDS);
        let bytes = take * INDEX_RECORD;
        read_all_at(&index, &mut chunk[..bytes], at)?;
        for record in chunk[..bytes].chunks_exact(INDEX_RECORD) {
            let word = |off: usize| u32::from_le_bytes(record[off..off + 4].try_into().unwrap_or_default());
            let own = word(INDEX_RECORD - 4);
            let loc = Loc {
                offset: u64::from_le_bytes(record[KEY..KEY + 8].try_into().unwrap_or_default()),
                path_len: word(KEY + 8),
                len: word(KEY + 12),
                crc: word(KEY + 16),
            };
            if zlib_rs::crc32::crc32(0, &record[..INDEX_RECORD - 4]) != own
                || loc.offset < HEADER
                || loc.offset.saturating_add(loc.record_len()) > data_len
            {
                bad += 1;
                continue;
            }
            let key = Key(record[..KEY].try_into().unwrap_or([0; KEY]));
            // A later record of a key (one stored again after a bad read) wins.
            map.insert(key.id(), loc);
            if key.zlib_only() {
                zlib += loc.record_len();
            }
            data_end = data_end.max(loc.offset + loc.record_len());
        }
        remaining -= take;
        at += bytes as u64;
    }
    let index_end = HEADER + (whole * INDEX_RECORD) as u64;
    if index_len > index_end {
        index.set_len(index_end)?;
    }
    if data_len > data_end {
        data.set_len(data_end)?;
    }
    ENTRIES.store(map.len() as u64, Relaxed);
    DATA_END.store(data_end, Relaxed);
    store.zlib_held.store(zlib, Relaxed);
    tracing::info!(
        dir = %dir.display(),
        entries = map.len(),
        mb = data_end >> 20,
        zlib_mb = zlib >> 20,
        zlib_cap_gb = store.zlib_cap >> 30,
        cap_gb = store.cap >> 30,
        bad_records = bad,
        torn_index_bytes = index_len - index_end,
        unindexed_data_bytes = data_len - data_end,
        "dstorage store: read"
    );
    *store.index.write().unwrap_or_else(|e| e.into_inner()) = map;
    Ok(Files {
        data,
        index,
        data_end,
        index_end,
    })
}

enum WriteOutcome {
    Stored,
    Duplicate,
    OverCap,
    /// A zlib result past the budget of its kind ([`Store::zlib_cap`]).
    OverZlibCap,
    Oversized,
}

/// Appends one entry to `files` and publishes it into `store.index`, reusing
/// `write_buf` across calls to avoid per-entry heap allocations and extra
/// `seek_write` syscalls.
fn append_entry(
    store: &Store,
    files: &mut Files,
    entry: &Entry,
    write_buf: &mut Vec<u8>,
) -> std::io::Result<WriteOutcome> {
    if store.index.read().unwrap_or_else(|e| e.into_inner()).contains_key(&entry.key.id()) {
        return Ok(WriteOutcome::Duplicate);
    }
    let bytes = &entry.bytes.0;
    let (Ok(path_len), Ok(len)) = (u32::try_from(entry.path.len()), u32::try_from(bytes.len())) else {
        return Ok(WriteOutcome::Oversized);
    };
    let loc = Loc {
        offset: files.data_end,
        path_len,
        len,
        crc: zlib_rs::crc32::crc32(0, bytes),
    };
    if files.data_end.saturating_add(loc.record_len()) > store.cap {
        return Ok(WriteOutcome::OverCap);
    }
    let zlib = entry.key.zlib_only();
    if zlib && store.zlib_held.load(Relaxed).saturating_add(loc.record_len()) > store.zlib_cap {
        return Ok(WriteOutcome::OverZlibCap);
    }
    let head_len = RECORD_HEAD + entry.path.len();
    let merge = bytes.len() <= WRITE_MERGE_MAX;
    write_buf.clear();
    write_buf.reserve(if merge { head_len + bytes.len() } else { head_len });
    write_buf.extend_from_slice(&RECORD_MAGIC.to_le_bytes());
    write_buf.extend_from_slice(&loc.path_len.to_le_bytes());
    write_buf.extend_from_slice(&entry.key.0);
    write_buf.extend_from_slice(entry.path.as_bytes());
    if merge {
        write_buf.extend_from_slice(bytes);
    }
    let mut record = [0u8; INDEX_RECORD];
    record[..KEY].copy_from_slice(&entry.key.0);
    record[KEY..KEY + 8].copy_from_slice(&loc.offset.to_le_bytes());
    record[KEY + 8..KEY + 12].copy_from_slice(&loc.path_len.to_le_bytes());
    record[KEY + 12..KEY + 16].copy_from_slice(&loc.len.to_le_bytes());
    record[KEY + 16..KEY + 20].copy_from_slice(&loc.crc.to_le_bytes());
    let own = zlib_rs::crc32::crc32(0, &record[..INDEX_RECORD - 4]);
    record[INDEX_RECORD - 4..].copy_from_slice(&own.to_le_bytes());

    if merge {
        write_all_at(&files.data, write_buf, loc.offset)?;
    } else {
        write_all_at(&files.data, write_buf, loc.offset)?;
        write_all_at(&files.data, bytes, loc.offset + head_len as u64)?;
    }
    write_all_at(&files.index, &record, files.index_end)?;
    if write_buf.capacity() > SCRATCH_RETAIN_CAP {
        *write_buf = Vec::new();
    }
    files.data_end += loc.record_len();
    files.index_end += INDEX_RECORD as u64;
    let entries = {
        let mut index = store.index.write().unwrap_or_else(|e| e.into_inner());
        index.insert(entry.key.id(), loc);
        index.len()
    };
    if zlib {
        store.zlib_held.fetch_add(loc.record_len(), Relaxed);
    }
    STORED.fetch_add(1, Relaxed);
    STORED_BYTES.fetch_add(u64::from(loc.len), Relaxed);
    ENTRIES.store(entries as u64, Relaxed);
    DATA_END.store(files.data_end, Relaxed);
    Ok(WriteOutcome::Stored)
}

/// `LARP_DSTORAGE_WRITE_MB_S` in bytes a second; `None` for no limit.
fn write_rate(asked: Option<&str>) -> Option<u64> {
    let mb = asked.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(WRITE_MB_S);
    (mb != 0).then(|| mb.saturating_mul(1_000_000))
}

/// Holds the writer to [`write_rate`]: after each record, the time its bytes
/// take at that rate, counted from the last record's own. Time without
/// anything to write is not saved up, so there is no burst after it.
struct Pace {
    rate: Option<u64>,
    free_at: Option<Instant>,
}

impl Pace {
    fn new(rate: Option<u64>) -> Self {
        Self { rate, free_at: None }
    }

    /// `bytes` were written at `now`: how long to write nothing more.
    fn wrote(&mut self, bytes: u64, now: Instant) -> Duration {
        let Some(rate) = self.rate else { return Duration::ZERO };
        let took = Duration::from_micros(bytes.saturating_mul(1_000_000) / rate);
        let free_at = self.free_at.filter(|&t| t > now).unwrap_or(now) + took;
        self.free_at = Some(free_at);
        free_at - now
    }
}

/// The writer: appends each queued entry not already stored, data record
/// first, then its index record, then makes it visible, no faster than
/// [`WRITE_MB_S`]. Stops cleanly after any write error so late-enqueued
/// entries do not overwrite or spam logs.
fn write(store: &Store, mut files: Files) {
    let mut write_buf = Vec::new();
    let mut pace = Pace::new(write_rate(std::env::var("LARP_DSTORAGE_WRITE_MB_S").ok().as_deref()));
    loop {
        let entry = {
            let mut queue = store.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if !WRITING.load(Acquire) {
                    queue.clear();
                    return;
                }
                match queue.pop_front() {
                    Some(entry) => break entry,
                    None => queue = store.wake.wait(queue).unwrap_or_else(|e| e.into_inner()),
                }
            }
        };
        match append_entry(store, &mut files, &entry, &mut write_buf) {
            Ok(WriteOutcome::Stored) => {
                let bytes = entry.bytes.0.len() as u64;
                // Its room in the queue is given back before the wait.
                drop(entry);
                std::thread::sleep(pace.wrote(bytes, Instant::now()));
            }
            Ok(WriteOutcome::Duplicate) => {
                DUPLICATES.fetch_add(1, Relaxed);
            }
            Ok(WriteOutcome::OverCap) => {
                if !FULL.swap(true, Relaxed) {
                    tracing::debug!(
                        cap_gb = store.cap >> 30,
                        "dstorage store: full (LARP_DSTORAGE_CACHE_GB); nothing more is stored"
                    );
                }
                OVER_CAP.fetch_add(1, Relaxed);
            }
            Ok(WriteOutcome::OverZlibCap) => {
                if !ZLIB_FULL.swap(true, Relaxed) {
                    tracing::info!(
                        cap_gb = store.zlib_cap >> 30,
                        "dstorage store: the zlib records' budget is used (LARP_DSTORAGE_ZLIB_GB); no more of them are stored, those there still serve"
                    );
                }
                OVER_CAP.fetch_add(1, Relaxed);
            }
            Ok(WriteOutcome::Oversized) => {
                DROPPED.fetch_add(1, Relaxed);
            }
            Err(error) => {
                tracing::warn!(%error, "dstorage store: a write failed; nothing more is stored in this run");
                let mut queue = store.queue.lock().unwrap_or_else(|e| e.into_inner());
                WRITING.store(false, Release);
                queue.clear();
                return;
            }
        }
    }
}

/// A file the title opened, as the store tells it apart: its path as the
/// title gave it (lower case), its size and its modification time.
pub(crate) struct FileId {
    path: Box<str>,
    path_hash: u64,
    size: u64,
    time: u64,
    /// Serial number of the volume it is on (0: unknown); not in the key.
    volume: u32,
}

impl FileId {
    /// The file's name, without its folders (as the path was lowered).
    pub(super) fn basename(&self) -> Option<&str> {
        self.path.rsplit(['/', '\\']).next().filter(|name| !name.is_empty())
    }

    pub(crate) fn of(path: &str, file: &std::fs::File) -> Option<FileId> {
        let meta = file.metadata().ok()?;
        let path: Box<str> = path.to_lowercase().into();
        Some(FileId {
            path_hash: fnv(path.as_bytes()),
            path,
            size: meta.file_size(),
            time: meta.last_write_time(),
            volume: volume_of(file),
        })
    }
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// What decides a request's decoded bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key([u8; KEY]);

impl Key {
    /// Two hashes of the key's words that share no step.
    fn id(&self) -> Id {
        let (mut a, mut b) = (0x243f_6a88_85a3_08d3u64, 0x1319_8a2e_0370_7344u64);
        for chunk in self.0.chunks_exact(8) {
            let w = u64::from_le_bytes(chunk.try_into().unwrap_or_default());
            a = (a.rotate_left(5) ^ w).wrapping_mul(0x517c_c1b7_2722_0a95);
            b = (b ^ w).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            b ^= b >> 29;
        }
        Id(a, b)
    }

    /// A request with zlib and no BCPack.
    fn zlib_only(&self) -> bool {
        u32::from_le_bytes(self.0[44..48].try_into().unwrap_or_default()) == ZLIB as u32
    }

    fn of(file: &FileId, request: &Request) -> Key {
        let mut key = [0u8; KEY];
        let decoding = request.options & (ZLIB | BCPACK);
        let intermediate = if decoding & ZLIB != 0 { request.intermediate_size } else { 0 };
        let words = [file.path_hash, file.size, file.time, request.offset];
        for (i, w) in words.iter().enumerate() {
            key[i * 8..i * 8 + 8].copy_from_slice(&w.to_le_bytes());
        }
        let small = [request.source_size, intermediate, request.destination_size, decoding as u32];
        for (i, w) in small.iter().enumerate() {
            key[32 + i * 4..36 + i * 4].copy_from_slice(&w.to_le_bytes());
        }
        Key(key)
    }
}

/// A request the store could serve or keep.
pub(crate) struct Wanted<'a> {
    key: Key,
    file: &'a FileId,
}

/// The store's interest in a request: a BCPack request (with or without
/// zlib) from a file the store can tell apart, while the store is open, and
/// zlib alone from a file on another disk than the store's (module comment).
/// On the store's own disk a zlib hit would read more bytes than the source
/// it saves.
pub(crate) fn wanted<'a>(request: &Request, file: Option<&'a FileId>) -> Option<Wanted<'a>> {
    if request.options & BCPACK == 0 {
        if request.options != ZLIB || request.destination_size < ZLIB_MIN_BYTES {
            return None;
        }
        let file = file?;
        if !keeps_zlib(zlib_asked(), file.volume, VOLUME.load(Relaxed)) {
            return None;
        }
    }
    match STATE.load(Acquire) {
        LOADING | READY => {}
        _ => return None,
    }
    if request.options & MEMORY_SOURCE != 0 {
        MEMORY.fetch_add(1, Relaxed);
        return None;
    }
    let Some(file) = file else {
        UNKNOWN_FILE.fetch_add(1, Relaxed);
        return None;
    };
    Some(Wanted {
        key: Key::of(file, request),
        file,
    })
}

/// Per-thread reader handle and reusable scratch buffer for cache hits.
struct Reader {
    open: Option<(PathBuf, std::fs::File)>,
    scratch: Vec<u8>,
}

impl Reader {
    const fn new() -> Self {
        Self {
            open: None,
            scratch: Vec::new(),
        }
    }

    fn file_for(&mut self, path: &Path) -> Option<&std::fs::File> {
        let matches = self.open.as_ref().is_some_and(|(p, _)| p == path);
        if !matches {
            // Past the file cache, as the title's files ([`super::direct`]).
            let flags = if super::direct::wanted() { FILE_FLAG_NO_BUFFERING } else { 0 };
            self.open = OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .custom_flags(flags)
                .open(path)
                .ok()
                .map(|file| (path.to_path_buf(), file));
        }
        self.open.as_ref().map(|(_, file)| file)
    }

    fn return_scratch(&mut self, buf: Vec<u8>) {
        if buf.capacity() <= SCRATCH_RETAIN_CAP && buf.capacity() > self.scratch.capacity() {
            self.scratch = buf;
        }
    }
}

thread_local! {
    static READER: RefCell<Reader> = const { RefCell::new(Reader::new()) };
}

/// A stored result read back: the thread-local scratch buffer returned on
/// drop, and the slice of decoded bytes inside it.
pub(crate) struct Stored {
    record: Vec<u8>,
    start: usize,
    end: usize,
}

impl Stored {
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.record[self.start..self.end]
    }
}

impl Drop for Stored {
    fn drop(&mut self) {
        let buf = std::mem::take(&mut self.record);
        if buf.capacity() <= SCRATCH_RETAIN_CAP && !buf.is_empty() {
            let _ = READER.try_with(|cell| {
                if let Ok(mut reader) = cell.try_borrow_mut() {
                    reader.return_scratch(buf);
                }
            });
        }
    }
}

/// Why a stored result was not served: this thread has no handle on the
/// data file, or the record did not check (dropped from the index).
enum Unread {
    NoReader,
    Bad,
}

/// Decoded bytes held for the writer; their room in its queue is given
/// back when they are dropped.
pub(crate) struct Kept(Vec<u8>);

impl Drop for Kept {
    fn drop(&mut self) {
        PENDING.fetch_sub(self.0.len() as u64, Relaxed);
    }
}

impl Wanted<'_> {
    /// The stored result, checked, if there is one.
    pub(crate) fn get(&self) -> Option<Stored> {
        if STATE.load(Acquire) != READY {
            UNREADY.fetch_add(1, Relaxed);
            return None;
        }
        let store = STORE.get()?;
        self.get_from(store)
    }

    fn get_from(&self, store: &Store) -> Option<Stored> {
        let Some(loc) = store.index.read().unwrap_or_else(|e| e.into_inner()).get(&self.key.id()).copied() else {
            MISSES.fetch_add(1, Relaxed);
            return None;
        };
        match self.read(store, loc) {
            Ok(stored) => {
                HITS.fetch_add(1, Relaxed);
                HIT_BYTES.fetch_add(u64::from(loc.len), Relaxed);
                SERVED.fetch_add(1, Relaxed);
                SERVED_BYTES.fetch_add(u64::from(loc.len), Relaxed);
                Some(stored)
            }
            Err(Unread::NoReader) => {
                UNREADY.fetch_add(1, Relaxed);
                None
            }
            Err(Unread::Bad) => {
                BAD.fetch_add(1, Relaxed);
                let mut index = store.index.write().unwrap_or_else(|e| e.into_inner());
                if index.get(&self.key.id()) == Some(&loc) {
                    index.remove(&self.key.id());
                }
                None
            }
        }
    }

    /// Reads and checks the record at `loc`, through this thread's own
    /// handle on the data file and reusable scratch buffer.
    fn read(&self, store: &Store, loc: Loc) -> Result<Stored, Unread> {
        let need = loc.record_len() as usize;
        let (mut record, read) = READER.with(|cell| {
            let mut reader = cell.borrow_mut();
            let mut record = std::mem::take(&mut reader.scratch);
            let Some(file) = reader.file_for(&store.data) else {
                reader.return_scratch(record);
                return (Vec::new(), None);
            };
            if record.len() < need {
                record.resize(need, 0);
            }
            let ok = if super::direct::wanted() {
                super::direct::read_all_at(file, &mut record[..need], loc.offset).is_ok()
            } else {
                read_all_at(file, &mut record[..need], loc.offset).is_ok()
            };
            (record, Some(ok))
        });
        let Some(read) = read else {
            return Err(Unread::NoReader);
        };
        let start = RECORD_HEAD + loc.path_len as usize;
        let slice = &record[..need];
        let ok = read
            && slice[..4] == RECORD_MAGIC.to_le_bytes()
            && slice[4..8] == loc.path_len.to_le_bytes()
            && slice[8..RECORD_HEAD] == self.key.0
            && slice[RECORD_HEAD..start] == *self.file.path.as_bytes()
            && zlib_rs::crc32::crc32(0, &slice[start..]) == loc.crc;
        if ok {
            Ok(Stored { record, start, end: need })
        } else {
            READER.with(|cell| cell.borrow_mut().return_scratch(std::mem::take(&mut record)));
            Err(Unread::Bad)
        }
    }

    /// A copy of `bytes` for the writer, if its queue has room for them.
    pub(crate) fn keep(&self, bytes: &[u8]) -> Option<Kept> {
        if !WRITING.load(Acquire) || STATE.load(Acquire) == FAILED {
            return None;
        }
        if FULL.load(Relaxed) {
            OVER_CAP.fetch_add(1, Relaxed);
            return None;
        }
        let zlib = self.key.zlib_only();
        if zlib && ZLIB_FULL.load(Relaxed) {
            OVER_CAP.fetch_add(1, Relaxed);
            return None;
        }
        let n = bytes.len() as u64;
        if PENDING.fetch_add(n, Relaxed) + n > if zlib { ZLIB_QUEUE_BYTES } else { QUEUE_BYTES } {
            PENDING.fetch_sub(n, Relaxed);
            DROPPED.fetch_add(1, Relaxed);
            return None;
        }
        Some(Kept(bytes.to_vec()))
    }

    /// Hands a request's decoded bytes (its decode and destination done) to
    /// the writer.
    pub(crate) fn put(self, bytes: Kept) {
        let Some(store) = STORE.get() else { return };
        let entry = Entry {
            key: self.key,
            path: self.file.path.clone(),
            bytes,
        };
        let mut queue = store.queue.lock().unwrap_or_else(|e| e.into_inner());
        if !WRITING.load(Acquire) {
            return;
        }
        queue.push_back(entry);
        drop(queue);
        store.wake.notify_one();
    }

    /// The check's result: the stored bytes against a decode of the same
    /// request (`None`: the decode failed). The first mismatches are said.
    pub(crate) fn checked(&self, request: &Request, stored: &[u8], decoded: Option<&[u8]>) {
        CHECKED.fetch_add(1, Relaxed);
        if decoded == Some(stored) {
            return;
        }
        let n = DIFFERENT.fetch_add(1, Relaxed) + 1;
        if n <= 8 || n.is_power_of_two() {
            let first = decoded.map(|d| d.iter().zip(stored).position(|(a, b)| a != b));
            tracing::warn!(
                mismatches = n,
                path = &*self.file.path,
                offset = request.offset,
                source_size = request.source_size,
                destination_size = request.destination_size,
                options = format_args!("{:#x}", request.options),
                stored = stored.len(),
                decoded = ?decoded.map(<[u8]>::len),
                first_difference = ?first,
                "dstorage store: a stored result differs from its decode"
            );
        }
    }
}

/// The store's line of the diagnostics report.
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    let take = |a: &AtomicU64| a.swap(0, Relaxed);
    let state = match STATE.load(Acquire) {
        OFF => "off",
        LOADING => "being read",
        READY if FULL.load(Relaxed) => "full",
        READY if !WRITING.load(Acquire) => "on, not writing",
        READY => "on",
        _ => "failed",
    };
    let mb = |b: u64| b as f64 / 1e6;
    tracing::debug!(
        "dstorage store ({state}): BCPack requests served {} ({:.1} MB), not found {}, bad entries {}, \
         not looked up: memory source {}, store not read yet {}, file not known {}; stored {} ({:.1} MB), \
         already stored {}, not stored: writer's queue full {}, over the cap {}; in the store {} entries, \
         {:.2} GB; checked {}, different {}",
        take(&HITS),
        mb(take(&HIT_BYTES)),
        take(&MISSES),
        take(&BAD),
        take(&MEMORY),
        take(&UNREADY),
        take(&UNKNOWN_FILE),
        take(&STORED),
        mb(take(&STORED_BYTES)),
        take(&DUPLICATES),
        take(&DROPPED),
        take(&OVER_CAP),
        ENTRIES.load(Relaxed),
        DATA_END.load(Relaxed) as f64 / 1e9,
        take(&CHECKED),
        take(&DIFFERENT),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let n = NEXT.fetch_add(1, Relaxed);
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let dir = std::env::temp_dir().join(format!(
                "larp-dstorage-store-{label}-{}-{stamp}-{n}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = READER.try_with(|cell| {
                if let Ok(mut reader) = cell.try_borrow_mut()
                    && reader.open.as_ref().is_some_and(|(p, _)| p.starts_with(&self.0))
                {
                    reader.open = None;
                }
            });
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fake_file(path: &str) -> FileId {
        let lower: Box<str> = path.to_lowercase().into();
        FileId {
            path_hash: fnv(lower.as_bytes()),
            path: lower,
            size: 123_456,
            time: 789_012,
            volume: 0,
        }
    }

    fn fake_key(file: &FileId, offset: u64, len: u32) -> Key {
        let req = Request {
            options: BCPACK,
            destination: std::ptr::null_mut(),
            _page_offset: 0,
            destination_size: len,
            source: std::ptr::null(),
            offset,
            source_size: len / 2,
            intermediate_size: 0,
            tag: 0,
            name: std::ptr::null(),
        };
        Key::of(file, &req)
    }

    fn make_entry(file: &FileId, offset: u64, payload: Vec<u8>) -> Entry {
        let key = fake_key(file, offset, payload.len() as u32);
        PENDING.fetch_add(payload.len() as u64, Relaxed);
        Entry {
            key,
            path: file.path.clone(),
            bytes: Kept(payload),
        }
    }

    #[test]
    fn disk_cap_keeps_half_of_the_free_space() {
        const G: u64 = 1 << 30;
        // 259 GB free, nothing held: 129 GB, under the 256 GB default.
        assert_eq!(disk_cap(256 * G, 0, 259 * G), 129 * G + G / 2);
        // A large free disk keeps the default.
        assert_eq!(disk_cap(256 * G, 10 * G, 900 * G), 256 * G);
        // What is held stays usable.
        assert_eq!(disk_cap(256 * G, 40 * G, 20 * G), 50 * G);
        // A nearly full disk still gets 4 GiB when it has them.
        assert_eq!(disk_cap(256 * G, 0, 6 * G), 4 * G);
        assert_eq!(disk_cap(256 * G, 0, 2 * G), 2 * G);
    }

    #[test]
    fn cap_parsing_saturates_without_overflow() {
        assert_eq!(parse_cap_bytes(None), DEFAULT_CAP_GB << 30);
        assert_eq!(parse_cap_bytes(Some("0")), 0);
        assert_eq!(parse_cap_bytes(Some(" 64 ")), 64 << 30);
        assert_eq!(parse_cap_bytes(Some("not-a-number")), DEFAULT_CAP_GB << 30);
        assert_eq!(parse_cap_bytes(Some("18446744073709551615")), u64::MAX);
    }

    #[test]
    fn roundtrip_write_reload_and_read_small_and_large_entries() {
        let dir = TempDir::new("roundtrip");
        let store = Store::new(&dir.0, 64 << 20);
        let mut files = load(&store, &dir.0).expect("load new store");
        let file = fake_file("G:\\data\\textures.rpf");

        let small: Vec<u8> = (0..4096u32).map(|i| (i.wrapping_mul(31) & 0xff) as u8).collect();
        let large: Vec<u8> = (0..(WRITE_MERGE_MAX + 8192))
            .map(|i| ((i * 17 + 3) & 0xff) as u8)
            .collect();

        let e_small = make_entry(&file, 0x1000, small.clone());
        let e_large = make_entry(&file, 0x2000, large.clone());
        let mut write_buf = Vec::new();
        assert!(matches!(
            append_entry(&store, &mut files, &e_small, &mut write_buf).expect("write small"),
            WriteOutcome::Stored
        ));
        assert!(matches!(
            append_entry(&store, &mut files, &e_small, &mut write_buf).expect("dup small"),
            WriteOutcome::Duplicate
        ));
        assert!(matches!(
            append_entry(&store, &mut files, &e_large, &mut write_buf).expect("write large"),
            WriteOutcome::Stored
        ));

        let w_small = Wanted { key: e_small.key, file: &file };
        let w_large = Wanted { key: e_large.key, file: &file };
        assert_eq!(w_small.get_from(&store).expect("hit small").bytes(), small.as_slice());
        assert_eq!(w_large.get_from(&store).expect("hit large").bytes(), large.as_slice());

        // Append torn trailing bytes to both files and verify reload truncates cleanly.
        write_all_at(&files.index, &[0xAB; 13], files.index_end).expect("torn index");
        write_all_at(&files.data, &[0xCD; 77], files.data_end).expect("unindexed data");
        let expected_index_end = files.index_end;
        let expected_data_end = files.data_end;
        drop(files);
        READER.with(|c| c.borrow_mut().open = None);

        let reloaded = Store::new(&dir.0, 64 << 20);
        let reloaded_files = load(&reloaded, &dir.0).expect("reload store");
        assert_eq!(reloaded_files.index_end, expected_index_end);
        assert_eq!(reloaded_files.data_end, expected_data_end);
        assert_eq!(w_small.get_from(&reloaded).expect("reloaded small").bytes(), small.as_slice());
        assert_eq!(w_large.get_from(&reloaded).expect("reloaded large").bytes(), large.as_slice());
    }

    #[test]
    fn reader_scratch_buffer_reused_and_outlier_not_retained() {
        let dir = TempDir::new("scratch");
        let store = Store::new(&dir.0, 64 << 20);
        let mut files = load(&store, &dir.0).expect("load store");
        let file = fake_file("G:\\data\\mips.rpf");

        let normal = vec![0x5Au8; 256 << 10];
        let outlier = vec![0xA5u8; SCRATCH_RETAIN_CAP + 4096];
        let e_normal = make_entry(&file, 0x100, normal.clone());
        let e_outlier = make_entry(&file, 0x200, outlier.clone());
        let mut write_buf = Vec::new();
        append_entry(&store, &mut files, &e_normal, &mut write_buf).expect("write normal");
        append_entry(&store, &mut files, &e_outlier, &mut write_buf).expect("write outlier");

        READER.with(|c| c.borrow_mut().scratch.clear());
        READER.with(|c| c.borrow_mut().scratch.shrink_to_fit());

        let w_normal = Wanted { key: e_normal.key, file: &file };
        let first_ptr = {
            let s = w_normal.get_from(&store).expect("first read");
            assert_eq!(s.bytes(), normal.as_slice());
            s.record.as_ptr() as usize
        };
        let second_ptr = {
            let s = w_normal.get_from(&store).expect("second read");
            assert_eq!(s.bytes(), normal.as_slice());
            s.record.as_ptr() as usize
        };
        assert_eq!(first_ptr, second_ptr, "steady-state cache hits must reuse the scratch buffer");

        let w_outlier = Wanted { key: e_outlier.key, file: &file };
        {
            let s = w_outlier.get_from(&store).expect("outlier read");
            assert_eq!(s.bytes(), outlier.as_slice());
            assert!(s.record.capacity() > SCRATCH_RETAIN_CAP);
        }
        let retained_cap = READER.with(|c| c.borrow().scratch.capacity());
        assert!(
            retained_cap <= SCRATCH_RETAIN_CAP,
            "oversized buffer ({retained_cap}) must not be retained in TLS"
        );
    }

    #[test]
    fn reader_recovers_after_transient_open_failure() {
        let dir = TempDir::new("recover");
        let store = Store::new(&dir.0, 16 << 20);
        let file = fake_file("G:\\data\\transient.rpf");
        let payload = vec![0x33u8; 4096];
        let entry = make_entry(&file, 0x400, payload.clone());
        let wanted = Wanted { key: entry.key, file: &file };

        // Before `data.bin` exists, `read` returns `NoReader` without permanently
        // poisoning the thread-local reader handle.
        let dummy_loc = Loc {
            offset: HEADER,
            path_len: file.path.len() as u32,
            len: payload.len() as u32,
            crc: zlib_rs::crc32::crc32(0, &payload),
        };
        assert!(matches!(wanted.read(&store, dummy_loc), Err(Unread::NoReader)));

        // Once the store is created, the same thread immediately succeeds.
        let mut files = load(&store, &dir.0).expect("load store");
        let mut write_buf = Vec::new();
        append_entry(&store, &mut files, &entry, &mut write_buf).expect("write entry");
        let stored = wanted.get_from(&store).expect("reader must recover and hit");
        assert_eq!(stored.bytes(), payload.as_slice());
    }

    #[test]
    fn corrupt_record_evicted_without_affecting_other_keys() {
        let dir = TempDir::new("corrupt");
        let store = Store::new(&dir.0, 16 << 20);
        let mut files = load(&store, &dir.0).expect("load store");
        let file = fake_file("G:\\data\\crc.rpf");

        let a = vec![0x11u8; 1024];
        let b = vec![0x22u8; 1024];
        let e_a = make_entry(&file, 0x10, a);
        let e_b = make_entry(&file, 0x20, b.clone());
        let mut write_buf = Vec::new();
        append_entry(&store, &mut files, &e_a, &mut write_buf).expect("write a");
        append_entry(&store, &mut files, &e_b, &mut write_buf).expect("write b");

        // Flip one byte inside `a`'s payload.
        let loc_a = store.index.read().unwrap()[&e_a.key.id()];
        let payload_at = loc_a.offset + (RECORD_HEAD + loc_a.path_len as usize) as u64;
        write_all_at(&files.data, &[0xFF], payload_at).expect("corrupt a");

        let w_a = Wanted { key: e_a.key, file: &file };
        let w_b = Wanted { key: e_b.key, file: &file };
        assert!(w_a.get_from(&store).is_none());
        assert!(!store.index.read().unwrap().contains_key(&e_a.key.id()));
        assert_eq!(w_b.get_from(&store).expect("b intact").bytes(), b.as_slice());
    }

    fn zlib_entry(file: &FileId, offset: u64, payload: Vec<u8>) -> Entry {
        let mut entry = make_entry(file, offset, payload);
        entry.key.0[44..48].copy_from_slice(&(ZLIB as u32).to_le_bytes());
        entry
    }

    #[test]
    fn zlib_records_have_their_own_budget_and_never_displace_bcpack() {
        let dir = TempDir::new("zlib-budget");
        let mut store = Store::new(&dir.0, 16 << 20);
        let mut files = load(&store, &dir.0).expect("load store");
        let file = fake_file("E:\\data\\levels.rpf");
        let mut buf = Vec::new();
        let first = zlib_entry(&file, 0, vec![1; 40_000]);
        store.zlib_cap = 50_000;
        assert!(matches!(append_entry(&store, &mut files, &first, &mut buf), Ok(WriteOutcome::Stored)));
        // The second is past the zlib budget; a BCPack result is not.
        let second = zlib_entry(&file, 80_000, vec![2; 40_000]);
        assert!(matches!(append_entry(&store, &mut files, &second, &mut buf), Ok(WriteOutcome::OverZlibCap)));
        let bc = make_entry(&file, 160_000, vec![3; 40_000]);
        assert!(matches!(append_entry(&store, &mut files, &bc, &mut buf), Ok(WriteOutcome::Stored)));
        let held = store.zlib_held.load(Relaxed);
        assert!(held > 40_000 && held <= 50_000);
        drop(files);
        READER.with(|c| c.borrow_mut().open = None);
        // What the zlib records hold is counted again from the index.
        let again = Store::new(&dir.0, 16 << 20);
        let _files = load(&again, &dir.0).expect("reload store");
        assert_eq!(again.zlib_held.load(Relaxed), held);
        let hit = Wanted { key: first.key, file: &file };
        assert_eq!(hit.get_from(&again).expect("the zlib record serves").bytes(), vec![1u8; 40_000]);
    }

    #[test]
    fn zlib_is_kept_only_when_asked_and_for_files_on_another_disk() {
        assert!(keeps_zlib(Some(true), 1, 2));
        assert!(!keeps_zlib(None, 1, 2) && !keeps_zlib(None, 1, 1));
        // An unknown volume never turns it on by itself.
        assert!(!keeps_zlib(Some(true), 0, 2) && !keeps_zlib(Some(true), 1, 0));
        assert!(!keeps_zlib(Some(true), 1, 1) && !keeps_zlib(Some(false), 1, 2));
        assert_eq!(parse_switch(Some(" ON ")), Some(true));
        assert_eq!(parse_switch(Some("0")), Some(false));
        assert_eq!(parse_switch(Some("auto")), None);
        assert_eq!(parse_switch(None), None);
        const G: u64 = 1 << 30;
        assert_eq!(zlib_cap(128 * G, None), 40 * G);
        assert_eq!(zlib_cap(20 * G, None), 10 * G);
        assert_eq!(zlib_cap(128 * G, Some("60")), 60 * G);
        assert_eq!(zlib_cap(128 * G, Some("0")), 0);
        assert_eq!(zlib_cap(128 * G, Some("999")), 128 * G);
    }

    #[test]
    fn the_writer_keeps_to_its_rate_and_saves_no_time_up() {
        assert_eq!(write_rate(None), Some(8_000_000));
        assert_eq!(write_rate(Some("junk")), Some(8_000_000));
        assert_eq!(write_rate(Some(" 20 ")), Some(20_000_000));
        assert_eq!(write_rate(Some("0")), None);
        let start = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(Pace::new(None).wrote(1 << 30, start), Duration::ZERO);
        let mut pace = Pace::new(Some(8_000_000));
        assert_eq!(pace.wrote(80_000, start), ms(10));
        // Early for the next record: both are paid.
        assert_eq!(pace.wrote(80_000, start + ms(4)), ms(16));
        // After a minute without one, only its own.
        assert_eq!(pace.wrote(160_000, start + ms(60_000)), ms(20));
        // A queue that is never empty: a minute of records takes a minute.
        let mut now = start + ms(120_000);
        for _ in 0..2_880 {
            now += pace.wrote(166_667, now);
        }
        let took = now - (start + ms(120_000));
        assert!((ms(59_900)..ms(60_100)).contains(&took), "{took:?}");
    }

    #[test]
    fn the_queue_leaves_room_for_bcpack_past_the_zlib_share() {
        assert!(ZLIB_QUEUE_BYTES <= QUEUE_BYTES / 2);
        // At the default rate the zlib share is written within seconds.
        assert!(ZLIB_QUEUE_BYTES / write_rate(None).unwrap() <= 5);
    }

    #[test]
    fn index_ids_tell_neighbouring_requests_apart() {
        let file = fake_file("E:\\data\\levels.rpf");
        let mut seen = std::collections::HashSet::new();
        for i in 0..20_000u64 {
            assert!(seen.insert(fake_key(&file, i * 4096, 65_536).id()));
            assert!(seen.insert(fake_key(&file, i * 4096, 65_520).id()));
        }
    }

    #[test]
    fn streaming_index_load_spans_multiple_chunks() {
        let dir = TempDir::new("chunks");
        let count = INDEX_CHUNK_RECORDS + 37;
        let store = Store::new(&dir.0, 64 << 20);
        let mut files = load(&store, &dir.0).expect("load store");
        let file = fake_file("G:\\data\\many.rpf");
        let mut write_buf = Vec::new();
        let mut keys = Vec::with_capacity(count);
        for i in 0..count {
            let payload = vec![(i & 0xff) as u8; 64];
            let entry = make_entry(&file, (i as u64) * 64, payload);
            keys.push(entry.key);
            append_entry(&store, &mut files, &entry, &mut write_buf).expect("write");
        }
        drop(files);
        READER.with(|c| c.borrow_mut().open = None);

        let reloaded = Store::new(&dir.0, 64 << 20);
        let _files = load(&reloaded, &dir.0).expect("reload store");
        assert_eq!(reloaded.index.read().unwrap().len(), count);
        for &idx in &[0, INDEX_CHUNK_RECORDS - 1, INDEX_CHUNK_RECORDS, count - 1] {
            let w = Wanted { key: keys[idx], file: &file };
            let got = w.get_from(&reloaded).expect("entry present");
            assert_eq!(got.bytes(), vec![(idx & 0xff) as u8; 64].as_slice());
        }
    }

}
