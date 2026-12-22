//! ZvkVI: a warning when the launcher runs inside another app's package.
//!
//! A process started by a packaged (MSIX) app, such as a store app or an
//! assistant that opens programs for you, runs in that package's file
//! system view: what it writes under `%APPDATA%` and `%LOCALAPPDATA%` goes
//! to `%LOCALAPPDATA%\Packages\<package>\LocalCache`. The launcher's
//! settings, play time and shader caches then live there, and the next
//! start from the shortcut finds none of them (a first run again, shaders
//! to prepare again). Asked once at the start; the default closes.

use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW,
};
use windows::core::PCWSTR;

const APPMODEL_ERROR_NO_PACKAGE: i32 = 15700;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentPackageFullName(length: *mut u32, name: *mut u16) -> i32;
}

/// The package this process runs in, if any.
fn package() -> Option<String> {
    let mut length = 0u32;
    // SAFETY: a length query with no buffer.
    let first = unsafe { GetCurrentPackageFullName(&mut length, std::ptr::null_mut()) };
    if first == APPMODEL_ERROR_NO_PACKAGE || length == 0 {
        return None;
    }
    let mut name = vec![0u16; length as usize];
    // SAFETY: a buffer of the length asked for.
    let second = unsafe { GetCurrentPackageFullName(&mut length, name.as_mut_ptr()) };
    if second != 0 {
        return Some(String::new());
    }
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    Some(String::from_utf16_lossy(&name[..end]))
}

/// True to go on: not in a package, `ZVKVI_ALLOW_PACKAGED=1`, or the player
/// chose to continue.
pub fn confirm() -> bool {
    let Some(name) = package() else { return true };
    if std::env::var("ZVKVI_ALLOW_PACKAGED").is_ok_and(|v| v.trim() == "1") {
        return true;
    }
    let shown = if name.is_empty() { "?".to_owned() } else { name };
    let text = format!(
        "O ZvkVI foi aberto de dentro de outro aplicativo ({shown}).\n\n\
         Assim o Windows guarda as configurações, as horas de jogo e os shaders na pasta desse aplicativo, \
         separados dos seus, e eles parecem sumir quando você abre o ZvkVI pelo atalho.\n\n\
         Feche e abra o ZvkVI pelo atalho da área de trabalho.\n\n\
         Continuar mesmo assim?"
    );
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let title: Vec<u16> = "ZvkVI".encode_utf16().chain([0]).collect();
    // SAFETY: terminated strings; no owner window yet.
    let answer = unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2)
    };
    answer == IDYES
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_test_process_runs_in_no_package_or_reports_one() {
        // Run from a terminal the tests see no package; inside a packaged
        // host they see its name. Either way the query does not fail.
        let _ = super::package();
    }
}
