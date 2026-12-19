//! Neural rendering on AMD cards (`larp_gpu::nr` in the core): the
//! `nr\vodka_nr.dll` library from VODKA-RDNA's `vodka-nr-win64.zip`, and the
//! model the player makes from an `nvngx_dlssnr.dll` of their own with
//! `dlssnr_extract_model.exe`. Neither NVIDIA's DLL nor its weights are ever
//! downloaded or shipped: the launcher only runs the extractor on the file the
//! player picks.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use crate::config::Config;

/// The library's C ABI this launcher's core loads (`VNR_ABI`,
/// `native/nr/vodka_nr.h`; `ABI` in `crates/larp-gpu/src/nr.rs`).
pub const ABI: u32 = 3;
pub const LIBRARY: &str = "vodka_nr.dll";
pub const EXTRACTOR: &str = "dlssnr_extract_model.exe";
pub const MODEL_DIR: &str = "dlssnr-amd";
/// The model files the core looks for (one is enough).
const MODEL_FILES: &[&str] = &["CC_SMALL_FP8.bin", "CC_SILVER_AARDWOLD.bin"];
/// The `nvngx_dlssnr.dll` versions the extractor reads.
pub const SUPPORTED_DLLS: &[&str] = &["310.9.16", "310.8.0"];

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NrStatus {
    pub folder: PathBuf,
    /// `LARP_NR_PATH` (the custom environment variables) names the folder.
    pub custom_folder: bool,
    pub library: bool,
    /// The library's ABI, when it could be read from the file.
    pub abi: Option<u32>,
    pub expected_abi: u32,
    /// The library is there but made for another core.
    pub outdated: bool,
    pub extractor: bool,
    pub model: bool,
    pub supported_dlls: &'static [&'static str],
}

/// The folder the core loads the library from: `LARP_NR_PATH` when the
/// player set it, else `nr` beside the core.
pub fn folder(root: &Path, config: &Config) -> (PathBuf, bool) {
    let custom = config
        .launch
        .custom_env
        .iter()
        .find(|(key, value)| key.eq_ignore_ascii_case("LARP_NR_PATH") && !value.trim().is_empty())
        .map(|(_, value)| PathBuf::from(value.trim()));
    match custom {
        Some(dir) => (dir, true),
        None => (root.join("nr"), false),
    }
}

pub fn status(root: &Path, config: &Config) -> NrStatus {
    let (folder, custom_folder) = folder(root, config);
    let library_path = folder.join(LIBRARY);
    let library = library_path.is_file();
    let abi = library.then(|| library_abi(&library_path)).flatten();
    NrStatus {
        library,
        abi,
        expected_abi: ABI,
        outdated: library && abi.is_some_and(|abi| abi != ABI),
        extractor: folder.join(EXTRACTOR).is_file(),
        model: has_model(&folder),
        supported_dlls: SUPPORTED_DLLS,
        folder,
        custom_folder,
    }
}

pub fn has_model(folder: &Path) -> bool {
    let data = folder.join(MODEL_DIR);
    MODEL_FILES.iter().any(|model| data.join(model).is_file())
}

/// The ABI `vnr_abi` returns, read from the file without loading it: the
/// export's code is `mov eax, imm32; ret`. `None` when it is not that.
pub fn library_abi(path: &Path) -> Option<u32> {
    let bytes = fs::read(path).ok()?;
    abi_of(&bytes)
}

fn abi_of(bytes: &[u8]) -> Option<u32> {
    let image = larp_pe::ImageInfo::parse(bytes).ok()?;
    let rva = image
        .exports
        .iter()
        .find(|export| export.name.as_deref() == Some("vnr_abi"))?
        .rva?;
    let at = image.rva_to_file_offset(rva)? as usize;
    let code = bytes.get(at..at + 6)?;
    (code[0] == 0xB8 && code[5] == 0xC3)
        .then(|| u32::from_le_bytes([code[1], code[2], code[3], code[4]]))
}

/// Runs `dlssnr_extract_model.exe <dll> <folder>\dlssnr-amd` (no shell) on
/// the player's own `nvngx_dlssnr.dll`, and returns what it printed.
pub fn extract_model(root: &Path, config: &Config, dll: &Path) -> Result<String> {
    let (folder, _) = folder(root, config);
    ensure!(
        dll.is_absolute() && dll.is_file(),
        "Choose your nvngx_dlssnr.dll"
    );
    ensure!(
        dll.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("nvngx_dlssnr.dll")),
        "Choose a file named nvngx_dlssnr.dll"
    );
    let extractor = folder.join(EXTRACTOR);
    ensure!(
        extractor.is_file(),
        "{EXTRACTOR} is not in {}. Install the neural rendering package under System → Runtimes first.",
        folder.display()
    );
    let target = folder.join(MODEL_DIR);
    fs::create_dir_all(&target).with_context(|| format!("Creating {}", target.display()))?;
    let output = crate::process::command(&extractor)
        .arg(dll)
        .arg(&target)
        .current_dir(&folder)
        .output()
        .with_context(|| format!("Starting {}", extractor.display()))?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    let errors = String::from_utf8_lossy(&output.stderr);
    if !errors.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&errors);
    }
    let text = text.trim().to_owned();
    ensure!(
        output.status.success(),
        "The model could not be extracted (exit code {}). Use nvngx_dlssnr.dll {}.{}",
        output
            .status
            .code()
            .map_or_else(|| "none".into(), |code| code.to_string()),
        SUPPORTED_DLLS.join(" or "),
        if text.is_empty() {
            String::new()
        } else {
            format!("\n{text}")
        }
    );
    ensure!(
        has_model(&folder),
        "The extractor finished but {} has no model. Use nvngx_dlssnr.dll {}.",
        target.display(),
        SUPPORTED_DLLS.join(" or ")
    );
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_follows_larp_nr_path() {
        let mut config = Config::default();
        let root = Path::new("C:/vodka");
        assert_eq!(folder(root, &config), (root.join("nr"), false));
        config
            .launch
            .custom_env
            .insert("larp_nr_path".into(), " D:/nr ".into());
        assert_eq!(folder(root, &config), (PathBuf::from("D:/nr"), true));
        config
            .launch
            .custom_env
            .insert("larp_nr_path".into(), " ".into());
        assert_eq!(folder(root, &config).1, false);
    }

    #[test]
    fn a_model_needs_one_of_its_files() {
        let temp = tempfile::tempdir().unwrap();
        assert!(!has_model(temp.path()));
        fs::create_dir(temp.path().join(MODEL_DIR)).unwrap();
        assert!(!has_model(temp.path()));
        fs::write(temp.path().join(MODEL_DIR).join("CC_SMALL_FP8.bin"), b"").unwrap();
        assert!(has_model(temp.path()));
    }

    #[test]
    fn a_file_that_is_no_pe_has_no_abi() {
        assert_eq!(abi_of(b"not a dll"), None);
    }

    #[test]
    fn extraction_only_takes_the_players_dlssnr_dll() {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::default();
        let other = temp.path().join("other.dll");
        fs::write(&other, b"").unwrap();
        assert!(extract_model(temp.path(), &config, &other).is_err());
        let dll = temp.path().join("nvngx_dlssnr.dll");
        fs::write(&dll, b"").unwrap();
        let error = extract_model(temp.path(), &config, &dll)
            .unwrap_err()
            .to_string();
        assert!(error.contains(EXTRACTOR), "{error}");
    }
}
