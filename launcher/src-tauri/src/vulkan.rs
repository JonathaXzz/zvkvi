//! ZvkVI: the experimental Vulkan route's files.
//!
//! `ZvkVI-Motor.exe` loads `d3d12.dll` and `d3d12core.dll` (vkd3d-proton) and
//! `dxgi.dll` (DXVK) from the `vulkan` folder beside it when the launcher's
//! graphics API is Vulkan (`apps/larp/src/vulkan.rs`). These are the files the
//! ZvkVI package ships; the System → Runtimes page shows whether they are
//! there and unchanged.

use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::Path;

pub(crate) const VERSION: &str = "vkd3d-proton 3.2 + DXVK 3.2.1";

/// Name and SHA-256 of each file, as the upstream release archives hold them.
const FILES: &[(&str, &str)] = &[
    ("d3d12.dll", "c53ef84c0948df474b71c50c70dfd3e885101af3a5582c276a48e181e760c90b"),
    ("d3d12core.dll", "9718e470804f3f1bd78fa2cb6af8dbecbb1b2184d2becab35b513723be8a5340"),
    ("dxgi.dll", "eeada6e931a810333c8888dc7eea7195c7ed735ec8f7cebbbbb9ff6eac26e401"),
];

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct VulkanStatus {
    pub dir: String,
    pub version: &'static str,
    /// Files that are not in the folder.
    pub missing: Vec<&'static str>,
    /// Files whose content differs from the pinned release (a newer or other
    /// build the player put there: still used, but not the tested one).
    pub changed: Vec<&'static str>,
}

fn digest(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).ok()?;
    Some(format!("{:x}", hash.finalize()))
}

pub(crate) fn status(core_dir: &Path) -> VulkanStatus {
    let dir = core_dir.join("vulkan");
    let mut missing = Vec::new();
    let mut changed = Vec::new();
    for &(name, pin) in FILES {
        match digest(&dir.join(name)) {
            None => missing.push(name),
            Some(actual) if !actual.eq_ignore_ascii_case(pin) => changed.push(name),
            Some(_) => {}
        }
    }
    VulkanStatus { dir: dir.to_string_lossy().into_owned(), version: VERSION, missing, changed }
}

fn core_dir(state: &crate::Launcher) -> std::path::PathBuf {
    crate::config::Config::load(&state.base)
        .ok()
        .and_then(|config| crate::process::runtime_dir(&config.paths.larp_exe).ok())
        .unwrap_or_else(|| state.base.clone())
}

#[tauri::command]
pub(crate) fn vulkan_status(state: tauri::State<'_, crate::Launcher>) -> VulkanStatus {
    status(&core_dir(&state))
}

#[tauri::command]
pub(crate) fn open_vulkan_folder(state: tauri::State<'_, crate::Launcher>) -> crate::Reply<()> {
    let dir = core_dir(&state).join("vulkan");
    crate::reply((|| {
        std::fs::create_dir_all(&dir)?;
        crate::platform::open(dir.as_os_str())
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_missing_and_changed_files() {
        let root = tempfile::tempdir().unwrap();
        let all = status(root.path());
        assert_eq!(all.missing, vec!["d3d12.dll", "d3d12core.dll", "dxgi.dll"]);
        assert!(all.changed.is_empty());
        std::fs::create_dir(root.path().join("vulkan")).unwrap();
        std::fs::write(root.path().join("vulkan").join("dxgi.dll"), b"other build").unwrap();
        let some = status(root.path());
        assert_eq!(some.missing, vec!["d3d12.dll", "d3d12core.dll"]);
        assert_eq!(some.changed, vec!["dxgi.dll"]);
    }
}
