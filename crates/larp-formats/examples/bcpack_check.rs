//! ZvkVI: checks fast-bcpack against this crate's own BCPack decoder on real
//! title data, and times both, from a decoded-result store (`dstorage` of the
//! cache: `index.bin`, `data.bin`) and the title's folder.
//!
//! `cargo run --release -p larp-formats --example bcpack_check -- <store dir> <title dir> [every Nth]`

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use larp_formats::bcpack::{Tables, decode_builtin};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let store = PathBuf::from(&args[1]);
    let title = PathBuf::from(&args[2]);
    let step: usize = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(16);
    let index = std::fs::read(store.join("index.bin")).expect("index.bin");
    let mut data = File::open(store.join("data.bin")).expect("data.bin");
    let tables = Tables::builtin().unwrap();
    let fast = fast_bcpack::Tables::parse(include_bytes!("../src/bcpack-tables.bin")).unwrap();
    // Per BC: requests, decoded bytes, builtin time, fast time, builtin mismatches, fast mismatches, fast refusals.
    let mut per = [(0usize, 0u64, Duration::ZERO, Duration::ZERO, 0usize, 0usize, 0usize); 8];
    let mut missing = 0usize;
    let mut files: Vec<(PathBuf, File)> = Vec::new();
    for (n, rec) in index[48..].chunks_exact(72).enumerate() {
        if n % step != 0 {
            continue;
        }
        let key = &rec[..48];
        let u64_at = |b: &[u8], i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
        let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let (offset, source_size, dest_size, decoding) = (u64_at(key, 24), u32_at(key, 32), u32_at(key, 40), u32_at(key, 44));
        let (at, path_len, len) = (u64_at(rec, 48), u32_at(rec, 56) as usize, u32_at(rec, 60) as usize);
        if decoding & 1 != 0 {
            continue; // zlib first: not a BCPack-only request
        }
        let bc = ((decoding & 0xE) >> 1) as usize;
        data.seek(SeekFrom::Start(at + 56)).unwrap();
        let mut path = vec![0; path_len];
        data.read_exact(&mut path).unwrap();
        let mut stored = vec![0; len];
        data.read_exact(&mut stored).unwrap();
        let path = String::from_utf8_lossy(&path).to_string();
        let rel = path.trim_start_matches("g:\\").trim_start_matches(".\\").trim_start_matches("G:\\");
        let host = title.join(rel);
        let file = match files.iter().position(|(p, _)| p == &host) {
            Some(i) => &files[i].1,
            None => match File::open(&host) {
                Ok(f) => {
                    files.push((host.clone(), f));
                    &files.last().unwrap().1
                }
                Err(_) => {
                    missing += 1;
                    continue;
                }
            },
        };
        let mut src = vec![0; source_size as usize];
        if file.seek_read(&mut src, offset).ok() != Some(src.len()) {
            missing += 1;
            continue;
        }
        let mut a = vec![0u8; dest_size as usize];
        let mut b = vec![0u8; dest_size as usize];
        let t0 = Instant::now();
        let ra = decode_builtin(bc as u8, &src, &mut a, &tables);
        let t1 = Instant::now();
        let rb = fast_bcpack::decode(bc as u8, &src, &mut b, &fast);
        let t2 = Instant::now();
        let e = &mut per[bc];
        e.0 += 1;
        e.1 += u64::from(dest_size);
        e.2 += t1 - t0;
        e.3 += t2 - t1;
        let m = len.min(a.len());
        if ra.is_err() || a[..m] != stored[..m] {
            e.4 += 1;
        }
        match rb {
            Err(_) => e.6 += 1,
            Ok(()) if b[..m] != stored[..m] => e.5 += 1,
            Ok(()) => {}
        }
    }
    println!("missing sources: {missing}");
    println!("BC | reqs | MB out | larp MB/s | fast MB/s | speed | larp diff | fast diff | fast refused");
    for (bc, e) in per.iter().enumerate() {
        if e.0 == 0 {
            continue;
        }
        let mb = e.1 as f64 / (1 << 20) as f64;
        let (la, fa) = (mb / e.2.as_secs_f64(), mb / e.3.as_secs_f64());
        println!(
            "{bc}  | {:>4} | {mb:>6.1} | {la:>9.1} | {fa:>9.1} | {:>4.2}x | {:>9} | {:>9} | {:>6}",
            e.0,
            fa / la,
            e.4,
            e.5,
            e.6
        );
    }
    let _ = Path::new("");
}
