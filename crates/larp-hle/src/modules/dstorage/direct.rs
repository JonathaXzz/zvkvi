//! Reads past the Windows file cache, as DirectStorage itself makes them.
//!
//! A buffered read leaves its bytes in the file cache. The title streams
//! gigabytes a minute, each read once and kept by the title from then on,
//! and on a PC with 16 GB Windows makes room for them by trimming the
//! title's own memory out to the page file, with gigabytes of standby pages
//! still free: 1 to 3 GB written a minute beside the title's reads. An NVMe
//! disk without memory of its own (the WD SN350 this was measured on) stops
//! every read for about 160 ms while it takes such a burst, so the picture
//! froze every few seconds. The same reads unbuffered wrote nothing to the
//! page file and none took over 5 ms.
//!
//! An unbuffered read takes whole sectors into an aligned buffer: each
//! thread has one ([`CHUNK`]), and the bytes asked for are copied out of it.
//! `LARP_DSTORAGE_BUFFERED=1` reads through the file cache as before.

use std::cell::RefCell;
use std::io::{Error, ErrorKind, Result};
use std::os::windows::fs::FileExt;
use std::sync::OnceLock;

/// What offsets, lengths and buffers are aligned to: no disk's sector is larger.
const ALIGN: usize = 4096;
/// The most one read takes.
const CHUNK: usize = 1 << 20;
/// ERROR_INVALID_PARAMETER: what a file system that wants another alignment
/// answers an unbuffered read with.
const INVALID_PARAMETER: i32 = 87;

#[repr(C, align(4096))]
#[derive(Clone, Copy)]
struct Sector([u8; ALIGN]);

thread_local! {
    static BUFFER: RefCell<Vec<Sector>> = const { RefCell::new(Vec::new()) };
}

/// Whether the title's files and the store are read unbuffered.
pub(super) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !buffered(std::env::var("LARP_DSTORAGE_BUFFERED").ok().as_deref());
        tracing::info!(on, "dstorage: files read past the Windows file cache (LARP_DSTORAGE_BUFFERED=1 reads through it)");
        on
    })
}

fn buffered(asked: Option<&str>) -> bool {
    asked.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// Whether `error` says that the file cannot be read unbuffered here, so that
/// a buffered handle is to be used for it.
pub(super) fn refused(error: &Error) -> bool {
    error.raw_os_error() == Some(INVALID_PARAMETER)
}

/// Where a read of `len` bytes at `offset` starts in its first sector, and
/// the bytes of the whole sectors that hold it, [`CHUNK`] at most.
fn span(offset: u64, len: usize) -> (usize, usize) {
    let skip = (offset % ALIGN as u64) as usize;
    (skip, skip.saturating_add(len).min(CHUNK).next_multiple_of(ALIGN))
}

/// `seek_read` through `file`, a handle opened with `FILE_FLAG_NO_BUFFERING`:
/// the bytes copied to `out`'s start, 0 at the end of the file.
pub(super) fn seek_read(file: &std::fs::File, out: &mut [u8], offset: u64) -> Result<usize> {
    if out.is_empty() {
        return Ok(0);
    }
    let (skip, size) = span(offset, out.len());
    BUFFER.with_borrow_mut(|buffer| {
        if buffer.len() * ALIGN < size {
            buffer.resize(size / ALIGN, Sector([0; ALIGN]));
        }
        // SAFETY: the vector's own `size` bytes at least, plain bytes.
        let sectors = unsafe { std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast::<u8>(), size) };
        // The end of the file cuts the last sector's read short.
        let read = file.seek_read(sectors, offset - skip as u64)?;
        let n = read.saturating_sub(skip).min(out.len());
        out[..n].copy_from_slice(&sectors[skip..skip + n]);
        Ok(n)
    })
}

/// All of `out` from `offset`, as [`seek_read`] reads.
pub(super) fn read_all_at(file: &std::fs::File, mut out: &mut [u8], mut at: u64) -> Result<()> {
    while !out.is_empty() {
        match seek_read(file, out, at)? {
            0 => return Err(ErrorKind::UnexpectedEof.into()),
            n => {
                out = &mut out[n..];
                at += n as u64;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_NO_BUFFERING;

    #[test]
    fn any_range_reads_as_it_does_through_the_file_cache() {
        let path = std::env::temp_dir().join(format!("zvkvi-direct-{}.rpf", std::process::id()));
        // Past two chunks, and ending inside a sector.
        let bytes: Vec<u8> = (0..2 * CHUNK + 5_001).map(|i| (i as u32).wrapping_mul(2_654_435_761).to_le_bytes()[3]).collect();
        std::fs::write(&path, &bytes).unwrap();
        let file = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_NO_BUFFERING).open(&path).unwrap();
        let end = bytes.len();
        for (at, len) in [
            (0, 1),
            (0, ALIGN),
            (1, ALIGN),
            (4_095, 2),
            (4_096, 65_536),
            (12_345, 65_536),
            (7, CHUNK),
            (100, 2 * CHUNK),
            (0, end),
            (end - 1, 1),
            (end - 5_001, 5_001),
        ] {
            let mut out = vec![0; len];
            read_all_at(&file, &mut out, at as u64).unwrap();
            assert!(out == bytes[at..at + len], "{len} bytes at {at}");
        }
        // Past the end: what there is, then nothing, never an old sector's bytes.
        let mut out = [7; 64];
        assert_eq!(seek_read(&file, &mut out, end as u64 - 10).unwrap(), 10);
        assert_eq!(seek_read(&file, &mut out, end as u64).unwrap(), 0);
        assert_eq!(seek_read(&file, &mut out, end as u64 + 9_000).unwrap(), 0);
        assert!(read_all_at(&file, &mut out, end as u64 - 10).is_err());
        assert_eq!(seek_read(&file, &mut [], 0).unwrap(), 0);
        drop(file);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_span_is_whole_sectors_and_one_chunk_at_most() {
        assert_eq!(span(0, 1), (0, ALIGN));
        assert_eq!(span(4_095, 2), (4_095, 2 * ALIGN));
        assert_eq!(span(8_192, ALIGN), (0, ALIGN));
        assert_eq!(span(5, usize::MAX), (5, CHUNK));
    }

    #[test]
    fn only_a_plain_yes_brings_the_file_cache_back() {
        assert!(buffered(Some(" 1 ")) && buffered(Some("ON")));
        assert!(!buffered(None) && !buffered(Some("0")) && !buffered(Some("")));
        assert!(refused(&Error::from_raw_os_error(87)) && !refused(&Error::from_raw_os_error(5)));
    }
}
