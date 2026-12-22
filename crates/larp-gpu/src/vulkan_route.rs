//! ZvkVI: what the GPU layer changes when the run draws through
//! vkd3d-proton on Windows (the launcher's experimental Vulkan route, set by
//! the program before anything calls Direct3D 12).
//!
//! AMD's Direct3D 12 driver extensions (`amdxc64.dll`'s
//! `AmdExtD3DCreateInterface`) take only AMD's own Direct3D 12 device. Given
//! vkd3d-proton's, the extension factory asks the device for AMD's interface,
//! is refused (`E_NOINTERFACE`) and reads through the null it got: the first
//! Vulkan run stopped at `amdxc64.dll+0x141fd9` (read 0xd8) under
//! `amd_fidelityfx_upscaler_dx12.dll` making the FSR context (19/12/2026).
//! The FidelityFX libraries only look for the module (`GetModuleHandle`),
//! they do not load it; something else in the process had. On this route
//! nothing of ours calls the extensions (Anti-Lag 2 is off), and the
//! FidelityFX libraries are shown no `amdxc64.dll` ([`hide_amd_extensions`]),
//! as under Wine, where the module does not exist and they go on without it.
//! Nothing here runs with Direct3D 12.

use std::ffi::{CStr, c_void};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows_sys::Win32::Foundation::{ERROR_MOD_NOT_FOUND, HANDLE, HMODULE, SetLastError};
use windows_sys::core::BOOL;
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GetModuleHandleA, GetModuleHandleExA, GetModuleHandleExW, GetModuleHandleW,
    LOAD_LIBRARY_FLAGS, LoadLibraryA, LoadLibraryExA, LoadLibraryExW, LoadLibraryW,
};
use windows_sys::Win32::System::Memory::{PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualProtect};

static ON: AtomicBool = AtomicBool::new(false);

/// Called once by the program when vkd3d-proton's DLLs were loaded.
pub fn set(on: bool) {
    ON.store(on, Relaxed);
}

/// Whether this run draws through vkd3d-proton on Windows.
pub fn on() -> bool {
    ON.load(Relaxed)
}

/// Whether a module name (a file name or a path, with or without `.dll`)
/// names AMD's Direct3D 12 driver module.
fn hidden(name: &[u8]) -> bool {
    let file = name.rsplit(|&b| b == b'\\' || b == b'/').next().unwrap_or(name);
    file.eq_ignore_ascii_case(b"amdxc64.dll") || file.eq_ignore_ascii_case(b"amdxc64")
}

fn hidden_wide(name: *const u16) -> bool {
    if name.is_null() {
        return false;
    }
    let mut bytes = Vec::with_capacity(64);
    // SAFETY: a NUL-terminated wide string the caller passed to the loader;
    // the length is bounded by MAX_PATH-sized names in practice, and capped.
    unsafe {
        for i in 0..32_768 {
            let c = *name.add(i);
            if c == 0 {
                break;
            }
            // Non-ASCII never matches the name; keep a placeholder.
            bytes.push(if c < 0x80 { c as u8 } else { b'?' });
        }
    }
    hidden(&bytes)
}

fn hidden_narrow(name: *const u8) -> bool {
    // SAFETY: a NUL-terminated string the caller passed to the loader.
    !name.is_null() && hidden(unsafe { CStr::from_ptr(name.cast()) }.to_bytes())
}

fn not_found() -> HMODULE {
    // SAFETY: plain thread-local error state.
    unsafe { SetLastError(ERROR_MOD_NOT_FOUND) };
    std::ptr::null_mut()
}

unsafe extern "system" fn get_module_handle_a(name: *const u8) -> HMODULE {
    if hidden_narrow(name) {
        return not_found();
    }
    // SAFETY: the caller's arguments, passed on.
    unsafe { GetModuleHandleA(name) }
}

unsafe extern "system" fn get_module_handle_w(name: *const u16) -> HMODULE {
    if hidden_wide(name) {
        return not_found();
    }
    // SAFETY: the caller's arguments, passed on.
    unsafe { GetModuleHandleW(name) }
}

unsafe extern "system" fn get_module_handle_ex_a(flags: u32, name: *const u8, out: *mut HMODULE) -> BOOL {
    if flags & GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS == 0 && hidden_narrow(name) {
        if !out.is_null() {
            // SAFETY: the caller's out pointer.
            unsafe { *out = std::ptr::null_mut() };
        }
        not_found();
        return 0;
    }
    // SAFETY: the caller's arguments, passed on.
    unsafe { GetModuleHandleExA(flags, name, out) }
}

unsafe extern "system" fn get_module_handle_ex_w(flags: u32, name: *const u16, out: *mut HMODULE) -> BOOL {
    if flags & GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS == 0 && hidden_wide(name) {
        if !out.is_null() {
            // SAFETY: the caller's out pointer.
            unsafe { *out = std::ptr::null_mut() };
        }
        not_found();
        return 0;
    }
    // SAFETY: the caller's arguments, passed on.
    unsafe { GetModuleHandleExW(flags, name, out) }
}

unsafe extern "system" fn load_library_a(name: *const u8) -> HMODULE {
    if hidden_narrow(name) {
        return not_found();
    }
    // SAFETY: the caller's arguments, passed on.
    unsafe { LoadLibraryA(name) }
}

unsafe extern "system" fn load_library_w(name: *const u16) -> HMODULE {
    if hidden_wide(name) {
        return not_found();
    }
    // SAFETY: the caller's arguments, passed on.
    unsafe { LoadLibraryW(name) }
}

unsafe extern "system" fn load_library_ex_a(name: *const u8, file: HANDLE, flags: LOAD_LIBRARY_FLAGS) -> HMODULE {
    if hidden_narrow(name) {
        return not_found();
    }
    // SAFETY: the caller's arguments, passed on.
    unsafe { LoadLibraryExA(name, file, flags) }
}

unsafe extern "system" fn load_library_ex_w(name: *const u16, file: HANDLE, flags: LOAD_LIBRARY_FLAGS) -> HMODULE {
    if hidden_wide(name) {
        return not_found();
    }
    // SAFETY: the caller's arguments, passed on.
    unsafe { LoadLibraryExW(name, file, flags) }
}

/// Ours in place of an imported loader function of this name.
fn replacement(name: &[u8]) -> Option<usize> {
    Some(match name {
        b"GetModuleHandleA" => get_module_handle_a as *const () as usize,
        b"GetModuleHandleW" => get_module_handle_w as *const () as usize,
        b"GetModuleHandleExA" => get_module_handle_ex_a as *const () as usize,
        b"GetModuleHandleExW" => get_module_handle_ex_w as *const () as usize,
        b"LoadLibraryA" => load_library_a as *const () as usize,
        b"LoadLibraryW" => load_library_w as *const () as usize,
        b"LoadLibraryExA" => load_library_ex_a as *const () as usize,
        b"LoadLibraryExW" => load_library_ex_w as *const () as usize,
        _ => return None,
    })
}

/// The DLLs a module imports the loader functions from.
fn loader_dll(name: &[u8]) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == b"kernel32.dll" || lower == b"kernelbase.dll" || lower.starts_with(b"api-ms-win-core-libraryloader-")
}

/// Replaces, in `module`'s import table, the loader functions it imports
/// by name with ours, which answer "not found" for `amdxc64.dll` and pass
/// anything else on. Returns how many slots were replaced.
///
/// # Safety
/// `module` is a 64-bit image loaded in this process that no other thread
/// is calling into yet.
pub unsafe fn hide_amd_extensions(module: *mut c_void) -> usize {
    let base = module.cast::<u8>();
    if base.is_null() {
        return 0;
    }
    // SAFETY: reads within a loaded image's headers and import table, as
    // the PE format lays them out; offsets come from the image itself.
    unsafe {
        let u16_at = |offset: usize| base.add(offset).cast::<u16>().read_unaligned();
        let u32_at = |offset: usize| base.add(offset).cast::<u32>().read_unaligned();
        let u64_at = |offset: usize| base.add(offset).cast::<u64>().read_unaligned();
        if u16_at(0) != 0x5A4D {
            return 0;
        }
        let nt = u32_at(0x3C) as usize;
        if u32_at(nt) != 0x0000_4550 {
            return 0;
        }
        let optional = nt + 24;
        // PE32+ only (this program is 64-bit).
        if u16_at(optional) != 0x020B {
            return 0;
        }
        // The import directory: the second data directory.
        let imports = u32_at(optional + 112 + 8) as usize;
        if imports == 0 {
            return 0;
        }
        let mut patched = 0;
        let mut descriptor = imports;
        loop {
            let lookup = u32_at(descriptor) as usize;
            let name = u32_at(descriptor + 12) as usize;
            let thunks = u32_at(descriptor + 16) as usize;
            if name == 0 && thunks == 0 {
                break;
            }
            let dll = CStr::from_ptr(base.add(name).cast()).to_bytes();
            // Without the lookup table the slots already hold addresses
            // and no names: those are left as they are.
            if lookup != 0 && loader_dll(dll) {
                let mut index = 0;
                loop {
                    let entry = u64_at(lookup + index * 8);
                    if entry == 0 {
                        break;
                    }
                    if entry & (1 << 63) == 0 {
                        let function = CStr::from_ptr(base.add(entry as u32 as usize + 2).cast()).to_bytes();
                        if let Some(ours) = replacement(function) {
                            let slot = base.add(thunks + index * 8).cast::<usize>();
                            let mut old: PAGE_PROTECTION_FLAGS = 0;
                            if VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old) != 0 {
                                slot.write_volatile(ours);
                                let mut ignored: PAGE_PROTECTION_FLAGS = 0;
                                VirtualProtect(slot.cast(), 8, old, &mut ignored);
                                patched += 1;
                            }
                        }
                    }
                    index += 1;
                }
            }
            descriptor += 20;
        }
        patched
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_amds_driver_module_in_any_spelling() {
        assert!(hidden(b"amdxc64.dll"));
        assert!(hidden(b"AMDXC64.DLL"));
        assert!(hidden(b"amdxc64"));
        assert!(hidden(br"C:\Windows\System32\amdxc64.dll"));
        assert!(!hidden(b"amdxc64x.dll"));
        assert!(!hidden(b"amdvlk64.dll"));
        assert!(!hidden(b"d3d12.dll"));
    }

    #[test]
    fn wide_names_are_compared_the_same() {
        let wide: Vec<u16> = "Amdxc64.dll".encode_utf16().chain([0]).collect();
        assert!(hidden_wide(wide.as_ptr()));
        let other: Vec<u16> = "gdi32.dll".encode_utf16().chain([0]).collect();
        assert!(!hidden_wide(other.as_ptr()));
        assert!(!hidden_wide(std::ptr::null()));
    }

    #[test]
    fn only_the_loader_dlls_are_patched() {
        assert!(loader_dll(b"KERNEL32.dll"));
        assert!(loader_dll(b"api-ms-win-core-libraryloader-l1-2-0.dll"));
        assert!(!loader_dll(b"dxgi.dll"));
        assert!(replacement(b"GetModuleHandleW").is_some());
        assert!(replacement(b"GetProcAddress").is_none());
    }

    #[test]
    fn a_patched_module_hides_the_driver_and_passes_the_rest_on() {
        // A copy of a system DLL that imports the loader functions, loaded
        // under its own name, patched, then asked through its own imports
        // is more than a unit test can set up; the replacements themselves
        // are checked here instead.
        let name: Vec<u16> = "kernel32.dll".encode_utf16().chain([0]).collect();
        // SAFETY: plain loader calls with NUL-terminated names.
        unsafe {
            assert!(!get_module_handle_w(name.as_ptr()).is_null());
            assert!(get_module_handle_a(c"amdxc64.dll".as_ptr().cast()).is_null());
            let mut out: HMODULE = std::ptr::dangling_mut();
            assert_eq!(get_module_handle_ex_a(0, c"amdxc64".as_ptr().cast(), &mut out), 0);
            assert!(out.is_null());
            assert!(load_library_a(c"amdxc64.dll".as_ptr().cast()).is_null());
        }
    }
}
