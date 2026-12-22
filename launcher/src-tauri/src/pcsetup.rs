//! System: checks of the PC that the usual crashes and slowdowns come from
//! (pagefile, NVIDIA shader heap profile, GPU choice, hardware scheduling,
//! driver, game files, remappers and overlays, RAM and disk), each with its
//! fix where one can be applied from here, and the import of saves from a
//! install of another build.
//!
//! The graphics preset by VRAM is decided here ([`recommended_preset`]) but
//! applied by the frontend, which owns the launcher config and settings.ini.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::Serialize;

use crate::config::Config;

pub(crate) mod dxr;
pub(crate) mod pagefile;
#[cfg(windows)]
pub(crate) mod rdna;
pub(crate) mod shaders;
mod sources;
pub(crate) use crate::platform::checks::*;
pub(crate) use shaders::{audit_shader_replace, check_shader_replace, resolve_shader_replace_dir};
pub(crate) use sources::{SaveSource, find_saves};
include!(concat!(env!("OUT_DIR"), "/shipped_shaders.rs"));

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CoreMismatch {
    pub launcher_build: &'static str,
    pub selected_build: String,
    pub selected: PathBuf,
    pub bundled: Option<PathBuf>,
}

pub(crate) fn core_mismatch(selected: &Path) -> Option<CoreMismatch> {
    if !cfg!(windows) || env!("VODKA_BUILD_ID") == "dev" {
        return None;
    }
    let launcher = std::env::current_exe().ok()?;
    compare_cores(
        selected,
        &launcher.with_file_name("ZvkVI-Motor.exe"),
        env!("VODKA_BUILD_ID"),
    )
}

/// Whether the selected runtime comes from the same build as this launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SelectedRuntime {
    Paired,
    /// Another build (`None`: no readable build stamp).
    Unpaired(Option<String>),
}

impl SelectedRuntime {
    fn of(runtime: Option<String>, launcher: &str) -> Self {
        match runtime {
            Some(id) if id == launcher => Self::Paired,
            other => Self::Unpaired(other),
        }
    }
}

fn compare_cores(
    selected: &Path,
    sibling: &Path,
    launcher_build: &'static str,
) -> Option<CoreMismatch> {
    use crate::updater::installed_build_id;

    // An unstamped custom runner isn't evidence of a different release.
    let resolved = selected.canonicalize().ok()?;
    let SelectedRuntime::Unpaired(Some(selected_build)) =
        SelectedRuntime::of(installed_build_id(&resolved), launcher_build)
    else {
        return None;
    };
    // A mixed installation can even have the old core beside the launcher.
    // Offer the picker in that case, never the same file as a replacement.
    let bundled = sibling
        .canonicalize()
        .ok()
        .filter(|candidate| {
            candidate != &resolved
                && crate::config::validate_path("larpExe", sibling).is_ok()
                && installed_build_id(candidate).as_deref() == Some(launcher_build)
        })
        .map(|_| sibling.to_owned());
    Some(CoreMismatch {
        launcher_build,
        selected_build,
        selected: selected.to_owned(),
        bundled,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Ok,
    Warn,
    Bad,
    Info,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub id: &'static str,
    pub title: &'static str,
    pub status: Status,
    pub detail: String,
    /// Label of the button that fixes it, when it can be fixed from here.
    pub fix: Option<&'static str>,
    /// The fix asks for administrator rights (one UAC prompt).
    pub admin: bool,
    /// The fix takes effect after a restart of Windows.
    pub reboot: bool,
    /// Label of a button that opens a preview of an exact, reversible change
    /// (never part of a bulk fix). `admin` and `reboot` describe it too.
    pub review: Option<&'static str>,
    /// VODKA's earlier change is still in place and can be undone here,
    /// even when the row is OK.
    pub restore: bool,
    /// A change is configured and waits for a restart of Windows.
    pub pending_restart: bool,
    /// Key of the manual steps the System page shows for this row.
    pub guide: Option<&'static str>,
}

impl Check {
    pub(crate) fn new(
        id: &'static str,
        title: &'static str,
        status: Status,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            id,
            title,
            status,
            detail: detail.into(),
            fix: None,
            admin: false,
            reboot: false,
            review: None,
            restore: false,
            pending_restart: false,
            guide: None,
        }
    }
    pub(crate) fn fix(mut self, label: &'static str, admin: bool, reboot: bool) -> Self {
        if self.status != Status::Ok {
            self.fix = Some(label);
            self.admin = admin;
            self.reboot = reboot;
        }
        self
    }
    pub(crate) fn review(mut self, label: &'static str, admin: bool, reboot: bool) -> Self {
        if self.status != Status::Ok {
            self.review = Some(label);
            self.admin = admin;
            self.reboot = reboot;
        }
        self
    }
    pub(crate) fn guide(mut self, key: &'static str) -> Self {
        self.guide = Some(key);
        self
    }
}

/// Recommended console profile and texture detail for a card with
/// `vram_gb` GB: Series S up to 10 GB, textures two levels down up to 6 GB
/// (suggested, never forced: the Setup tab applies it on request).
pub fn recommended_preset(vram_gb: f64) -> Option<(&'static str, &'static str)> {
    if vram_gb <= 0.0 {
        None
    } else if vram_gb < 7.0 {
        Some(("series-s", "2 levels down"))
    } else if vram_gb < 11.0 {
        Some(("series-s", "default"))
    } else {
        None
    }
}

#[derive(Debug, Default)]
pub(crate) struct Facts {
    #[cfg(windows)]
    pub(crate) gpu: String,
    #[cfg(windows)]
    pub(crate) vendor: u32,
    pub(crate) vram_gb: f64,
    /// NVIDIA's driver version (e.g. 572.16), from the user-mode driver version.
    #[cfg(windows)]
    pub(crate) nvidia_driver: Option<(u32, u32)>,
    /// Hardware (non-software) adapters.
    #[cfg(windows)]
    pub(crate) adapters: usize,
    /// LUID of the card shown by PC Setup (low part, high part).
    #[cfg(windows)]
    pub(crate) luid: Option<(u32, i32)>,
    /// The card shown can make the runtime's host device. False for the
    /// fallback named when no adapter can, whose own DXR tier says nothing
    /// about the game.
    #[cfg(windows)]
    pub(crate) host_usable: bool,
    /// Live scheduling state of the card shown by PC Setup.
    #[cfg(windows)]
    pub(crate) hags: Hags,
    #[cfg(windows)]
    pub(crate) ram_gb: f64,
}

pub(crate) fn check_preset(facts: &Facts, console: &str, texture: &str) -> Option<Check> {
    let (want_console, want_texture) = recommended_preset(facts.vram_gb)?;
    let title = "Settings for your VRAM";
    let ok = console == want_console && (want_texture == "default" || texture == want_texture);
    let wanted = if want_texture == "default" {
        "Series S".to_owned()
    } else {
        "Series S and Texture Detail −2 levels (fixes textures staying black or blurry on 6 GB cards)".to_owned()
    };
    Some(if ok {
        Check::new(
            "preset",
            title,
            Status::Ok,
            format!(
                "Matches the recommendation for {:.0} GB: {wanted}.",
                facts.vram_gb
            ),
        )
    } else {
        Check::new(
            "preset",
            title,
            Status::Warn,
            format!("Recommended for {:.0} GB: {wanted}.", facts.vram_gb),
        )
        .fix("Apply recommended", false, false)
    })
}

/// Files of the game dump whose absence the title asserts on.
const GAME_FILES: &[(&str, &str)] = &[
    ("appdata0.rpf", "appdata0.rpf next to the game executable"),
    (
        "data/ttdb/graphics/ttdb_graphics.ttpf",
        "data/ttdb/graphics/ttdb_graphics.ttpf",
    ),
];

pub(crate) fn check_game_files(game_dir: &Path) -> Check {
    let title = "Game files";
    if game_dir.as_os_str().is_empty() {
        return Check::new(
            "gamefiles",
            title,
            Status::Info,
            "Choose the game folder in Settings → Launcher → Folders first.",
        );
    }
    match crate::config::title_exe(game_dir) {
        Some(exe) => check_game_executable(&exe),
        None => Check::new(
            "gamefiles",
            title,
            Status::Bad,
            format!(
                "No executable named by {} in the game folder. Choose the game folder again.",
                crate::config::MANIFEST
            ),
        ),
    }
}

pub(crate) fn check_game_executable(exe: &Path) -> Check {
    use std::io::Read;
    let game_dir = exe.parent().unwrap_or(Path::new(""));
    let title = "Game files";
    let name = exe.file_name().unwrap_or_default().to_string_lossy();
    // Basic DOS header sanity check only. It does not identify supported builds.
    let mut header = [0; 64];
    if fs::File::open(exe)
        .and_then(|mut f| f.read_exact(&mut header))
        .is_err()
        || !header.starts_with(b"MZ")
    {
        return Check::new(
            "gamefiles",
            title,
            Status::Bad,
            format!(
                "Could not read a valid header from {name}. Check the game folder and verify the executable."
            ),
        );
    }
    let missing: Vec<&str> = GAME_FILES
        .iter()
        .filter(|(p, _)| !game_dir.join(p).is_file())
        .map(|(_, l)| *l)
        .collect();
    if missing.is_empty() {
        Check::new(
            "gamefiles",
            title,
            Status::Ok,
            "The files the game checks at start are there.",
        )
    } else {
        Check::new(
            "gamefiles",
            title,
            Status::Bad,
            format!("Missing: {}. Re-copy your game dump.", missing.join(", ")),
        )
    }
}

// Setup can fall back to the launcher directory for unrelated checks. Having
// a root directory therefore says nothing about whether the runner is valid.
#[cfg(windows)]
pub(crate) fn setup_runner(exe: &Path) -> Result<&Path> {
    crate::config::validate_path("larpExe", exe)?;
    Ok(exe)
}

#[cfg(windows)]
pub(crate) fn cpu_check(reason: String) -> Check {
    Check::new("cpu", "CPU", Status::Bad, reason)
}

#[cfg(all(test, windows))]
mod tests_contract;

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn setup_runner_rejects_invalid_checks_and_fixes() {
        let temp = tempfile::tempdir().unwrap();
        crate::config::write_test_title(temp.path(), b"fixture");
        let title = temp.path().join(crate::config::GAME_EXE);
        let launcher = temp.path().join("VODKA-Launcher.exe");
        let missing = temp.path().join("missing.exe");
        fs::write(&launcher, b"fixture").unwrap();

        for exe in [
            title.as_path(),
            launcher.as_path(),
            missing.as_path(),
            Path::new("relative.exe"),
        ] {
            assert!(setup_runner(exe).is_err(), "{}", exe.display());
            for id in ["nvprofile", "gpupref"] {
                assert!(setup_fix(id, exe).is_err(), "{id}: {}", exe.display());
            }
        }
        // Pagefile and DXR changes only go through their reviewed preview.
        assert!(setup_fix("pagefile", &title).is_err());
        assert!(setup_fix("dxr", &title).is_err());
        assert!(matches!(setup_fix("hags", &title), Ok(SetupFix::Hags)));
        assert!(matches!(
            setup_fix("shaders", &title),
            Ok(SetupFix::Shaders)
        ));
    }

    #[test]
    fn setup_runner_allows_a_renamed_runner_beside_the_title() {
        let temp = tempfile::tempdir().unwrap();
        crate::config::write_test_title(temp.path(), b"fixture");
        let runner = temp.path().join("portable.EXE");
        fs::write(&runner, b"fixture").unwrap();
        let exe = runner.as_path();
        assert_eq!(setup_runner(exe).unwrap(), exe);
        assert!(matches!(setup_fix("nvprofile", exe), Ok(SetupFix::NvProfile(p)) if p == exe));
        assert!(matches!(setup_fix("gpupref", exe), Ok(SetupFix::GpuPref(p)) if p == exe));
    }

    #[test]
    fn gpu_preference_matches_whole_fields_and_preserves_other_settings() {
        let current = "AutoHDREnable=1;GpuPreference=1;Other=ゲーム;GpuPreference=1;";
        let updated = high_performance_value(current);
        assert_eq!(updated, "GpuPreference=2;AutoHDREnable=1;Other=ゲーム;");
        assert_eq!(high_performance_value(&updated), updated);
        assert_eq!(high_performance_value(""), "GpuPreference=2;");
        for value in [updated.as_str(), "Other=1;gpupreference=2"] {
            let check = gpu_pref_check(Some(value));
            assert_eq!((check.status, check.fix), (Status::Ok, None));
        }
        for value in ["", current, "GpuPreference=20;", "OtherGpuPreference=2;"] {
            let check = gpu_pref_check(Some(value));
            assert_eq!(
                (check.status, check.fix),
                (Status::Warn, Some("Use High performance GPU"))
            );
        }
        let unreadable = gpu_pref_check(None);
        assert_eq!((unreadable.status, unreadable.fix), (Status::Info, None));
    }

    #[test]
    fn only_explicitly_disabled_hags_offers_an_admin_fix() {
        let on = hags_check(Some(2));
        assert_eq!((on.status, on.fix), (Status::Ok, None));
        let off = hags_check(Some(1));
        assert_eq!((off.status, off.fix), (Status::Warn, Some("Turn on")));
        assert!(off.admin && off.reboot);
        for mode in [None, Some(0), Some(3)] {
            let unknown = hags_check(mode);
            assert_eq!((unknown.status, unknown.fix), (Status::Info, None));
            assert!(!unknown.admin && !unknown.reboot);
        }
    }

    #[test]
    fn live_hags_state_wins_over_registry_intent() {
        for mode in [None, Some(0), Some(1), Some(2), Some(3)] {
            let on = hags_status(Hags::Enabled, mode);
            assert_eq!((on.status, on.fix), (Status::Ok, None));
            assert!(!on.admin && !on.reboot);
            let unsupported = hags_status(Hags::Unsupported, mode);
            assert_eq!((unsupported.status, unsupported.fix), (Status::Info, None));
            assert!(!unsupported.admin && !unsupported.reboot);
            assert!(unsupported.detail.contains("does not support"));

            let off = hags_status(Hags::Disabled, mode);
            assert_eq!(off.status, Status::Warn);
            if mode == Some(2) {
                assert!(off.detail.contains("restart Windows"));
                assert!(off.fix.is_none() && !off.admin && !off.reboot);
            } else {
                assert_eq!(off.fix, Some("Turn on"));
                assert!(off.admin && off.reboot);
            }

            let fallback = hags_status(Hags::Unavailable, mode);
            assert!(
                fallback
                    .detail
                    .to_ascii_lowercase()
                    .ends_with("could not be checked.")
            );
            assert_eq!(fallback.fix, (mode == Some(1)).then_some("Turn on"));
            match mode {
                Some(2) => assert_eq!(fallback.status, Status::Ok),
                Some(1) => assert_eq!(fallback.status, Status::Warn),
                _ => assert_eq!(fallback.status, Status::Info),
            }
        }
    }

    #[test]
    fn radeon_does_not_offer_nvidia_fixes() {
        let facts = Facts {
            vendor: 0x1002,
            gpu: "AMD Radeon".into(),
            vram_gb: 12.,
            ..Facts::default()
        };
        let check = check_gpu(&facts);
        assert_eq!(check.status, Status::Ok);
        assert!(check.fix.is_none());
        assert!(check_driver(&facts).is_none());
    }

    #[test]
    fn nvidia_versions_come_from_the_umd_version() {
        // 32.0.15.7216
        let umd = (32u64 << 48) | (15 << 16) | 7216;
        assert_eq!(nvidia_version(umd), Some((572, 16)));
        // 32.0.16.2147 → 621.47
        assert_eq!(
            nvidia_version((32u64 << 48) | (16 << 16) | 2147),
            Some((621, 47))
        );
        assert_eq!(nvidia_version(0), None);
        assert_eq!(nvidia_version((15 << 16) | 7242), None);
        assert_eq!(nvidia_version((32u64 << 48) | (15 << 16) | 10000), None);
    }
}

#[cfg(test)]
mod shared_tests {
    use super::*;

    const OLD_RUNTIME: &str = "88d765f72692-20261211220843";

    #[test]
    fn portable_core_offer_requires_a_different_selected_build_and_a_verified_sibling() {
        const CURRENT: &str = "926b76cb0a93-20261215054955";
        let temp = tempfile::tempdir().unwrap();
        let selected = temp.path().join("custom.exe");
        let sibling = temp.path().join("ZvkVI-Motor.exe");
        let stamp = |file: &Path, id: &str| {
            fs::write(file, format!("MZ\0VODKA-BUILD-ID:{id};")).unwrap();
        };
        let check = || compare_cores(&selected, &sibling, CURRENT);
        assert!(check().is_none());
        fs::write(&selected, b"custom").unwrap();
        assert!(check().is_none());
        stamp(&selected, OLD_RUNTIME);
        assert!(check().unwrap().bundled.is_none());
        fs::write(&sibling, b"unreadable stamp").unwrap();
        assert!(check().unwrap().bundled.is_none());
        stamp(&sibling, OLD_RUNTIME);
        assert!(check().unwrap().bundled.is_none());
        assert!(
            compare_cores(&sibling, &temp.path().join("./ZvkVI-Motor.exe"), CURRENT)
                .unwrap()
                .bundled
                .is_none()
        );
        stamp(&sibling, CURRENT);
        let offer = check().unwrap();
        assert_eq!(offer.selected, selected);
        assert_eq!(offer.selected_build, OLD_RUNTIME);
        assert_eq!(offer.launcher_build, CURRENT);
        assert_eq!(offer.bundled.as_ref(), Some(&sibling));
        stamp(&selected, CURRENT);
        assert!(check().is_none());
    }

    #[test]
    fn presets_follow_vram() {
        assert_eq!(recommended_preset(5.9), Some(("series-s", "2 levels down")));
        assert_eq!(recommended_preset(8.0), Some(("series-s", "default")));
        assert_eq!(recommended_preset(10.0), Some(("series-s", "default")));
        assert_eq!(recommended_preset(12.0), None);
        assert_eq!(recommended_preset(0.0), None);
    }

    #[test]
    fn game_files_require_a_readable_dos_header_and_the_startup_files() {
        assert_eq!(check_game_files(Path::new("")).status, Status::Info);
        let temp = tempfile::tempdir().unwrap();
        for (relative, _) in GAME_FILES {
            let file = temp.path().join(relative);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, b"fixture").unwrap();
        }
        assert_eq!(check_game_files(temp.path()).status, Status::Bad);
        crate::config::write_test_title(temp.path(), b"");
        let exe = temp.path().join(crate::config::GAME_EXE);
        assert_eq!(check_game_files(temp.path()).status, Status::Bad);
        for invalid in [b"".as_slice(), b"MZ", &[0; 64]] {
            fs::write(&exe, invalid).unwrap();
            assert_eq!(check_game_files(temp.path()).status, Status::Bad);
        }
        let mut header = [0; 64];
        header[..2].copy_from_slice(b"MZ");
        fs::write(exe, header).unwrap();
        assert_eq!(check_game_files(temp.path()).status, Status::Ok);
        fs::remove_file(temp.path().join(GAME_FILES[0].0)).unwrap();
        let missing = check_game_files(temp.path());
        assert_eq!(missing.status, Status::Bad);
        assert!(missing.detail.contains(GAME_FILES[0].1));
    }
}
