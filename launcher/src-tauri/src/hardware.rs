use serde::{Deserialize, Serialize};

use crate::presets::{self, MIN_AMD_DRIVER_STR};

pub(crate) use crate::platform::detect;
pub(crate) use detect as for_diagnostics;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AdditionalAdapter {
    pub gpu: String,
    pub vram_bytes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_version: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hardware {
    pub gpu: Option<String>,
    pub arch: String,
    pub vendor_id: Option<u32>,
    pub vram_bytes: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_height: Option<u32>,
    pub logical_cores: usize,
    pub os: String,
    pub driver: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_version: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) additional_adapters: Vec<AdditionalAdapter>,
    /// The AMD driver, memory tiers and CPU facts this fork's checks use.
    #[serde(flatten, default)]
    pub rdna: RdnaFacts,
}

/// What vodka-rdna adds to the adapter facts: the RX 9000 memory tuning,
/// the AMD driver gate, the hardware-gated graphics tier and the CPU class.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RdnaFacts {
    /// An AMD Radeon RX 9000 (RDNA 4) card ([`is_rdna4`]).
    pub rdna4: bool,
    pub ram_bytes: Option<u64>,
    /// The installed Adrenalin version, highest among the registry's entries.
    pub amd_driver: Option<String>,
    pub amd_driver_ok: bool,
    pub min_amd_driver: String,
    /// The highest graphics tier the card's VRAM and the RAM unlock (`crate::presets`).
    pub max_preset: String,
    pub cpu: Cpu,
}

impl Default for RdnaFacts {
    fn default() -> Self {
        Self {
            rdna4: false,
            ram_bytes: None,
            amd_driver: None,
            amd_driver_ok: true,
            min_amd_driver: MIN_AMD_DRIVER_STR.to_owned(),
            max_preset: presets::Tier::Low.id().to_owned(),
            cpu: Cpu::default(),
        }
    }
}

impl RdnaFacts {
    /// The facts for a card (`vendor_id`, `gpu`, `vram`) on this PC.
    pub fn detect(vendor_id: Option<u32>, gpu: Option<&str>, vram: Option<usize>) -> Self {
        let ram_bytes = total_ram();
        let amd = vendor_id == Some(0x1002);
        let amd_driver = if amd { detect_amd_driver(gpu) } else { None };
        let amd_driver_ok = !amd
            || amd_driver
                .as_deref()
                .is_some_and(presets::amd_driver_meets_minimum);
        let vram_gb = vram.unwrap_or(0) as f64 / (1u64 << 30) as f64;
        let ram_gb = ram_bytes.unwrap_or(0) as f64 / (1u64 << 30) as f64;
        Self {
            rdna4: is_rdna4(vendor_id, gpu),
            ram_bytes,
            amd_driver,
            amd_driver_ok,
            min_amd_driver: MIN_AMD_DRIVER_STR.to_owned(),
            max_preset: presets::max_unlocked_tier(vram_gb, ram_gb).id().to_owned(),
            cpu: cpu(),
        }
    }
}

#[cfg(windows)]
fn total_ram() -> Option<u64> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut memory = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the sized structure is filled by the system.
    unsafe { GlobalMemoryStatusEx(&mut memory) }
        .ok()
        .map(|()| memory.ullTotalPhys)
}

#[cfg(not(windows))]
fn total_ram() -> Option<u64> {
    None
}

/// The CPU as the game sizes its pipeline and shader compile workers by
/// (`larp_core::cpu`): name, core design, cores and compute class.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Cpu {
    /// The marketing name, `None` when the CPU reports none.
    pub name: Option<String>,
    /// The core design (`Zen4`, `AlderLake`, `Unknown`).
    pub arch: String,
    pub p_cores: usize,
    pub e_cores: usize,
    pub threads: usize,
    /// Throughput in Zen 3 core equivalents, one decimal.
    pub compute: f32,
    /// `low`, `mid`, `high` or `enthusiast`.
    pub tier: String,
}

pub fn cpu() -> Cpu {
    use larp_core::cpu::Tier;
    let p = larp_core::cpu::profile();
    let compute = p.compute();
    let t = &p.topology;
    Cpu {
        name: (!p.brand.is_empty()).then(|| p.brand.clone()),
        arch: format!("{:?}", p.arch),
        p_cores: t.p_cores,
        e_cores: t.e_cores,
        threads: t.logical,
        compute: (compute.total() * 10.0).round() / 10.0,
        tier: match compute.tier() {
            Tier::Low => "low",
            Tier::Mid => "mid",
            Tier::High => "high",
            Tier::Enthusiast => "enthusiast",
        }
        .to_owned(),
    }
}

/// The game's memory tuning turned on by default on an RDNA 4 card: the
/// kept mip textures trimmed in steps with small ones last
/// (`LARP_SMART_TRIM`), and fine ones unseen for a second dropped early
/// (`LARP_VIEW_RESIDENCY`), on RDNA 4 only. A value the player set (their environment or the custom
/// environment variables) wins.
pub const RDNA4_MEMORY_ENV: &[(&str, &str)] =
    &[("LARP_SMART_TRIM", "1"), ("LARP_VIEW_RESIDENCY", "1")];

/// Whether the adapter is an AMD RDNA 4 card: AMD's vendor ID and a name of
/// the RX 9000 series ("Radeon RX 9070 XT", "RX 9060 XT") or of the
/// workstation R9000 series ("Radeon AI PRO R9700").
pub fn is_rdna4(vendor_id: Option<u32>, gpu: Option<&str>) -> bool {
    if vendor_id != Some(0x1002) {
        return false;
    }
    let Some(gpu) = gpu else { return false };
    let upper = gpu.to_ascii_uppercase();
    // "RX" or "R" then optional spaces, then 9 and three more digits.
    let series = |prefix: &str| {
        upper.match_indices(prefix).any(|(at, _)| {
            let before_ok = upper[..at]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_ascii_alphanumeric());
            let rest = upper[at + prefix.len()..].trim_start();
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            before_ok && digits.len() == 4 && digits.starts_with('9')
        })
    };
    series("RX") || series("R")
}

#[cfg(windows)]
fn query_reg_output(args: &[&str]) -> Option<String> {
    let out = crate::process::command("reg.exe")
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(windows)]
fn extract_reg_value(section: &str, name: &str) -> Option<String> {
    section.lines().find_map(|line| {
        let line = line.trim();
        let rest = line.strip_prefix(name)?;
        if !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let rest = rest.trim_start();
        let (_kind, data) = rest.split_once(char::is_whitespace)?;
        let val = data.trim();
        (!val.is_empty()).then(|| val.to_owned())
    })
}

#[cfg(any(windows, test))]
type DriverVersion = ((u32, u32, u32), String);

#[cfg(any(windows, test))]
fn newest(current: Option<DriverVersion>, candidate: DriverVersion) -> DriverVersion {
    match current {
        Some(previous) if previous.0 >= candidate.0 => previous,
        _ => candidate,
    }
}

/// Reads the installed AMD Adrenalin software version (e.g. `"26.11.2"`) from Windows registry.
/// Prefers the display adapter subkey matching `gpu_name`, then any AMD display adapter subkey
/// (highest version), then `HKLM\SOFTWARE\AMD\CN`.
#[cfg(windows)]
pub fn detect_amd_driver(gpu_name: Option<&str>) -> Option<String> {
    const DISPLAY_CLASS: &str =
        r"HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

    let mut matched = None;
    let mut best_any = None;

    if let Some(output) =
        query_reg_output(&["query", DISPLAY_CLASS, "/s", "/v", "RadeonSoftwareVersion"])
    {
        let mut current_key = String::new();
        for line in output.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("HKEY_") {
                current_key = trimmed.to_owned();
                continue;
            }
            if let Some(ver) = extract_reg_value(trimmed, "RadeonSoftwareVersion") {
                if let Some(parsed) = presets::parse_amd_driver_version(&ver) {
                    if let Some(target_gpu) = gpu_name
                        && !current_key.is_empty()
                        && let Some(desc_out) =
                            query_reg_output(&["query", &current_key, "/v", "DriverDesc"])
                        && let Some(desc) = extract_reg_value(&desc_out, "DriverDesc")
                        && desc.eq_ignore_ascii_case(target_gpu)
                    {
                        matched = Some(newest(matched, (parsed, ver.clone())));
                    }
                    best_any = Some(newest(best_any, (parsed, ver)));
                }
            }
        }
    }

    if let Some((_, ver)) = matched.or(best_any) {
        return Some(ver);
    }

    query_reg_output(&[
        "query",
        r"HKLM\SOFTWARE\AMD\CN",
        "/v",
        "RadeonSoftwareVersion",
    ])
    .and_then(|out| extract_reg_value(&out, "RadeonSoftwareVersion"))
}

#[cfg(not(windows))]
pub fn detect_amd_driver(_gpu_name: Option<&str>) -> Option<String> {
    None
}

/// The display size that Ultrawide fills when Resolution is Auto. Without a
/// requested size the game reads the primary display itself, accepting the
/// range of `auto_res` in larp-ultrawide's options.rs.
pub(crate) fn ultrawide_display(
    ultrawide: bool,
    display: Option<(u32, u32)>,
) -> Option<(u32, u32)> {
    display.filter(|(width, height)| {
        ultrawide && (640..=7680).contains(width) && (360..=4320).contains(height)
    })
}

/// The output size of an Auto resolution, matching outputSize in controls.ts.
pub(crate) fn auto_output(console: &str, ultrawide: bool, display: Option<(u32, u32)>) -> String {
    match ultrawide_display(ultrawide, display) {
        Some((width, height)) => format!("{width}x{height}"),
        None => default_resolution(console, display).into(),
    }
}

// Keep the ordering policy in sync with outputSize in controls.ts.
pub(crate) fn default_resolution(console: &str, display: Option<(u32, u32)>) -> &'static str {
    let x = console == "series-x";
    let Some((width, height)) = display else {
        return if x { "3840x2160" } else { "1920x1080" };
    };
    let cap = if x { 3840 * 2400 } else { 2560 * 1440 };
    crate::settings::SETTINGS
        .iter()
        .find(|def| def.key == "resolution")
        .unwrap()
        .choices
        .iter()
        .filter_map(|choice| {
            let (w, h) = choice.text.split_once('x')?;
            let (w, h) = (w.parse::<u32>().ok()?, h.parse::<u32>().ok()?);
            let same_aspect = u64::from(w) * u64::from(height) == u64::from(h) * u64::from(width);
            (w <= width && h <= height && w * h <= cap)
                .then_some(((same_aspect, w * h), choice.text))
        })
        .max_by_key(|&(rank, _)| rank)
        .map_or("1280x720", |(_, size)| size)
}

#[test]
fn auto_resolution_respects_display_aspect_and_console_budget() {
    for (display, s, x) in [
        (None, "1920x1080", "3840x2160"),
        (Some((3840, 2400)), "1920x1200", "3840x2400"),
        (Some((3840, 2160)), "2560x1440", "3840x2160"),
        (Some((3440, 1440)), "2560x1440", "3440x1440"),
        (Some((2880, 1800)), "1920x1200", "2560x1600"),
        (Some((1366, 768)), "1280x720", "1280x720"),
        (Some((1024, 600)), "1280x720", "1280x720"),
    ] {
        assert_eq!(default_resolution("series-s", display), s);
        assert_eq!(default_resolution("series-x", display), x);
        assert_eq!(auto_output("series-s", false, display), s);
        assert_eq!(auto_output("series-x", false, display), x);
    }
}

#[test]
fn auto_ultrawide_output_is_the_display_size() {
    for console in ["series-s", "series-x"] {
        for (w, h) in [
            (3840, 1600),
            (5120, 2160),
            (5120, 1440),
            (3440, 1440),
            (2560, 1080),
            (1920, 1080),
        ] {
            assert_eq!(auto_output(console, true, Some((w, h))), format!("{w}x{h}"));
        }
        // The game leaves these to the standard choice as well.
        for display in [
            None,
            Some((7681, 2160)),
            Some((5120, 4321)),
            Some((639, 360)),
            Some((640, 359)),
        ] {
            assert_eq!(
                auto_output(console, true, display),
                default_resolution(console, display)
            );
        }
    }
    for (display, s, x) in [
        ((3840, 1600), "2560x1440", "3440x1440"),
        ((5120, 2160), "2560x1440", "3840x2160"),
        ((2560, 1080), "1920x1080", "1920x1080"),
    ] {
        assert_eq!(auto_output("series-s", false, Some(display)), s);
        assert_eq!(auto_output("series-x", false, Some(display)), x);
    }
}

pub(crate) fn architecture(name: Option<&str>) -> String {
    adapter_family(name.unwrap_or_default()).into()
}

// Keep this classifier in sync with larp-gpu's overlay/advisor.rs.
fn adapter_family(adapter: &str) -> &'static str {
    let lower = adapter.trim_end_matches('\0').to_ascii_lowercase();
    // Workstation model numbers overlap multiple GeForce generations.
    if lower.contains("rtx") {
        for word in lower.split_ascii_whitespace() {
            match word {
                "blackwell" => return "blackwell",
                "ada" => return "ada",
                "quadro" => return "turing",
                _ => {}
            }
        }
    }
    if let Some((_, suffix)) = lower.split_once("rx") {
        let model = suffix.trim_start().as_bytes();
        if model.iter().take_while(|b| b.is_ascii_digit()).count() == 4 {
            return match model[0] {
                b'6' => "rdna2",
                b'7' => "rdna3",
                b'9' => "rdna4",
                _ => "unknown",
            };
        }
    }
    let name = lower.replace(' ', "");
    for (model, arch) in [
        ("titanrtx", "turing"),
        ("rtxa", "ampere"),
        ("rtx2050", "ampere"),
        ("rtx20", "turing"),
        ("gtx16", "turing"),
        ("rtx30", "ampere"),
        ("rtx40", "ada"),
        ("rtx50", "blackwell"),
        ("intel(r)arc", "arc"),
        ("intelarc", "arc"),
    ] {
        if name.contains(model) {
            return arch;
        }
    }
    "unknown"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_json_round_trips_with_and_without_driver_version() {
        let mut json = serde_json::json!({
            "gpu": "RTX 3070", "arch": "ampere", "vendorId": 0x10de,
            "vramBytes": 8589934592u64, "logicalCores": 8, "os": "Windows",
            "driver": "572.42",
        });
        let old: Hardware = serde_json::from_value(json.clone()).unwrap();
        assert!(old.driver_version.is_none());
        assert_eq!(serde_json::to_value(old).unwrap(), json);

        json["driverVersion"] = "32.0.15.7242 (NVIDIA 572.42)".into();
        json["additionalAdapters"] = serde_json::json!([
            {"gpu": "Intel Arc", "vramBytes": 0, "driverVersion": "32.0.101.6559"},
            {"gpu": "Other", "vramBytes": 1024},
        ]);
        let current: Hardware = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(serde_json::to_value(current).unwrap(), json);
    }

    #[test]
    fn adapter_names_identify_only_known_families() {
        for (name, arch) in [
            ("GeForce RTX 2080 Ti", "turing"),
            ("card0 NVIDIA GeForce RTX 3070 Laptop GPU", "ampere"),
            ("rtx4060ti", "ada"),
            ("NVIDIA GeForce RTX 5090 D", "blackwell"),
            ("AMD Radeon RX 6700 XT", "rdna2"),
            ("Radeon RX 7900XTX", "rdna3"),
            ("RX 9070 XT", "rdna4"),
            ("Intel(R) Arc(TM) A770 Graphics", "arc"),
            ("Intel Arc B580", "arc"),
            ("Intel UHD Graphics", "unknown"),
            ("GeForce GTX 1660 SUPER", "turing"),
            ("NVIDIA TITAN RTX", "turing"),
            ("Quadro RTX 5000", "turing"),
            ("RTX 2050", "ampere"),
            ("RTX A4000", "ampere"),
            ("RTX A5000", "ampere"),
            ("RTX A6000", "ampere"),
            ("RTX 2000 Ada", "ada"),
            ("NVIDIA RTX 5000 Ada Generation", "ada"),
            (
                "NVIDIA RTX PRO 6000 Blackwell Workstation Edition",
                "blackwell",
            ),
            ("AMD Radeon RX 640", "unknown"),
            ("Radeon RX 640 4GB", "unknown"),
            ("Radeon RX 790", "unknown"),
            ("Radeon RX7900XTX", "rdna3"),
            ("AMD Radeon RX 67000", "unknown"),
            ("AMD Radeon RX 580", "unknown"),
            ("Microsoft Basic Display Adapter", "unknown"),
        ] {
            assert_eq!(architecture(Some(name)), arch, "{name}");
        }
        assert_eq!(architecture(None), "unknown");
    }

    #[test]
    fn neural_rendering_receives_the_adapter_name_and_pci_vendor_even_without_a_driver_version() {
        for (name, vendor) in [
            (Some("NVIDIA GeForce RTX 2060"), Some(0x10de)),
            (Some("NVIDIA GeForce RTX 3070 Laptop GPU"), Some(0x10de)),
            (Some("NVIDIA GeForce RTX 4090 D"), Some(0x10de)),
            (Some("NVIDIA GeForce RTX 5070 Ti"), Some(0x10de)),
            (Some("NVIDIA GeForce GTX 1660"), Some(0x10de)),
            (Some("AMD Radeon RX 7900 XTX"), Some(0x1002)),
            (None, None),
        ] {
            let hardware = Hardware {
                arch: architecture(name),
                gpu: name.map(str::to_owned),
                vendor_id: vendor,
                vram_bytes: None,
                display_width: None,
                display_height: None,
                logical_cores: 8,
                os: "Windows".into(),
                driver: None,
                driver_version: None,
                additional_adapters: vec![],
                rdna: Default::default(),
            };
            let json = serde_json::to_value(hardware).unwrap();
            assert_eq!(json["gpu"].as_str(), name);
            assert_eq!(json["arch"], architecture(name));
            assert_eq!(json["vendorId"].as_u64(), vendor.map(u64::from));
        }
    }
}

#[cfg(test)]
mod rdna_tests {
    #[test]
    fn newest_driver_is_independent_of_registry_order() {
        let newer = ((26, 11, 2), String::from("26.11.2"));
        let older = ((26, 8, 1), String::from("26.8.1"));
        assert_eq!(super::newest(Some(newer.clone()), older.clone()), newer);
        assert_eq!(super::newest(Some(older), newer.clone()), newer);
    }

    use super::is_rdna4;

    #[test]
    fn rdna4_is_the_rx_9000_and_r9000_series_of_amd_only() {
        for name in [
            "AMD Radeon RX 9070 XT",
            "AMD Radeon RX 9070",
            "AMD Radeon RX 9070 GRE",
            "AMD Radeon RX 9060 XT",
            "AMD Radeon RX9070XT",
            "AMD Radeon AI PRO R9700",
        ] {
            assert!(is_rdna4(Some(0x1002), Some(name)), "{name}");
        }
        for name in [
            "AMD Radeon RX 7900 XTX",
            "AMD Radeon RX 6800 XT",
            "AMD Radeon RX 580",
            "AMD Radeon(TM) 890M Graphics",
            "AMD Radeon RX 90",
            "AMD Radeon PRO W7900",
        ] {
            assert!(!is_rdna4(Some(0x1002), Some(name)), "{name}");
        }
        assert!(!is_rdna4(Some(0x10de), Some("NVIDIA GeForce RTX 9070")));
        assert!(!is_rdna4(None, Some("AMD Radeon RX 9070 XT")));
        assert!(!is_rdna4(Some(0x1002), None));
    }
}
