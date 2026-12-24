use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::settings::{self, DEFAULT, SETTINGS};

/// The title's manifest, beside its executable in every GDK game folder.
pub const MANIFEST: &str = "MicrosoftGame.config";

/// The executable the title's manifest names (`<Executable Name="...">`), when it is in `dir`.
pub fn title_exe(dir: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(dir.join(MANIFEST)).ok()?;
    manifest_exe(&text)
        .map(|name| dir.join(name))
        .filter(|exe| exe.is_file())
}

/// The first `<Executable Name="...">` of a manifest: a bare `.exe` file name, or None.
pub fn manifest_exe(text: &str) -> Option<&str> {
    let tag = &text[text.find("<Executable ")?..];
    let tag = &tag[..tag.find('>')?];
    let at = tag.find("Name=")? + "Name=".len();
    let quote = tag[at..]
        .chars()
        .next()
        .filter(|c| *c == '"' || *c == '\'')?;
    let rest = &tag[at + 1..];
    let name = &rest[..rest.find(quote)?];
    let bare = !name.is_empty() && !name.contains(['/', '\\', ':']);
    (bare && name.to_ascii_lowercase().ends_with(".exe")).then_some(name)
}

/// Whether `file` is the executable its folder's manifest names.
#[cfg_attr(windows, allow(dead_code))]
pub fn is_title_exe(file: &Path) -> bool {
    file.parent()
        .and_then(title_exe)
        .and_then(|exe| exe.file_name().map(|name| name.to_os_string()))
        .zip(file.file_name())
        .is_some_and(|(title, name)| title.eq_ignore_ascii_case(name))
}

/// Test fixtures name the title `title.exe` (see [`write_test_title`]).
#[cfg(test)]
pub const GAME_EXE: &str = "title.exe";

/// Test helper: a game folder whose manifest names `title.exe`, with that file in it.
#[cfg(test)]
pub fn write_test_title(dir: &Path, exe_bytes: &[u8]) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join(MANIFEST),
        r#"<Game><ExecutableList><Executable Name="title.exe" Id="Game" /></ExecutableList></Game>"#,
    )
    .unwrap();
    fs::write(dir.join("title.exe"), exe_bytes).unwrap();
}

#[cfg(test)]
mod manifest_tests {
    use super::manifest_exe;

    #[test]
    fn reads_the_executable_name() {
        let m = r#"<Game><ExecutableList><Executable Name="a_b.exe" Id="Game" TargetDeviceFamily="XboxSeries"/></ExecutableList></Game>"#;
        assert_eq!(manifest_exe(m), Some("a_b.exe"));
        assert_eq!(manifest_exe("<Executable Name='x.EXE'/>"), Some("x.EXE"));
    }

    #[test]
    fn refuses_paths_and_non_executables() {
        assert_eq!(manifest_exe(r#"<Executable Name="..\evil.exe"/>"#), None);
        assert_eq!(manifest_exe(r#"<Executable Name="C:evil.exe"/>"#), None);
        assert_eq!(manifest_exe(r#"<Executable Name="data.dll"/>"#), None);
        assert_eq!(manifest_exe("<Game/>"), None);
    }
}
pub const THEME_TOKENS: &[&str] = &[
    "bg",
    "bg-elevated",
    "surface",
    "surface-hover",
    "border",
    "border-strong",
    "fg",
    "fg-muted",
    "fg-subtle",
    "accent",
    "accent-fg",
    "ok",
    "warn",
    "danger",
];

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Paths {
    pub game_dir: PathBuf,
    pub larp_exe: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub bindings: PathBuf,
    pub shader_replace: PathBuf,
    /// Extra mods folder (`LARP_MODS_DIR`), searched before `mods` beside ZvkVI-Motor.exe.
    pub mods_dir: PathBuf,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayStationInput {
    #[default]
    Auto,
    Native,
    Sdl,
}

// Read the old checkbox only when the new selection is absent. A serde
// alias would reject configs containing both keys as a duplicate field.
mod ds_input {
    use super::PlayStationInput;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<PlayStationInput, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SavedInput {
            ds_input: Option<PlayStationInput>,
            #[serde(default)]
            ds_prefer_native: bool,
        }
        let saved = SavedInput::deserialize(deserializer)?;
        Ok(saved.ds_input.unwrap_or(if saved.ds_prefer_native {
            PlayStationInput::Native
        } else {
            PlayStationInput::Auto
        }))
    }

    pub fn serialize<S: Serializer>(
        mode: &PlayStationInput,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_map([("dsInput", mode)])
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LaunchOptions {
    pub console: String,
    pub resolution: String,
    pub skip_intro: bool,
    pub stream_budget: Option<u64>,
    pub card_budget: Option<u64>,
    pub kept_mips_mb: Option<u64>,
    pub ultimate_edition: bool,
    pub add_on_pack: bool,
    pub dlss_preset: String,
    pub dlss_int8: String,
    pub rt: String,
    pub mip_bias: Option<f32>,
    /// Zero lets the runtime choose based on the available CPU threads.
    pub subrender_workers: u8,
    pub lazy_pipelines: bool,
    pub prepare_mode: String,
    pub perf_overlay: bool,
    pub hide_pipeline_banner: bool,
    pub auto_minimize: bool,
    /// ZvkVI: "Playing Grand Theft Auto VI" on Discord while the game runs (`discord`).
    pub discord_presence: bool,
    pub auto_runtimes: bool,
    pub game_language: String,
    pub ultrawide: bool,
    pub disable_native_mods: bool,
    pub allow_tearing: bool,
    pub vsync: bool,
    pub async_compute: bool,
    pub weather_fix: bool,
    /// Restore missing rainfall during free roam.
    pub rain_fix: bool,
    /// ZvkVI, from Pinga 1.4.7: global illumination low/medium/high with ultra's lighting grid
    /// (`LARP_GI_FINE_GRID`): no blotches of indirect light crawling in interiors.
    pub gi_fine_grid: bool,
    /// ZvkVI: the ray-traced reflections of water at the screen's resolution, not half
    /// (`LARP_WATER_FULL_RES`).
    pub water_full_res: bool,
    pub gpu_crash_diagnostics: bool,
    #[serde(flatten, with = "ds_input")]
    pub ds_input: PlayStationInput,
    pub ds_triggers: bool,
    pub ds_trigger_strength: String,
    pub ds_lightbar: String,
    pub ds_haptics: bool,
    pub dstorage_cache_gb: Option<u64>,
    pub use_mfg_unlocker: bool,
    pub mfg_unlocker: PathBuf,
    /// Pipeline compile threads (`LARP_PIPELINE_WORKERS`, `--jobs`); `None` lets the game choose.
    pub pipeline_workers: Option<u8>,
    /// Language of the in-game F9/F10 overlays (`LARP_OVERLAY_LANG`); `auto` follows the launcher.
    pub overlay_language: String,
    /// Verbose logs and GPU debugging for a bug report (`LARP_DIAGNOSTIC` and friends).
    pub diagnostic_mode: bool,
    /// Start `vodka-znver5.exe` on an AMD Zen 5 CPU that runs it (`crate::cpu`).
    pub cpu_optimized: bool,
    /// The hardware-gated graphics tier (`crate::presets`); empty picks the highest unlocked one.
    pub graphics_preset: String,
    /// Unlocks every tier and the individual graphics settings.
    pub graphics_override: bool,
    /// Extra environment variables for the game, after the launcher's own.
    pub custom_env: BTreeMap<String, String>,
    /// ZvkVI: `dx12` (Windows' own Direct3D 12) or `vulkan`, the experimental
    /// route through the `vulkan` folder beside the core (`ZVKVI_GRAPHICS_API`).
    pub graphics_api: String,
    /// ZvkVI: which devices the game hears: `auto` (keyboard, mouse and
    /// controllers), `kbm` (keyboard and mouse only) or `pad` (controllers
    /// only) (`ZVKVI_INPUT_MODE`).
    pub input_mode: String,
}

impl LaunchOptions {
    /// Strips machine- and user-local fields (DLL path, DLC entitlements,
    /// language, mod/debug/window preferences) so shared profiles carry only
    /// portable graphics and input tuning.
    pub(crate) fn portable(&self) -> Self {
        let defaults = Self::default();
        Self {
            mfg_unlocker: defaults.mfg_unlocker,
            ultimate_edition: defaults.ultimate_edition,
            add_on_pack: defaults.add_on_pack,
            game_language: defaults.game_language,
            disable_native_mods: defaults.disable_native_mods,
            auto_minimize: defaults.auto_minimize,
            discord_presence: defaults.discord_presence,
            auto_runtimes: defaults.auto_runtimes,
            gpu_crash_diagnostics: defaults.gpu_crash_diagnostics,
            pipeline_workers: defaults.pipeline_workers,
            overlay_language: defaults.overlay_language,
            diagnostic_mode: defaults.diagnostic_mode,
            cpu_optimized: defaults.cpu_optimized,
            custom_env: defaults.custom_env,
            graphics_api: defaults.graphics_api,
            input_mode: defaults.input_mode,
            ..self.clone()
        }
    }

    /// Re-applies this machine's local and DLC fields onto a selected or
    /// imported profile so switching/deleting never drops entitlements or
    /// overwrites local paths.
    pub(crate) fn with_local_from(&self, local: &Self) -> Self {
        Self {
            mfg_unlocker: local.mfg_unlocker.clone(),
            ultimate_edition: local.ultimate_edition,
            add_on_pack: local.add_on_pack,
            game_language: local.game_language.clone(),
            disable_native_mods: local.disable_native_mods,
            auto_minimize: local.auto_minimize,
            discord_presence: local.discord_presence,
            auto_runtimes: local.auto_runtimes,
            gpu_crash_diagnostics: local.gpu_crash_diagnostics,
            pipeline_workers: local.pipeline_workers,
            overlay_language: local.overlay_language.clone(),
            diagnostic_mode: local.diagnostic_mode,
            cpu_optimized: local.cpu_optimized,
            custom_env: local.custom_env.clone(),
            graphics_api: local.graphics_api.clone(),
            input_mode: local.input_mode.clone(),
            ..self.clone()
        }
    }
}

impl Default for LaunchOptions {
    fn default() -> Self {
        Self {
            console: "series-s".into(),
            resolution: DEFAULT.into(),
            skip_intro: true,
            stream_budget: None,
            card_budget: None,
            kept_mips_mb: None,
            ultimate_edition: false,
            add_on_pack: false,
            dlss_preset: DEFAULT.into(),
            dlss_int8: "off".into(),
            rt: "hardware".into(),
            mip_bias: None,
            subrender_workers: 0,
            lazy_pipelines: true,
            prepare_mode: "full".into(),
            perf_overlay: false,
            hide_pipeline_banner: false,
            auto_minimize: true,
            discord_presence: true,
            auto_runtimes: true,
            game_language: "auto".into(),
            ultrawide: false,
            disable_native_mods: false,
            allow_tearing: true,
            vsync: false,
            async_compute: true,
            weather_fix: false,
            rain_fix: false,
            gi_fine_grid: true,
            water_full_res: false,
            gpu_crash_diagnostics: false,
            ds_input: PlayStationInput::Auto,
            ds_triggers: true,
            ds_trigger_strength: "strong".into(),
            ds_lightbar: "dynamic".into(),
            ds_haptics: true,
            dstorage_cache_gb: None,
            use_mfg_unlocker: false,
            mfg_unlocker: PathBuf::new(),
            pipeline_workers: None,
            overlay_language: "auto".into(),
            diagnostic_mode: false,
            cpu_optimized: true,
            graphics_preset: String::new(),
            graphics_override: false,
            custom_env: BTreeMap::new(),
            graphics_api: "dx12".into(),
            input_mode: "auto".into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Theme {
    pub preset: String,
    pub colors: settings::Values,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            preset: "ember".into(),
            colors: Default::default(),
        }
    }
}

pub(crate) use crate::platform::system_language;
fn default_language() -> String {
    "auto".into()
}

// Shared with the importer's validation hints.
pub(crate) const CONSOLES: &[&str] = &["series-x", "series-s"];
pub(crate) const DLSS_PRESETS: &[&str] = &["default", "M", "L", "K", "J", "E", "D", "C", "B", "A"];
pub(crate) const DLSS_INT8_MODES: &[&str] = &[
    "off",
    "auto-precision",
    "auto-performance",
    "m-int8",
    "m-perf",
    "l-int8",
    "l-perf",
];
// This core prepares shaders only, or shaders and pipelines (no Balanced).
pub(crate) const PREPARE_MODES: &[&str] = &["full", "fast"];
/// ZvkVI: the graphics routes the core takes (`ZVKVI_GRAPHICS_API`).
pub(crate) const GRAPHICS_APIS: &[&str] = &["dx12", "vulkan"];
/// ZvkVI: the input modes the core takes (`ZVKVI_INPUT_MODE`).
pub(crate) const INPUT_MODES: &[&str] = &["auto", "kbm", "pad"];
pub(crate) const MAX_BUDGET_MB: u64 = u64::MAX >> 20;
pub(crate) const MAX_CACHE_GB: u64 = u64::MAX >> 30;

pub const SUPPORTED_LANGUAGES: &[&str] = &[
    "auto", "ar", "en", "zh-CN", "zh-TW", "es", "pt-BR", "fr", "de", "ru", "it", "pl", "tr", "ja",
    "ko",
];

pub const SUPPORTED_GAME_LANGUAGES: &[&str] = &[
    "auto", "en-US", "fr-FR", "de-DE", "it-IT", "es-ES", "es-MX", "pt-BR", "pt-PT", "ru-RU",
    "pl-PL", "ko-KR", "zh-CN", "zh-TW",
];

pub const SUPPORTED_OVERLAY_LANGUAGES: &[&str] = &["auto", "en", "pt-BR", "zh-CN"];

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptHook {
    pub path: PathBuf,
    pub enabled: bool,
}

impl Default for ScriptHook {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            enabled: true,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModsConfig {
    pub enabled: bool,
    pub script_hooks: Vec<ScriptHook>,
}

impl Default for ModsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            script_hooks: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct SettingsProfile {
    pub launch: LaunchOptions,
    pub settings: settings::Values,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Config {
    #[cfg(target_os = "linux")]
    pub(crate) linux: crate::platform::Options,
    pub paths: Paths,
    pub launch: LaunchOptions,
    // The active profile lives in launch + settings.ini. Only inactive copies go in profiles.
    #[serde(rename = "activeProfile", alias = "active_profile")]
    pub active_profile: String,
    pub profiles: BTreeMap<String, SettingsProfile>,
    pub theme: Theme,
    /// Script hooks (`LARP_SCRIPT_HOOKS`) and the switch for every mod (`LARP_NO_MODS`).
    #[serde(default)]
    pub mods: ModsConfig,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(rename = "rememberWindowState")]
    pub remember_window_state: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            linux: Default::default(),
            paths: Paths::default(),
            launch: LaunchOptions::default(),
            active_profile: "Default".into(),
            profiles: BTreeMap::new(),
            theme: Theme::default(),
            mods: ModsConfig::default(),
            language: default_language(),
            remember_window_state: true,
        }
    }
}

impl Config {
    pub fn initial(base: &Path) -> Self {
        let mut config = crate::platform::initial(base);
        config.migrate_profiles();
        config
    }

    pub(crate) fn migrate_profiles(&mut self) -> bool {
        if self.active_profile != "Default" {
            return false;
        }
        // Do not rewrite an untouched legacy config just to add profile metadata.
        let data = &self.paths.data_dir;
        let customized = self.launch.portable() != LaunchOptions::default()
            || (!data.as_os_str().is_empty()
                && settings::load(data).map_or(true, |values| !values.is_empty()));
        if customized {
            self.active_profile = (1..)
                .map(|index| format!("Profile {index}"))
                .find(|name| {
                    !self
                        .profiles
                        .keys()
                        .any(|key| key.eq_ignore_ascii_case(name))
                })
                .expect("a free profile name");
        }
        customized
    }

    /// Read saved settings without migrating anything. Updates use this while they
    /// own settings, and window restoration uses it before bootstrap takes the lock.
    pub fn read_saved(base: &Path) -> Result<Option<Self>> {
        let path = base.join("launcher-config.json");
        match fs::read_to_string(&path) {
            Ok(json) => {
                // Windows editors may add a UTF-8 byte order mark on each save.
                serde_json::from_str(json.trim_start_matches('\u{feff}'))
                    .map(Some)
                    .with_context(|| format!("Reading {}", path.display()))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).with_context(|| format!("Opening {}", path.display())),
        }
    }

    pub fn load(base: &Path) -> Result<Self> {
        match Self::read_saved(base)? {
            Some(mut config) => {
                #[cfg(target_os = "linux")]
                crate::platform::Environment::capture().populate(&mut config)?;
                let beside = env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(Path::to_owned));
                let mut dirty = crate::platform::migrate_core(&mut config.paths, beside.as_deref());
                let workers = config.launch.subrender_workers;
                if workers != 0 && !(5..=8).contains(&workers) {
                    config.launch.subrender_workers = workers.clamp(5, 8);
                    dirty = true;
                }
                if !PREPARE_MODES.contains(&config.launch.prepare_mode.as_str()) {
                    config.launch.prepare_mode = "full".into();
                    dirty = true;
                }
                if !GRAPHICS_APIS.contains(&config.launch.graphics_api.as_str()) {
                    config.launch.graphics_api = "dx12".into();
                    dirty = true;
                }
                if !INPUT_MODES.contains(&config.launch.input_mode.as_str()) {
                    config.launch.input_mode = "auto".into();
                    dirty = true;
                }
                // The old Mods switch is the launch option now (`LARP_NO_MODS`).
                if !config.mods.enabled {
                    config.mods.enabled = true;
                    config.launch.disable_native_mods = true;
                    dirty = true;
                }
                if let Some(workers) = config.launch.pipeline_workers {
                    let clamped = workers.clamp(1, 32);
                    if clamped != workers {
                        config.launch.pipeline_workers = Some(clamped);
                        dirty = true;
                    }
                }
                if !SUPPORTED_OVERLAY_LANGUAGES.contains(&config.launch.overlay_language.as_str()) {
                    config.launch.overlay_language = "auto".into();
                    dirty = true;
                }
                if config.launch.rt != "hardware" {
                    config.launch.rt = "hardware".into();
                    dirty = true;
                }
                if !SUPPORTED_LANGUAGES.contains(&config.language.as_str()) {
                    config.language = default_language();
                    dirty = true;
                }
                if !SUPPORTED_GAME_LANGUAGES.contains(&config.launch.game_language.as_str()) {
                    config.launch.game_language = "auto".into();
                    dirty = true;
                }
                if config.migrate_profiles() || dirty {
                    let _ = config.save(base);
                }
                Ok(config)
            }
            None => {
                crate::platform::ready(base)?;
                Ok(Self::initial(base))
            }
        }
    }

    pub fn save(&self, base: &Path) -> Result<()> {
        self.validate()?;
        #[cfg(target_os = "linux")]
        let saved = &crate::platform::for_storage(self);
        #[cfg(windows)]
        let saved = self;
        let mut bytes = serde_json::to_vec_pretty(saved)?;
        bytes.push(b'\n');
        settings::atomic_write(&base.join("launcher-config.json"), &bytes)
    }

    pub fn validate(&self) -> Result<()> {
        #[cfg(target_os = "linux")]
        self.linux.overrides()?;
        let options = &self.launch;
        ensure!(
            CONSOLES.contains(&options.console.as_str()),
            "Choose a console"
        );
        ensure!(
            options.resolution == DEFAULT
                || SETTINGS.iter().any(|def| {
                    def.key == "resolution"
                        && def
                            .choices
                            .iter()
                            .any(|choice| choice.text == options.resolution)
                }),
            "Choose a supported resolution"
        );
        ensure!(
            DLSS_PRESETS.contains(&options.dlss_preset.as_str()),
            "Choose a supported DLSS preset"
        );
        ensure!(
            DLSS_INT8_MODES.contains(&options.dlss_int8.as_str()),
            "Choose a supported DLSS INT8 mode"
        );
        ensure!(
            matches!(options.rt.as_str(), "hardware" | "off"),
            "Choose a ray tracing mode"
        );
        ensure!(
            SUPPORTED_LANGUAGES.contains(&self.language.as_str()),
            "Choose a supported launcher language"
        );
        ensure!(
            SUPPORTED_GAME_LANGUAGES.contains(&options.game_language.as_str()),
            "Choose a supported game language"
        );
        ensure!(
            options.mip_bias.is_none_or(f32::is_finite),
            "Mip bias must be a finite number"
        );
        ensure!(
            PREPARE_MODES.contains(&options.prepare_mode.as_str()),
            "Choose a supported shader preparation mode"
        );
        ensure!(
            GRAPHICS_APIS.contains(&options.graphics_api.as_str()),
            "Choose DirectX 12 or Vulkan"
        );
        ensure!(
            INPUT_MODES.contains(&options.input_mode.as_str()),
            "Choose an input mode"
        );
        ensure!(
            options.graphics_preset.is_empty()
                || matches!(
                    options.graphics_preset.as_str(),
                    "low" | "medium" | "high" | "ultra"
                ),
            "Choose a supported graphics preset"
        );
        ensure!(
            SUPPORTED_OVERLAY_LANGUAGES.contains(&options.overlay_language.as_str()),
            "Choose a supported F10 menu language"
        );
        ensure!(
            options
                .pipeline_workers
                .is_none_or(|n| (1..=32).contains(&n)),
            "Shader compilation threads must be between 1 and 32"
        );
        ensure!(
            matches!(options.subrender_workers, 0 | 5..=8),
            "Choose Auto to match your CPU or select 5 to 8 rendering threads."
        );
        for (label, value) in [
            ("Stream budget", options.stream_budget),
            ("Card budget", options.card_budget),
        ] {
            ensure!(
                value.is_none_or(|amount| (1..=MAX_BUDGET_MB).contains(&amount)),
                "{label} must be a positive number of MB"
            );
        }
        ensure!(
            options
                .dstorage_cache_gb
                .is_none_or(|amount| amount <= MAX_CACHE_GB),
            "DirectStorage cache cap is too large"
        );
        ensure!(
            matches!(
                self.theme.preset.as_str(),
                "ember" | "obsidian" | "paper" | "vice" | "ocean" | "leonida" | "zinc" | "chalk"
            ),
            "Unknown theme"
        );
        const RESERVED_ENV_KEYS: &[&str] = &[
            "PATH",
            "PATHEXT",
            "SYSTEMROOT",
            "WINDIR",
            "COMSPEC",
            "APPDATA",
            "LOCALAPPDATA",
            "USERPROFILE",
            "TEMP",
            "TMP",
            "LARP_GAME_DIR",
            "LARP_DATA_DIR",
            "LARP_CACHE_DIR",
            "LARP_SHADER_REPLACE",
            "LARP_MFG_UNLOCKER",
            "LARP_DLSS_PATH",
            "LARP_FSR_PATH",
            "LARP_XESS_PATH",
            "LARP_STREAMLINE_DIR",
            "LARP_MNK_BINDINGS",
        ];
        let mut seen_upper = std::collections::HashSet::with_capacity(options.custom_env.len());
        for (key, value) in &options.custom_env {
            ensure!(
                !key.is_empty()
                    && key.len() <= 128
                    && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "Invalid environment variable name: {key}"
            );
            let upper = key.to_ascii_uppercase();
            ensure!(
                !RESERVED_ENV_KEYS.contains(&upper.as_str()),
                "Cannot override managed or system environment variable: {key}"
            );
            ensure!(
                seen_upper.insert(upper),
                "Duplicate environment variable name (case-insensitive): {key}"
            );
            ensure!(
                !value.contains(['\0', '\r', '\n']),
                "Invalid environment variable value for {key}"
            );
        }
        for (key, value) in &self.theme.colors {
            let digits = value.strip_prefix('#').unwrap_or("");
            ensure!(
                THEME_TOKENS.contains(&key.as_str())
                    && digits.len() == 6
                    && digits.bytes().all(|digit| digit.is_ascii_hexdigit()),
                "Invalid theme color {key}"
            );
        }
        Ok(())
    }
}

pub fn absolute(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "Choose an absolute path");
    // Keep the user-facing Windows path syntax for arguments and environment variables.
    Ok(path.to_owned())
}

fn is_in_source_tree(path: &Path) -> bool {
    // Test fixtures can live under the checkout when TMP is on the build drive.
    // Still check markers inside each fixture, including the path picker contract.
    #[cfg(test)]
    let temp = env::temp_dir().canonicalize().ok();
    let mut ancestors = path.ancestors();
    #[cfg(test)]
    let mut ancestors = ancestors
        .by_ref()
        .take_while(|dir| Some(*dir) != temp.as_deref());
    ancestors.any(|dir| dir.join(".larp-root").is_file())
}

pub fn writable_dir(path: &Path) -> Result<PathBuf> {
    let path = absolute(path)?;
    let parent = path
        .ancestors()
        .find(|dir| dir.exists())
        .context("This drive does not exist")?;
    let resolved = parent.canonicalize()?;
    ensure!(resolved.is_dir(), "{} is a file", parent.display());
    ensure!(
        !is_in_source_tree(&resolved),
        "Choose a folder outside the VODKA source tree"
    );
    Ok(path)
}

pub fn data_dir(path: &Path) -> Result<PathBuf> {
    ensure!(
        !path.as_os_str().is_empty(),
        "Choose the data directory in Settings → Launcher → Folders first."
    );
    let dir = writable_dir(path)?;
    writable_dir(&dir.join("7952987A"))?;
    Ok(dir)
}

/// A custom runner may have any name, including in the title directory.
/// Check both the saved name and the file it points at before launching (#1456).
pub fn validate_runner_target(path: &Path) -> Result<()> {
    let resolved = path.canonicalize().ok();
    check_runner_names(path, resolved.as_deref())
}

fn check_runner_names(path: &Path, resolved: Option<&Path>) -> Result<()> {
    const LAUNCHER: &str =
        "That is the launcher itself. Check the VODKA core in Settings → Launcher → Folders.";
    for candidate in std::iter::once(path).chain(resolved) {
        if let Some(name) = candidate.file_name() {
            let title = candidate.parent().and_then(title_exe);
            ensure!(
                title
                    .as_deref()
                    .and_then(Path::file_name)
                    .is_none_or(|title| !name.eq_ignore_ascii_case(title)),
                "Check the VODKA core in Settings → Launcher → Folders."
            );
            ensure!(
                !name.eq_ignore_ascii_case("vodka-launcher.exe")
                    && !name.eq_ignore_ascii_case("larp-launcher.exe")
                    && !name.eq_ignore_ascii_case("ZvkVI.exe"),
                LAUNCHER
            );
        }
    }
    if let Some(given) = resolved
        && let Ok(current) = env::current_exe().and_then(|p| p.canonicalize())
    {
        ensure!(given != current, LAUNCHER);
    }
    Ok(())
}

pub fn validate_path(key: &str, path: &Path) -> Result<()> {
    match key {
        "gameDir" => {
            ensure!(
                title_exe(&absolute(path)?).is_some(),
                "Select the game folder (the one with {MANIFEST} and the executable it names)"
            );
        }
        "larpExe" => {
            ensure!(
                absolute(path)?.is_file()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
                "Check the VODKA core in Settings → Launcher → Folders."
            );
            validate_runner_target(path)?;
        }
        "dataDir" => {
            data_dir(path)?;
        }
        "cacheDir" => {
            writable_dir(path)?;
        }
        "modsDir" => {
            ensure!(
                path.as_os_str().is_empty() || absolute(path)?.is_dir(),
                "Select a mods folder"
            );
        }
        "shaderReplace" => {
            ensure!(
                path.as_os_str().is_empty() || absolute(path)?.is_dir(),
                "Select a shader replacement folder"
            );
        }
        "bindings" | "mfgUnlocker" => {
            let ext = if key == "bindings" { "ini" } else { "dll" };
            ensure!(
                path.as_os_str().is_empty()
                    || (absolute(path)?.is_file()
                        && path
                            .extension()
                            .is_some_and(|given| given.eq_ignore_ascii_case(ext))),
                "Select an existing .{ext} file"
            );
        }
        _ => anyhow::bail!("Unknown path field"),
    }
    Ok(())
}

#[cfg(any(windows, test))]
pub fn migrate_core_exe(paths: &mut Paths, beside: Option<&Path>) -> bool {
    migrate_core_for_build(paths, beside, env!("VODKA_BUILD_ID"))
}

#[cfg(any(windows, test))]
fn migrate_core_for_build(paths: &mut Paths, beside: Option<&Path>, build: &str) -> bool {
    // A release must not persist an unverified replacement before the UI can
    // present the choice. Local dev builds have no comparable release stamp.
    let replacement = |path: &Path| {
        validate_path("larpExe", path).is_ok()
            && (build == "dev"
                || crate::updater::installed_build_id(path).as_deref() == Some(build))
    };
    let is_legacy_name = paths
        .larp_exe
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("larp.exe"));
    if is_legacy_name && let Some(parent) = paths.larp_exe.parent() {
        let sibling = parent.join("ZvkVI-Motor.exe");
        if replacement(&sibling) {
            paths.larp_exe = sibling;
            return true;
        }
    }
    if (paths.larp_exe.as_os_str().is_empty() || !paths.larp_exe.is_file())
        && let Some(dir) = beside
    {
        let beside_vodka = dir.join("ZvkVI-Motor.exe");
        if replacement(&beside_vodka) {
            paths.larp_exe = beside_vodka;
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_runtimes_defaults_on_and_round_trips_without_forking_default() {
        let mut config: Config =
            serde_json::from_str(r#"{"launch":{"autoMinimize":false}}"#).unwrap();
        assert!(config.launch.auto_runtimes);
        config.launch.auto_runtimes = false;
        let saved = serde_json::to_value(&config).unwrap();
        assert_eq!(saved["launch"]["autoRuntimes"], false);
        let mut restored: Config = serde_json::from_value(saved).unwrap();
        assert!(!restored.launch.auto_runtimes);
        assert!(!restored.migrate_profiles());
    }

    #[test]
    fn runner_check_uses_both_selected_and_resolved_names() {
        let temp = tempfile::tempdir().unwrap();
        write_test_title(temp.path(), b"MZ");
        let alias = Path::new("custom-runner.exe");
        let game_path = temp.path().join("title.exe");
        let game = game_path.as_path();
        let launcher = Path::new("VODKA-Launcher.exe");
        assert!(check_runner_names(alias, Some(game)).is_err());
        assert!(check_runner_names(game, Some(alias)).is_err());
        assert!(check_runner_names(alias, Some(launcher)).is_err());
        assert!(check_runner_names(launcher, None).is_err());
        assert!(check_runner_names(alias, Some(Path::new("ZvkVI-Motor.exe"))).is_ok());
    }

    #[test]
    fn playstation_input_migrates_the_checkbox_and_round_trips_one_choice() {
        use PlayStationInput::{Auto, Native, Sdl};
        for (json, expected) in [
            (r#"{}"#, Auto),
            (r#"{"launch":{}}"#, Auto),
            (r#"{"launch":{"dsPreferNative":false}}"#, Auto),
            (r#"{"launch":{"dsPreferNative":true}}"#, Native),
            (r#"{"launch":{"dsPreferNative":true,"dsInput":"sdl"}}"#, Sdl),
            (
                r#"{"launch":{"dsInput":"auto","dsPreferNative":true}}"#,
                Auto,
            ),
        ] {
            let config: Config = serde_json::from_str(json).unwrap();
            assert_eq!(config.launch.ds_input, expected);
        }
        let mut config = Config::default();
        config.launch.ds_triggers = false;
        config.launch.ds_haptics = false;
        config.launch.ds_trigger_strength = "weak".into();
        config.launch.ds_lightbar = "amber".into();
        for (mode, value) in [(Native, "native"), (Sdl, "sdl"), (Auto, "auto")] {
            config.launch.ds_input = mode;
            config.validate().unwrap();
            let saved = serde_json::to_value(&config).unwrap();
            assert_eq!(saved["launch"]["dsInput"], value);
            assert!(saved["launch"].get("dsPreferNative").is_none());
            assert_eq!(serde_json::from_value::<Config>(saved).unwrap(), config);
        }
    }

    #[test]
    fn old_configs_keep_full_preparation_and_modes_round_trip() {
        let mut config: Config =
            serde_json::from_str(r#"{"launch": {"lazyPipelines": true}}"#).unwrap();
        assert_eq!(config.launch.prepare_mode, "full");
        for mode in ["fast", "balanced", "full"] {
            config.launch.prepare_mode = mode.into();
            config.validate().unwrap();
            let saved = serde_json::to_value(&config).unwrap();
            assert_eq!(saved["launch"]["prepareMode"], mode);
            let restored = serde_json::from_value::<Config>(saved).unwrap();
            assert_eq!(restored.launch.prepare_mode, mode);
            assert!(restored.launch.lazy_pipelines);
        }
        config.launch.prepare_mode = "unsupported".into();
        assert!(config.validate().is_err());
    }

    #[test]
    fn seeds_default_for_new_users_and_preserves_legacy_settings_in_profile_one() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Config::load(dir.path()).unwrap().active_profile, "Default");
        let data = dir.path().join("data");
        let path = settings::path(&data);
        settings::atomic_write(&path, b"[picture]\nupscaler = dlss\n").unwrap();
        let legacy =
            serde_json::json!({ "paths": { "dataDir": data }, "launch": { "vsync": true } });
        fs::write(dir.path().join("launcher-config.json"), legacy.to_string()).unwrap();

        let loaded = Config::load(dir.path()).unwrap();
        assert_eq!(loaded.active_profile, "Profile 1");
        assert!(loaded.launch.vsync);
        assert!(!loaded.profiles.contains_key("Default"));
        assert_eq!(settings::load(&data).unwrap()["upscaler"], "dlss");
        assert_eq!(Config::load(dir.path()).unwrap(), loaded);
    }

    #[test]
    fn migrates_launch_or_ini_customizations_independently_and_skips_local_paths() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        let file = base.join("launcher-config.json");
        let data = base.join("data");
        for (launch, ini, expected) in [
            (
                serde_json::json!({"mfgUnlocker":"local.dll"}),
                "",
                "Default",
            ),
            (serde_json::json!({"mipBias":-0.5}), "", "Profile 1"),
            (serde_json::json!({}), "frame_warp = on\n", "Profile 1"),
        ] {
            settings::atomic_write(&settings::path(&data), ini.as_bytes()).unwrap();
            fs::write(
                &file,
                serde_json::json!({"paths":{"dataDir":data},"launch":launch}).to_string(),
            )
            .unwrap();
            let loaded = Config::load(base).unwrap();
            assert_eq!(loaded.active_profile, expected);
            assert_eq!(Config::load(base).unwrap(), loaded);
        }
    }

    #[test]
    fn dlss_int8_defaults_to_off_and_validates_modes() {
        let mut config: Config =
            serde_json::from_str(r#"{"launch": {"dlssPreset": "K"}}"#).unwrap();
        assert_eq!(config.launch.dlss_int8, "off");
        for mode in [
            "off",
            "auto-precision",
            "auto-performance",
            "m-int8",
            "m-perf",
            "l-int8",
            "l-perf",
        ] {
            config.launch.dlss_int8 = mode.into();
            config.validate().unwrap();
        }
        config.launch.dlss_int8 = "unsupported".into();
        assert_eq!(
            config.validate().unwrap_err().to_string(),
            "Choose a supported DLSS INT8 mode"
        );
    }

    #[test]
    fn launcher_language_follows_windows_unless_explicitly_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launcher-config.json");
        for (json, expected) in [
            ("{}", "auto"),
            (r#"{"language":"en"}"#, "en"),
            (r#"{"language":"ar"}"#, "ar"),
            (r#"{"language":"ja"}"#, "ja"),
            (r#"{"language":"unknown"}"#, "auto"),
        ] {
            fs::write(&path, json).unwrap();
            let config = Config::load(dir.path()).unwrap();
            assert_eq!(config.language, expected);
            assert_eq!(config.launch.game_language, "auto");
            config.validate().unwrap();
        }
    }

    #[test]
    fn loads_a_config_saved_with_a_utf8_bom() {
        // Windows PowerShell and older Notepad write UTF-8 with a byte order mark.
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("custom data");
        let json = serde_json::json!({
            "paths": { "dataDir": data },
            "language": "de",
            "launch": { "console": "series-x" }
        });
        for prefix in ["\u{feff}", "\u{feff}\u{feff}"] {
            fs::write(
                dir.path().join("launcher-config.json"),
                format!("{prefix}{json}"),
            )
            .unwrap();
            let loaded = Config::load(dir.path()).unwrap();
            assert_eq!(loaded.paths.data_dir, data);
            assert_eq!(loaded.language, "de");
            assert_eq!(loaded.launch.console, "series-x");
        }
    }

    #[test]
    fn migrates_legacy_rt_off_to_hardware() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("launcher-config.json"),
            r#"{"launch": {"rt": "off"}}"#,
        )
        .unwrap();
        let loaded = Config::load(dir.path()).unwrap();
        assert_eq!(loaded.launch.rt, "hardware");
    }

    #[test]
    fn release_migration_never_persists_an_unverified_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let bundled = dir.path().join("ZvkVI-Motor.exe");
        let current = "926b76cb0a93-20261215054955";
        for name in ["missing.exe", "larp.exe"] {
            let original = dir.path().join(name);
            let mut paths = Paths {
                larp_exe: original.clone(),
                ..Paths::default()
            };
            for bytes in [
                "unstamped",
                "MZ\0VODKA-BUILD-ID:88d765f72692-20261211220843;",
            ] {
                fs::write(&bundled, bytes).unwrap();
                assert!(!migrate_core_for_build(
                    &mut paths,
                    Some(dir.path()),
                    current
                ));
                assert_eq!(paths.larp_exe, original);
            }
            fs::write(&bundled, format!("MZ\0VODKA-BUILD-ID:{current};")).unwrap();
            assert!(migrate_core_for_build(
                &mut paths,
                Some(dir.path()),
                current
            ));
            assert_eq!(paths.larp_exe, bundled);
        }
    }

    #[test]
    fn migrates_legacy_larp_exe_to_vodka_exe() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("larp.exe");
        let vodka = dir.path().join("ZvkVI-Motor.exe");
        fs::write(&legacy, b"old").unwrap();
        fs::write(
            &vodka,
            format!("MZ\0VODKA-BUILD-ID:{};", env!("VODKA_BUILD_ID")),
        )
        .unwrap();
        let mut paths = Paths {
            larp_exe: legacy,
            ..Paths::default()
        };
        assert!(migrate_core_exe(&mut paths, None));
        assert_eq!(paths.larp_exe, vodka);
    }

    #[test]
    fn config_round_trips_paths_launch_and_palette() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::initial(dir.path());
        config.active_profile = "Profile 1".into();
        config.launch.resolution = "2560x1440".into();
        config.launch.card_budget = Some(6144);
        config.theme.preset = "paper".into();
        config
            .theme
            .colors
            .insert("accent".into(), "#333333".into());
        config.save(dir.path()).unwrap();
        assert_eq!(Config::load(dir.path()).unwrap(), config);
        config
            .theme
            .colors
            .insert("accent".into(), "#xyzxyz".into());
        assert!(config.save(dir.path()).is_err());
        assert_eq!(
            Config::load(dir.path()).unwrap().theme.colors["accent"],
            "#333333"
        );
    }

    #[cfg(windows)]
    #[test]
    fn existing_subdir_finds_portable_folders_only_when_present() {
        let install = tempfile::tempdir().unwrap();
        fs::create_dir(install.path().join("cache")).unwrap();
        fs::write(install.path().join("data"), b"").unwrap();

        assert_eq!(
            crate::platform::existing_subdir(install.path(), "cache"),
            Some(install.path().join("cache"))
        );
        assert_eq!(
            crate::platform::existing_subdir(install.path(), "data"),
            None,
            "a file is not a folder"
        );
        assert_eq!(
            crate::platform::existing_subdir(install.path(), "missing"),
            None
        );
        assert_eq!(
            crate::platform::existing_subdir(Path::new(""), "src"),
            None,
            "an unset directory never resolves against the working directory"
        );
    }
}
