//! vodka-rdna's own PC checks: the card it is made for, the AMD driver gate,
//! the RX 9000 memory tuning, the Windows Defender exclusion of the caches
//! and the drive the shader cache is on.

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::platform::checks::run;

use super::{Check, Facts, Status};

/// The launcher's settings folder, where the Defender stamp is kept (set at startup).
static BASE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

pub(crate) fn set_base(base: &Path) {
    let _ = BASE.set(base.to_owned());
}

pub(crate) fn base() -> PathBuf {
    BASE.get().cloned().unwrap_or_default()
}

pub(crate) fn check_gpu(facts: &Facts) -> Check {
    let title = "Graphics card";
    if facts.gpu.is_empty() {
        return Check::new("gpu", title, Status::Info, "Could not be read.");
    }
    let vram = format!("{} · {:.0} GB VRAM", facts.gpu, facts.vram_gb);
    match facts.vendor {
        0x1002 => Check::new(
            "gpu",
            title,
            Status::Ok,
            format!("{vram}. vodka-rdna is made for AMD Radeon cards (tested on an RX 7900 XTX)."),
        ),
        0x10de => Check::new(
            "gpu",
            title,
            Status::Info,
            format!("{vram}. On NVIDIA, VODKA itself (skuza-oss/vodka) is the build to use."),
        ),
        _ => Check::new(
            "gpu",
            title,
            Status::Warn,
            format!("{vram}. vodka-rdna is tested on AMD Radeon only."),
        ),
    }
}

/// The game's memory tuning on an RX 9000 (RDNA 4) card
/// (`hardware::RDNA4_MEMORY_ENV`): on by default there, unless the player
/// set one of its variables off (custom environment variables first, then
/// the launcher's own environment). Other AMD cards: off, said as info.
pub(crate) fn check_memory_tuning(
    facts: &Facts,
    custom_env: &std::collections::BTreeMap<String, String>,
) -> Option<Check> {
    memory_tuning(
        facts.vendor,
        crate::hardware::is_rdna4(Some(facts.vendor), Some(&facts.gpu)),
        |key| {
            custom_env
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v.clone())
                .or_else(|| std::env::var(key).ok())
        },
    )
}

fn memory_tuning(vendor: u32, rdna4: bool, set: impl Fn(&str) -> Option<String>) -> Option<Check> {
    let title = "Memory tuning (RX 9000)";
    if vendor != 0x1002 {
        return None;
    }
    if !rdna4 {
        return Some(Check::new(
            "memtuning",
            title,
            Status::Info,
            "Off: it is on by default for RX 9000 (RDNA 4) cards only. To try it, add LARP_SMART_TRIM=1 and LARP_VIEW_RESIDENCY=1 to the custom environment variables.",
        ));
    }
    let on = |v: &str| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true");
    let off = crate::hardware::RDNA4_MEMORY_ENV
        .iter()
        .any(|(key, _)| set(key).is_some_and(|v| !on(&v)));
    Some(if !off {
        Check::new(
            "memtuning",
            title,
            Status::Ok,
            "On: kept textures are trimmed in steps with small ones kept last, and textures unseen for a second are dropped early (LARP_SMART_TRIM, LARP_VIEW_RESIDENCY).",
        )
    } else {
        Check::new(
            "memtuning",
            title,
            Status::Info,
            "Turned off in your environment variables (LARP_SMART_TRIM or LARP_VIEW_RESIDENCY set to 0). Remove that to use the RX 9000 default.",
        )
    })
}

pub(crate) fn check_amd_driver(facts: &Facts) -> Option<Check> {
    if facts.vendor == 0x1002 {
        let amd_driver = crate::hardware::detect_amd_driver(Some(&facts.gpu));
        let title = "AMD Adrenalin driver";
        let min = crate::presets::MIN_AMD_DRIVER_STR;
        return Some(match amd_driver.as_deref() {
            Some(ver) if crate::presets::amd_driver_meets_minimum(ver) => {
                Check::new("driver", title, Status::Ok, format!("Adrenalin {ver} (meets required {min}+)."))
            }
            Some(ver) => Check::new(
                "driver",
                title,
                Status::Bad,
                format!("Adrenalin {ver} is older than required {min}. Update to the latest AMD Adrenalin driver to launch the game."),
            )
            .fix("Get latest AMD driver", false, false),
            None => Check::new(
                "driver",
                title,
                Status::Bad,
                format!("Could not verify AMD Adrenalin driver version (required: {min}+). Install the latest AMD Adrenalin driver to launch the game."),
            )
            .fix("Get latest AMD driver", false, false),
        });
    }
    None
}

const DEFENDER_STAMP_FILE: &str = "defender-exclusions.txt";

fn normalize_win_path(path: &str) -> String {
    let mut s = path.trim().replace('/', "\\");
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s.to_ascii_lowercase()
}

fn path_is_excluded(target: &str, exclusions: &[String]) -> bool {
    let target = normalize_win_path(target);
    if target.is_empty() {
        return false;
    }
    exclusions.iter().any(|raw| {
        let ex = normalize_win_path(raw);
        if ex.is_empty() {
            return false;
        }
        if target == ex {
            return true;
        }
        if ex.ends_with('\\') {
            target.starts_with(&ex)
        } else {
            target.starts_with(&ex) && target.as_bytes().get(ex.len()) == Some(&b'\\')
        }
    })
}

pub(crate) fn defender_target_paths(cache_dir: &Path, is_amd: bool) -> Vec<PathBuf> {
    let mut targets = Vec::new();
    if !cache_dir.as_os_str().is_empty() {
        targets.push(cache_dir.to_owned());
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        let amd_cache = local.join("AMD").join("DxCache");
        if is_amd || amd_cache.is_dir() {
            targets.push(amd_cache);
        }
    }
    let mut seen = std::collections::HashSet::new();
    targets.retain(|p| seen.insert(normalize_win_path(&p.to_string_lossy())));
    targets
}

#[derive(Debug, PartialEq, Eq)]
enum DefenderState {
    Unavailable,
    Off,
    AdminRequired,
    Exclusions(Vec<String>),
}

fn parse_defender_output(text: &str) -> DefenderState {
    let mut on = false;
    let mut exclusions = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line == "STATE=UNAVAILABLE" {
            return DefenderState::Unavailable;
        }
        if line == "STATE=OFF" {
            return DefenderState::Off;
        }
        if line == "STATE=ON" {
            on = true;
            continue;
        }
        if line == "ADMIN_REQUIRED" {
            return DefenderState::AdminRequired;
        }
        if let Some(path) = line.strip_prefix("EXCL=") {
            if !path.is_empty() {
                exclusions.push(path.to_owned());
            }
        }
    }
    if on {
        DefenderState::Exclusions(exclusions)
    } else {
        DefenderState::Unavailable
    }
}

#[cfg(windows)]
fn query_defender_state() -> DefenderState {
    let script = "$ErrorActionPreference='SilentlyContinue'; \
        $s = Get-MpComputerStatus; \
        if ($null -eq $s) { Write-Output 'STATE=UNAVAILABLE'; exit 0 }; \
        if (-not $s.RealTimeProtectionEnabled) { Write-Output 'STATE=OFF'; exit 0 }; \
        Write-Output 'STATE=ON'; \
        $p = Get-MpPreference; \
        if ($null -ne $p -and $null -ne $p.ExclusionPath) { \
          foreach ($e in $p.ExclusionPath) { \
            if ($e -like 'N/A:*') { Write-Output 'ADMIN_REQUIRED'; break }; \
            if ($e) { Write-Output ('EXCL=' + $e) } \
          } \
        }";
    match run(
        "powershell.exe",
        &["-NoProfile", "-NonInteractive", "-Command", script],
    ) {
        Some(text) => parse_defender_output(&text),
        None => DefenderState::Unavailable,
    }
}

#[cfg(not(windows))]
fn query_defender_state() -> DefenderState {
    DefenderState::Unavailable
}

fn read_defender_stamp(base: &Path) -> Vec<String> {
    fs::read_to_string(base.join(DEFENDER_STAMP_FILE))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn record_defender_stamp(base: &Path, paths: &[PathBuf]) {
    let mut existing = read_defender_stamp(base);
    for p in paths {
        let text = p.to_string_lossy().into_owned();
        if !path_is_excluded(&text, &existing) {
            existing.push(text);
        }
    }
    let _ = fs::create_dir_all(base);
    let _ = fs::write(base.join(DEFENDER_STAMP_FILE), existing.join("\n") + "\n");
}

pub(crate) fn check_defender(facts: &Facts, cache_dir: &Path, base: &Path) -> Check {
    let title = "Windows Defender cache exclusion";
    let targets = defender_target_paths(cache_dir, facts.vendor == 0x1002);
    if targets.is_empty() {
        return Check::new(
            "defender",
            title,
            Status::Info,
            "Choose the shader cache folder in Settings → Launcher → Folders first.",
        );
    }
    let list_text = |paths: &[PathBuf]| -> String {
        paths
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match query_defender_state() {
        DefenderState::Unavailable => Check::new(
            "defender",
            title,
            Status::Info,
            "Windows Defender was not detected.",
        ),
        DefenderState::Off => Check::new(
            "defender",
            title,
            Status::Ok,
            "Windows Defender real-time protection is off.",
        ),
        DefenderState::Exclusions(exclusions) => {
            let missing: Vec<PathBuf> = targets
                .iter()
                .filter(|p| !path_is_excluded(&p.to_string_lossy(), &exclusions))
                .cloned()
                .collect();
            if missing.is_empty() {
                record_defender_stamp(base, &targets);
                Check::new(
                    "defender",
                    title,
                    Status::Ok,
                    format!("Excluded from real-time scanning: {}.", list_text(&targets)),
                )
            } else {
                Check::new(
                    "defender",
                    title,
                    Status::Warn,
                    format!(
                        "Real-time scanning of ~84,000 cache files slows shader compilation. Not excluded yet: {}.",
                        list_text(&missing)
                    ),
                )
                .fix("Add Defender exclusions", true, false)
            }
        }
        DefenderState::AdminRequired => {
            let stamped = read_defender_stamp(base);
            let missing: Vec<PathBuf> = targets
                .iter()
                .filter(|p| !path_is_excluded(&p.to_string_lossy(), &stamped))
                .cloned()
                .collect();
            if missing.is_empty() {
                Check::new(
                    "defender",
                    title,
                    Status::Ok,
                    format!("Excluded via VODKA launcher: {}.", list_text(&targets)),
                )
            } else {
                Check::new(
                    "defender",
                    title,
                    Status::Warn,
                    format!(
                        "Real-time scanning of ~84,000 cache files slows shader compilation. Add exclusions for: {}.",
                        list_text(&missing)
                    ),
                )
                .fix("Add Defender exclusions", true, false)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DriveStorage {
    drive: String,
    bus_type: String,
    media_type: String,
    model: String,
}

fn parse_drive_storage(text: &str) -> Vec<DriveStorage> {
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let mut parts = line.splitn(4, '|');
        let Some(letter) = parts.next().map(str::trim).filter(|s| s.len() == 1) else {
            continue;
        };
        let bus_type = parts.next().unwrap_or("").trim().to_owned();
        let media_type = parts.next().unwrap_or("").trim().to_owned();
        let model = parts.next().unwrap_or("").trim().to_owned();
        let drive = format!("{}:", letter.to_ascii_uppercase());
        if !out.iter().any(|d: &DriveStorage| d.drive == drive) {
            out.push(DriveStorage {
                drive,
                bus_type,
                media_type,
                model,
            });
        }
    }
    out
}

#[cfg(windows)]
fn query_drive_storage() -> Vec<DriveStorage> {
    let script = "$ErrorActionPreference='SilentlyContinue'; \
        Get-Partition | Where-Object DriveLetter | ForEach-Object { \
          $d = Get-Disk -Number $_.DiskNumber; \
          $pd = Get-PhysicalDisk | Where-Object DeviceId -eq ([string]$_.DiskNumber) | Select-Object -First 1; \
          Write-Output ($_.DriveLetter + '|' + $d.BusType + '|' + $pd.MediaType + '|' + $d.FriendlyName) \
        }";
    run(
        "powershell.exe",
        &["-NoProfile", "-NonInteractive", "-Command", script],
    )
    .map(|text| parse_drive_storage(&text))
    .unwrap_or_default()
}

#[cfg(not(windows))]
fn query_drive_storage() -> Vec<DriveStorage> {
    Vec::new()
}

fn check_cache_drive_with(cache_dir: &Path, drives: &[DriveStorage]) -> Check {
    let title = "Shader cache drive (NVMe SSD)";
    if cache_dir.as_os_str().is_empty() {
        return Check::new(
            "cachedrive",
            title,
            Status::Info,
            "Choose the shader cache folder in Settings → Launcher → Folders first.",
        );
    }
    let Some(drive) = extract_drive(&cache_dir.to_string_lossy()) else {
        return Check::new(
            "cachedrive",
            title,
            Status::Info,
            "Could not identify the shader cache drive. Place the shader cache on an NVMe SSD for fastest compilation.",
        );
    };
    let nvme_drives: Vec<&str> = drives
        .iter()
        .filter(|d| d.bus_type.eq_ignore_ascii_case("nvme"))
        .map(|d| d.drive.as_str())
        .collect();
    let Some(info) = drives.iter().find(|d| d.drive == drive) else {
        return Check::new(
            "cachedrive",
            title,
            Status::Info,
            format!(
                "Could not detect storage type for {drive}. Place the shader cache on an NVMe SSD for fastest compilation."
            ),
        );
    };
    let label = if info.model.is_empty() {
        drive.clone()
    } else {
        format!("{drive} · {}", info.model)
    };
    if info.bus_type.eq_ignore_ascii_case("nvme") {
        Check::new(
            "cachedrive",
            title,
            Status::Ok,
            format!(
                "{label} is an NVMe SSD — ideal for compiling and loading ~84,000 shader cache files."
            ),
        )
    } else if info.media_type.eq_ignore_ascii_case("hdd") {
        let hint = if nvme_drives.is_empty() {
            "Move the shader cache to an SSD or NVMe SSD.".to_owned()
        } else {
            format!(
                "Move the shader cache to an NVMe SSD ({}).",
                nvme_drives.join(", ")
            )
        };
        Check::new(
            "cachedrive",
            title,
            Status::Bad,
            format!(
                "{label} is a mechanical HDD, which makes shader compilation very slow. {hint}"
            ),
        )
        .fix("Choose NVMe cache folder", false, false)
    } else if info.media_type.eq_ignore_ascii_case("ssd") {
        if nvme_drives.is_empty() {
            Check::new(
                "cachedrive",
                title,
                Status::Ok,
                format!("{label} is an SSD (no NVMe SSD detected on this PC)."),
            )
        } else {
            let bus = if info.bus_type.is_empty() {
                "SATA"
            } else {
                info.bus_type.as_str()
            };
            Check::new(
                "cachedrive",
                title,
                Status::Warn,
                format!(
                    "{label} is a {bus} SSD. Moving the shader cache to an NVMe SSD ({}) speeds up compiling ~84,000 cache files.",
                    nvme_drives.join(", ")
                ),
            )
            .fix("Choose NVMe cache folder", false, false)
        }
    } else {
        Check::new(
            "cachedrive",
            title,
            Status::Info,
            format!(
                "{label} (bus: {}, media: {}). Place the shader cache on an NVMe SSD for fastest compilation.",
                info.bus_type, info.media_type
            ),
        )
    }
}

pub(crate) fn check_cache_drive(cache_dir: &Path) -> Check {
    let drives = query_drive_storage();
    check_cache_drive_with(cache_dir, &drives)
}

/// Every check, for the launcher's config and the settings it read.

fn extract_drive(entry: &str) -> Option<String> {
    let trimmed = entry.trim().trim_start_matches(r"\??\");
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(format!("{}:", (bytes[0] as char).to_ascii_uppercase()))
    } else {
        None
    }
}

/// Adds the Defender exclusions of the shader caches (one UAC prompt).
pub(crate) fn apply_defender(cache_dir: &Path, base: &Path, amd: bool) -> anyhow::Result<String> {
    let targets = defender_target_paths(cache_dir, amd);
    anyhow::ensure!(
        !targets.is_empty(),
        "Choose the shader cache folder in Settings → Launcher → Folders first."
    );
    if !cache_dir.as_os_str().is_empty() {
        let _ = fs::create_dir_all(cache_dir);
    }
    let mut cmds = vec!["$ErrorActionPreference='Stop'".to_owned()];
    for p in &targets {
        let quoted = p.to_string_lossy().replace('\'', "''");
        cmds.push(format!("Add-MpPreference -ExclusionPath '{quoted}'"));
    }
    crate::platform::checks::elevated_powershell(&cmds.join("; "))?;
    record_defender_stamp(base, &targets);
    let joined = targets
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Ok(format!("Added Windows Defender exclusions for: {joined}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_tuning_is_on_for_rdna4_unless_set_off() {
        assert!(memory_tuning(0x10de, false, |_| None).is_none());
        let other = memory_tuning(0x1002, false, |_| None).unwrap();
        assert_eq!(other.status, Status::Info);
        let on = memory_tuning(0x1002, true, |_| None).unwrap();
        assert_eq!((on.id, on.status), ("memtuning", Status::Ok));
        let on = memory_tuning(0x1002, true, |_| Some("1".into())).unwrap();
        assert_eq!(on.status, Status::Ok);
        let off = memory_tuning(0x1002, true, |k| {
            (k == "LARP_VIEW_RESIDENCY").then(|| "0".into())
        })
        .unwrap();
        assert_eq!(off.status, Status::Info);
    }

    #[test]
    fn defender_exclusion_matching_and_parsing_work() {
        let excl = vec![
            r"C:\Users\Alice\AppData\Roaming\app.vglalala.vodka-rdna\".to_owned(),
            r"D:\".to_owned(),
        ];
        assert!(path_is_excluded(
            r"c:\users\alice\appdata\roaming\app.vglalala.vodka-rdna\cache",
            &excl
        ));
        assert!(path_is_excluded(
            r"C:/Users/Alice/AppData/Roaming/app.vglalala.vodka-rdna",
            &excl
        ));
        assert!(path_is_excluded(r"D:\Games\cache", &excl));
        assert!(!path_is_excluded(
            r"C:\Users\Alice\AppData\Roaming\app.vglalala.vodka-rdna-other",
            &excl
        ));
        assert!(!path_is_excluded(r"E:\cache", &excl));

        assert_eq!(parse_defender_output("STATE=OFF\n"), DefenderState::Off);
        assert_eq!(
            parse_defender_output("STATE=ON\nADMIN_REQUIRED\n"),
            DefenderState::AdminRequired
        );
        assert_eq!(
            parse_defender_output("STATE=ON\nEXCL=C:\\Cache\nEXCL=D:\\AMD\\DxCache\n"),
            DefenderState::Exclusions(vec!["C:\\Cache".into(), "D:\\AMD\\DxCache".into()])
        );
    }

    #[test]
    fn cache_drive_detects_nvme_sata_and_hdd() {
        let drives = parse_drive_storage(
            "C|NVMe|SSD|Lexar SSD ARES 2TB\n\
             E|SATA|SSD|Samsung 870 EVO\n\
             F|SATA|HDD|WDC WD40EZAZ\n",
        );
        assert_eq!(drives.len(), 3);

        let nvme = check_cache_drive_with(Path::new(r"C:\vodka\cache"), &drives);
        assert_eq!(nvme.status, Status::Ok);
        assert!(nvme.fix.is_none());

        let sata = check_cache_drive_with(Path::new(r"E:\vodka\cache"), &drives);
        assert_eq!(sata.status, Status::Warn);
        assert_eq!(sata.fix, Some("Choose NVMe cache folder"));
        assert!(sata.detail.contains("C:"));

        let hdd = check_cache_drive_with(Path::new(r"F:\vodka\cache"), &drives);
        assert_eq!(hdd.status, Status::Bad);
        assert_eq!(hdd.fix, Some("Choose NVMe cache folder"));
    }
}
