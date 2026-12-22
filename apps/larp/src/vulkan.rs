//! ZvkVI: the experimental Vulkan route.
//!
//! `ZVKVI_GRAPHICS_API=vulkan` (the launcher's "Graphics API" row) loads
//! vkd3d-proton's `d3d12core.dll` and `d3d12.dll` and DXVK's `dxgi.dll`
//! from `ZVKVI_VULKAN_DIR` (default: `vulkan\` beside this program) before
//! anything calls Direct3D 12 or DXGI. Both are delay-loaded (`build.rs`),
//! and the loader binds a delay-loaded name to the module of that name the
//! process already holds, so the layer, FSR and XeSS all draw through
//! Vulkan. vkd3d-proton reads neither Agility SDK export (`agility.rs`).
//!
//! Anything missing or refused unloads what was loaded and the run goes on
//! with Direct3D 12, as without the variable. On AMD's Windows Vulkan
//! driver (32.0.21045) the route stopped near 10,560 pipelines in a process
//! (Pinga 1.4.7 tests, 18/12/2026): it stays experimental.

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};

/// Whether the route's DLLs were loaded ([`preload`]).
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Whether this run draws through Vulkan: its pipelines are cached apart
/// (`run.rs`).
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Whether the run asked for Vulkan.
pub fn asked() -> bool {
    std::env::var("ZVKVI_GRAPHICS_API").is_ok_and(|v| v.trim().eq_ignore_ascii_case("vulkan"))
}

/// The folder of the Vulkan route's DLLs.
fn folder() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("ZVKVI_VULKAN_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    Some(std::env::current_exe().ok()?.parent()?.join("vulkan"))
}

fn load(path: &Path) -> Option<HMODULE> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: a NUL-terminated path; the flag searches the DLL's own folder
    // for what it imports.
    let module = unsafe { LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
    (!module.is_null()).then_some(module)
}

/// The DLLs in load order and whether each is required.
const FILES: [(&str, bool); 3] = [("dxgi.dll", true), ("d3d12core.dll", false), ("d3d12.dll", true)];

/// Loads the route's DLLs when the run asked for Vulkan. Call before any
/// Direct3D 12 or DXGI call.
pub fn preload() {
    if !asked() {
        return;
    }
    let Some(dir) = folder() else {
        tracing::error!("vulkan: no folder for vkd3d-proton; running with Direct3D 12");
        return;
    };
    let missing: Vec<&str> = FILES.iter().filter(|(n, required)| *required && !dir.join(n).is_file()).map(|(n, _)| *n).collect();
    if !missing.is_empty() {
        tracing::error!(
            folder = %dir.display(),
            missing = ?missing,
            "vulkan: the route's files are missing (install vkd3d-proton under Runtimes); running with Direct3D 12"
        );
        return;
    }
    let mut loaded = Vec::new();
    for (name, required) in FILES {
        let path = dir.join(name);
        if !path.is_file() {
            continue;
        }
        match load(&path) {
            Some(module) => loaded.push(module),
            None if required => {
                let error = std::io::Error::last_os_error();
                tracing::error!(file = %path.display(), %error, "vulkan: a DLL did not load; running with Direct3D 12");
                for module in loaded.into_iter().rev() {
                    // SAFETY: modules this function loaded, none used yet.
                    unsafe { FreeLibrary(module) };
                }
                return;
            }
            None => tracing::warn!(file = %path.display(), "vulkan: an optional DLL did not load"),
        }
    }
    ACTIVE.store(true, Ordering::Relaxed);
    // The GPU layer keeps AMD's Direct3D 12 extensions away from
    // vkd3d-proton's device (they crash given it: FSR, Anti-Lag 2).
    larp_gpu::vulkan_route::set(true);
    tracing::warn!(
        folder = %dir.display(),
        "vulkan: EXPERIMENTAL route on (vkd3d-proton + DXVK DXGI). AMD's Windows Vulkan driver has stopped near 10,560 \
         pipelines in one process; if the game closes, go back to DX12 in the launcher"
    );
}
