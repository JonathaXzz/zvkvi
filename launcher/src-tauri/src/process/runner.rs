use super::*;

const MAX_LAUNCHER_LOG_BYTES: u64 = 5 * 1024 * 1024;

fn open_launcher_log(logs: &Path) -> std::io::Result<File> {
    fs::create_dir_all(logs)?;
    let path = logs.join("launcher.log");
    if path
        .metadata()
        .is_ok_and(|meta| meta.len() > MAX_LAUNCHER_LOG_BYTES)
    {
        // Rename replaces the previous backup. If a reader blocks rotation,
        // keep appending to the existing log without losing either file.
        let _ = fs::rename(&path, logs.join("launcher.log.1"));
    }
    OpenOptions::new().create(true).append(true).open(path)
}

/// Warns in Logs before Play / Prepare Shaders when foreign files (other
/// forks' shader packs) are mixed into VODKA's `shader-replace/` folder.
pub(super) fn warn_foreign_shaders(config: &Config, root: &Path, output: &mut Output) {
    let Some(dir) = crate::pcsetup::resolve_shader_replace_dir(config, root) else {
        return;
    };
    let audit = crate::pcsetup::audit_shader_replace(&dir);
    if audit.foreign_files.is_empty() {
        return;
    }
    let marker = if audit.has_foreign_marker {
        " (another fork's shader pack detected)"
    } else {
        ""
    };
    output.note(format!(
        "Warning: found {} foreign file(s) in shader-replace{marker}. Foreign shader packs can cause missing pipelines or a black 3D world. Open System → Health → Remove foreign shaders to clean it.",
        audit.foreign_files.len(),
    ));
}

/// Makes sure `root/shader-replace/` holds the replacement shaders this version goes with
/// (`runtimes::sync_shader_pack`) before Play or Prepare Shaders, unless a custom
/// `shader_replace` folder is set. Offline, the existing local shaders stay.
pub(super) fn sync_og_shaders(
    config: &Config,
    root: &Path,
    output: &mut Output,
) -> Result<()> {
    if !config.paths.shader_replace.as_os_str().is_empty() {
        return Ok(());
    }
    output.message("Checking the replacement shaders…");
    match crate::runtimes::sync_shader_pack(root, |message, bytes, total| {
        if let Some(total) = total.filter(|&t| t > 0) {
            let pct = (bytes.saturating_mul(100) / total).min(100);
            output.message(format!("{message} ({pct}%)"));
        } else {
            output.message(message);
        }
    }) {
        Ok(crate::runtimes::ShaderSyncOutcome::UpToDate { tag, count }) => {
            output.note(format!(
                "OG VODKA replacement shaders are up to date ({tag}, {count} files)."
            ));
            Ok(())
        }
        Ok(crate::runtimes::ShaderSyncOutcome::Updated {
            previous_tag,
            tag,
            count,
            removed,
        }) => {
            let detail = match previous_tag {
                Some(prev) if prev != tag => format!("{prev} -> {tag}"),
                _ => tag,
            };
            let pruned = if removed > 0 {
                format!(", {removed} retired removed")
            } else {
                String::new()
            };
            output.note(format!(
                "Updated OG VODKA replacement shaders ({detail}, {count} files{pruned})."
            ));
            Ok(())
        }
        Err(error) => {
            let dir = root.join("shader-replace");
            if crate::runtimes::has_local_shaders(&dir) {
                output.note(format!(
                    "Warning: shader-replace/ is not the pack this version goes with, and it could not be downloaded ({error:#}); continuing with the files there."
                ));
                Ok(())
            } else {
                anyhow::bail!(
                    "Missing 'shader-replace' folder next to ZvkVI-Motor.exe ({}) and could not download the replacement shaders: {error:#}",
                    dir.display()
                );
            }
        }
    }
}

/// Whether this Play is a safe start: the marker is there. It is removed as
/// it is read, so the safe start is one start only.
pub(super) fn take_safe_start(marker: &Path) -> bool {
    if !marker.is_file() {
        return false;
    }
    let _ = fs::remove_file(marker);
    true
}

/// DXGI_ERROR_DEVICE_REMOVED (0x887A0005), DEVICE_HUNG (0x887A0006) and
/// DRIVER_INTERNAL_ERROR (0x887A0020): the exits a safe start answers.
pub(super) fn device_lost(code: Option<i32>) -> bool {
    matches!(
        code.map(|raw| raw as u32),
        Some(0x887A_0005 | 0x887A_0006 | 0x887A_0020)
    )
}

/// One start with frame generation and Anti-Lag off, by their variables
/// (which win over settings.ini), so the saved settings stay as they are.
pub(super) fn apply_safe_start(child: &mut Command) {
    // Preserve Diagnostic Mode and custom DRED settings.
    if !child.get_envs().any(|(key, value)| {
        key.to_string_lossy()
            .eq_ignore_ascii_case("LARP_D3D12_DRED")
            && value.is_some()
    }) {
        child.env("LARP_D3D12_DRED", "auto");
    }
    child
        .env_remove("LARP_XESS_FG")
        .env_remove("LARP_MFG_UNLOCKER")
        .env("LARP_FRAME_GENERATION", "off")
        .env("LARP_ANTI_LAG", "off");
}

/// The marker a Play that ended in a GPU device reset leaves for a safe start.
pub(super) const SAFE_START_MARKER: &str = "logs/safe-next-start";

/// Prepare a fresh cache, or import a newly shipped pipeline list, once
/// before Play. The runtime keys translations by translator inputs and
/// per-program rules, and blobs by host description.
pub(super) fn first_start_prepare(root: &Path, cache_dir: &Path) -> bool {
    let shipped_dir = root.join("pipelines-list");
    let cache_pipelines = cache_dir.join("pipelines");
    let fresh = !cache_dir.join("shaders").is_dir()
        && !cache_pipelines
            .join("attempted-created-pipelines.bin")
            .is_file();
    let list = shipped_file_changed(
        &shipped_dir.join("created-pipelines.bin"),
        &cache_pipelines.join("attempted-created-pipelines.bin"),
    );
    let quads = shipped_file_changed(
        &shipped_dir.join("quad-pipelines.txt"),
        &cache_pipelines.join("attempted-quad-pipelines.txt"),
    );
    fresh || list || quads
}

fn shipped_file_changed(shipped: &Path, attempted: &Path) -> bool {
    if !shipped.is_file() {
        return false;
    }
    let shipped_bytes = match fs::read(shipped) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!(
                "Cannot read shipped pipeline list {}: {error}",
                shipped.display()
            );
            return false;
        }
    };
    match fs::read(attempted) {
        Ok(attempted_bytes) => shipped_bytes != attempted_bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(error) => {
            eprintln!(
                "Cannot read attempted pipeline list {}: {error}",
                attempted.display()
            );
            false
        }
    }
}

pub(super) struct RunReport {
    pub(super) exit: ExitStatus,
    pub(super) pid: u32,
    pub(super) started: u64,
    pub(super) unknown_prepare: bool,
    pub(super) compatibility_mode: bool,
    pub(super) diagnostics: Diagnostics,
}

// Reserve the operation without holding the state mutex across setup, I/O
// or process waits. Early errors and worker completion both release it.
struct Operation(Runner);

impl Status {
    fn starting(kind: Kind) -> Self {
        Self {
            kind,
            active: true,
            message: String::new(),
            done: None,
            total: None,
            failed: false,
            cancelled: false,
            startup_error: None,
            crash: None,
        }
    }
}

impl Operation {
    // Consuming both the guard and status limits the worker to one final event.
    // Keep the slot reserved until that event has been published.
    fn finish(self, mut status: Status, message: String, emit: impl FnOnce(&Status)) {
        status.active = false;
        status.message = message;
        emit(&status);
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        *self.0.active.lock().unwrap() = Active::default();
    }
}

#[derive(Debug)]
struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Operation canceled")
    }
}
impl std::error::Error for Cancelled {}

impl Runner {
    fn reserve(&self, kind: Kind) -> Result<Operation> {
        let mut active = self.active.lock().unwrap();
        ensure!(active.kind.is_none(), "An operation is already running");
        *active = Active {
            kind: Some(kind),
            cancelled: false,
        };
        Ok(Operation(self.clone()))
    }

    fn check_cancelled(&self) -> Result<()> {
        ensure!(!self.active.lock().unwrap().cancelled, Cancelled);
        Ok(())
    }

    pub fn busy(&self) -> bool {
        self.active.lock().unwrap().kind.is_some()
    }

    pub fn stop(&self) -> Result<()> {
        let mut active = self.active.lock().unwrap();
        if active.kind.is_some() {
            active.cancelled = true;
        }
        Ok(())
    }

    pub fn start(
        &self,
        app: AppHandle,
        base: &Path,
        config: Config,
        kind: Kind,
        changes: Values,
        quick_play: bool,
    ) -> Result<()> {
        let operation = self.reserve(kind)?;
        config.validate()?;
        crate::platform::ready(base)?;
        let mut config = config;
        let ctx = LaunchContext::new(&mut config, kind)?;
        let root = runtime_dir(&config.paths.larp_exe)?;
        let launcher = crate::shortcut::launcher_path(&app)?;
        let installation = crate::instance::lock_runner(&app, &root, &launcher)?;
        let hardware = crate::hardware::detect();
        let vendor = hardware.vendor_id;
        // vodka-rdna: Radeon cards below the verified Adrenalin release do not launch.
        if matches!(kind, Kind::Play | Kind::Shaders)
            && vendor == Some(0x1002)
            && !hardware.rdna.amd_driver_ok
        {
            let detected = hardware.rdna.amd_driver.as_deref().map_or_else(
                || "unknown version".to_owned(),
                |v| format!("Adrenalin {v}"),
            );
            anyhow::bail!(
                "AMD Adrenalin {} or newer is required to launch (detected: {detected}). Please update your AMD graphics driver first.",
                hardware.rdna.min_amd_driver
            );
        }
        let nvidia = configure_for_vendor(&mut config, kind, vendor)?;
        // The hardware-gated graphics tier holds unless Override is on.
        let tier = (kind == Kind::Play && !config.launch.graphics_override).then(|| {
            let tier = crate::presets::resolve_tier(
                &config.launch.graphics_preset,
                crate::presets::max_tier(&hardware),
                false,
            );
            crate::presets::apply_to_launch(tier, &mut config.launch);
            tier
        });
        self.check_cancelled()?;
        let mut first = planned(&ctx, &config, &root, kind, false)?;
        self.check_cancelled()?;
        if kind == Kind::Play {
            let changes = match tier {
                Some(tier) => crate::presets::enforced_settings(tier),
                None => ctx.settings_changes(&config, changes),
            };
            settings::save(&config.paths.data_dir, &changes)?;
        }
        let logs = base.join("logs");
        let safe_marker = base.join(SAFE_START_MARKER);
        let safe_start = kind == Kind::Play && take_safe_start(&safe_marker);
        if safe_start {
            apply_safe_start(&mut first);
        }
        fs::create_dir_all(&logs)?;
        first.env("LARP_CRASH_DUMP_DIR", &logs);
        let log = open_launcher_log(&logs)?;
        let mut output = Output {
            installation,
            app,
            log,
            history: self.history.clone(),
            status: Status::starting(kind),
        };
        let runner = self.clone();
        output.message(format!("Starting {}", kind.label()));
        thread::spawn(move || {
            let unix_now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let vram = hardware.vram_bytes.map_or_else(
                || "?".into(),
                |b| format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
            );
            let cpu = &hardware.rdna.cpu;
            output.log_only(&format!(
                "==================== SESSION START (unix={unix_now}) ====================\n\
                 launcher: {} (build {})\n\
                 hardware: gpu={} (VRAM {}) | driver={} | cores={} | cpu={} ({}, {}P+{}E, compute {:.1}, {}) | os={}\n\
                 options: console={} res={} diag={} async_compute={} api={} input={} lazy_pipelines={} workers={} weather_fix={} mfg={}",
                env!("CARGO_PKG_VERSION"),
                env!("VODKA_BUILD_ID"),
                hardware.gpu.as_deref().unwrap_or("unknown"),
                vram,
                hardware.rdna.amd_driver.as_deref().or(hardware.driver.as_deref()).unwrap_or("unknown"),
                hardware.logical_cores,
                cpu.name.as_deref().unwrap_or("unknown"),
                cpu.arch,
                cpu.p_cores,
                cpu.e_cores,
                cpu.compute,
                cpu.tier,
                hardware.os,
                config.launch.console,
                config.launch.resolution,
                config.launch.diagnostic_mode,
                config.launch.async_compute,
                config.launch.graphics_api,
                config.launch.input_mode,
                config.launch.lazy_pipelines,
                config.launch.subrender_workers,
                config.launch.weather_fix,
                config.launch.use_mfg_unlocker,
            ));
            output.note(format!(
                "{} • {}",
                kind.label(),
                // The program planned() starts: the Zen 5 build where it runs here.
                crate::cpu::game_exe(&config.paths.larp_exe, config.launch.cpu_optimized).display()
            ));
            if let Some(why) =
                crate::cpu::zen5_fallback(&config.paths.larp_exe, config.launch.cpu_optimized)
            {
                output.note(why);
            }
            if config.launch.diagnostic_mode {
                output.note("Diagnostic Mode ON: LARP_LOG=info,larp=debug, LARP_D3D12_DRED=1, LARP_D3D12_DEBUG=1, LARP_STALL_S=10, RUST_BACKTRACE=full, minidumps enabled (expect lower FPS).");
            }
            if !config.launch.custom_env.is_empty() {
                let pairs = config
                    .launch
                    .custom_env
                    .iter()
                    .map(|(k, v)| {
                        let upper = k.to_ascii_uppercase();
                        if upper.starts_with("LARP_") {
                            if is_managed_larp_env(&upper) {
                                format!("{k}={v} (overrides launcher setting)")
                            } else {
                                format!("{k}={v}")
                            }
                        } else {
                            format!("{k}=<redacted>")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                output.note(format!("Custom env: {pairs}"));
            }
            if safe_start {
                output.note("Safe start runs once with frame generation and Anti-Lag off. GPU crash diagnostics use automatic breadcrumbs and page faults unless overridden. Your saved settings are unchanged.");
            }
            if quick_play
                && let Some(warning) = crate::quick_play::pairing_warning(&config.paths.larp_exe)
            {
                output.note(warning);
            }
            for line in crate::diagnostics::startup_gpu_lines(&hardware) {
                output.note(line);
            }
            // ZvkVI: Discord presence while the game runs (as in Pinga).
            let presence = kind == Kind::Play && config.launch.discord_presence;
            if presence {
                crate::discord::start();
            }
            let result = runner.run(&ctx, first, &config, &root, nvidia, &mut output);
            if presence {
                crate::discord::stop();
            }
            let mut safe_next = false;
            if !runner.active.lock().unwrap().cancelled
                && let Ok(report) = &result
                && kind == Kind::Play
                && !report.exit.success()
                && device_lost(report.exit.code())
            {
                safe_next = fs::write(&safe_marker, b"gpu device reset\n").is_ok();
            }
            if let Ok(report) = &result
                && !report.exit.success()
            {
                let summary = match report.exit.code() {
                    Some(raw) => format!("exit code {raw} ({:#010x})", raw as u32),
                    None => "terminated without exit code".into(),
                };
                output.log_only(&format!("process failed: {summary}"));
                let tail = crash_tail(report, &root, &config.paths.data_dir);
                if !tail.is_empty() {
                    output.log_only("--- recent crashes.log tail ---");
                    output.log_only(&tail);
                    output.log_only("--- end crashes.log tail ---");
                }
            }
            if kind == Kind::Play
                && config.launch.auto_minimize
                && let Some(window) = output.app.get_webview_window("main")
            {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
            let cancelled = runner.active.lock().unwrap().cancelled;
            // A signal delivery or wait error is a failure even after Stop.
            output.status.cancelled =
                cancelled && result.as_ref().err().is_none_or(|e| e.is::<Cancelled>());
            let message = if output.status.cancelled {
                if kind == Kind::Play {
                    "Game stopped".into()
                } else {
                    "Operation canceled".into()
                }
            } else {
                match result {
                    Ok(report)
                        if crate::platform::WRAPPED
                            && kind == Kind::Shaders
                            && report.diagnostics.preparation.cache_error =>
                    {
                        output.status.failed = true;
                        report
                            .diagnostics
                            .preparation
                            .outcome(&config.launch.prepare_mode)
                            .1
                    }
                    Ok(report) if report.exit.success() && report.compatibility_mode => {
                        "Shader translation finished in compatibility mode".into()
                    }
                    Ok(report)
                        if kind == Kind::Shaders
                            && report.exit.success()
                            && crate::platform::WRAPPED =>
                    {
                        let (failed, message) = report
                            .diagnostics
                            .preparation
                            .outcome(&config.launch.prepare_mode);
                        output.status.failed = failed;
                        message
                    }
                    Ok(report)
                        if (report.exit.success()
                            && report.diagnostics.preparation.incomplete())
                            || (report.exit.code() == Some(1)
                                && report.diagnostics.preparation.cache_error) =>
                    {
                        output.status.failed = true;
                        if let Some(total) = report.diagnostics.preparation.no_shaders {
                            output.status.done = Some(total);
                            output.status.total = Some(total);
                        }
                        "Shader preparation incomplete".into()
                    }
                    Ok(report)
                        if report.exit.success()
                            && kind == Kind::Shaders
                            && config.launch.prepare_mode != "fast" =>
                    {
                        let preparation = &report.diagnostics.preparation;
                        match &preparation.pipeline_unavailable {
                            Some(reason) => format!(
                                "Shaders prepared; pipelines not prepared: {reason}. Run Prepare Shaders again when this is resolved."
                            ),
                            None if !preparation.pipeline_complete => {
                                "Shaders prepared; recorded pipeline preparation was not confirmed"
                                    .into()
                            }
                            None => format!("{} finished", kind.label()),
                        }
                    }
                    Ok(report) if report.exit.success() => format!("{} finished", kind.label()),
                    Ok(report) if kind == Kind::Profile && report.exit.code() == Some(3) => {
                        "NVIDIA shader profile needs no changes".into()
                    }
                    Ok(report) => {
                        output.status.failed = true;
                        if kind == Kind::Profile && report.exit.code() == Some(2) {
                            "NVIDIA shader profile requires administrator rights".into()
                        } else {
                            let (message, startup_error, crash) =
                                diagnose_exit(kind, &report, &root, &config.paths.data_dir, vendor);
                            output.status.startup_error = startup_error;
                            output.status.crash = crash;
                            if let Some(hint) =
                                report.diagnostics.archive_hint(kind, report.exit.code())
                            {
                                output.note(message);
                                hint.to_owned()
                            } else {
                                message
                            }
                        }
                    }
                    Err(error) => {
                        output.status.failed = true;
                        format!("{error:#}")
                    }
                }
            };
            let message = if safe_next {
                format!(
                    "{message} The next Play requests GPU crash data and turns off frame generation and Anti-Lag for one run."
                )
            } else {
                message
            };
            output.note(&message);
            operation.finish(output.status, message, |status| {
                let _ = output.app.emit("process-status", status);
            });
        });
        Ok(())
    }

    fn run(
        &self,
        ctx: &LaunchContext,
        mut first: Command,
        config: &Config,
        root: &Path,
        nvidia: bool,
        output: &mut Output,
    ) -> Result<RunReport> {
        let kind = output.status.kind;
        if apply_truekeys_compat(
            &mut first,
            kind,
            &config.paths.game_dir,
            ctx.mouse_override().as_deref(),
        ) {
            output.note(
                "TrueKeys files detected. Selected game-window mouse input for this launch (LARP_MOUSE_RAW_THREAD=0).",
            );
        }
        match kind {
            Kind::Play => {
                let bindings = &config.paths.bindings;
                if !bindings.as_os_str().is_empty() && !bindings.exists() {
                    output.note(format!(
                        "Saved key bindings file {} is missing. Using default bindings location.",
                        bindings.display()
                    ));
                }
                sync_og_shaders(config, root, output)?;
                self.check_cancelled()?;
                warn_foreign_shaders(config, root, output);
                if nvidia {
                    ensure_nvprofile(
                        &crate::cpu::game_exe(&config.paths.larp_exe, config.launch.cpu_optimized),
                        root,
                        output,
                    );
                }
                if first_start_prepare(root, &config.paths.cache_dir) {
                    self.prepare_before_play(ctx, config, root, output)?;
                }
            }
            Kind::Shaders => {
                sync_og_shaders(config, root, output)?;
                self.check_cancelled()?;
                warn_foreign_shaders(config, root, output);
            }
            Kind::Profile => {}
        };
        let report = self.execute(
            first,
            output,
            kind == Kind::Play && config.launch.auto_minimize,
        )?;
        if kind == Kind::Profile
            && report.exit.code() == Some(2)
            && !self.active.lock().unwrap().cancelled
        {
            output.message("Applying NVIDIA shader profile (UAC prompt)…");
            if run_nvprofile_elevated(
                &crate::cpu::game_exe(&config.paths.larp_exe, config.launch.cpu_optimized),
                root,
            ) {
                let recheck = planned(ctx, config, root, kind, false)?;
                return self.execute(recheck, output, false);
            }
        }
        if self.should_translate(kind, &report, &config.launch.prepare_mode)? {
            output.status.done = None;
            output.status.total = None;
            output.message("Translating shaders in compatibility mode");
            output.note("This runtime uses translate. Compatibility mode may leave the gameplay cache unchanged.");
            self.check_cancelled()?;
            let fallback = planned(ctx, config, root, kind, true)?;
            let mut report = self.execute(fallback, output, false)?;
            report.compatibility_mode = true;
            return Ok(report);
        }
        Ok(report)
    }

    /// Before the first Play (a fresh cache or a newly shipped pipeline
    /// list), prepare shaders and the recorded pipelines once. A failure
    /// leaves the game to compile on demand; cancelling stops Play.
    fn prepare_before_play(
        &self,
        ctx: &LaunchContext,
        config: &Config,
        root: &Path,
        output: &mut Output,
    ) -> Result<()> {
        output.note(
            "First start: preparing shaders from your game files (once; later starts skip this)",
        );
        output.status.kind = Kind::Shaders;
        output.message("First start: preparing shaders");
        let mut full = config.clone();
        full.launch.prepare_mode = "full".into();
        let report = planned(ctx, &full, root, Kind::Shaders, false)
            .and_then(|prepare| self.execute(prepare, output, false));
        output.status.kind = Kind::Play;
        output.status.done = None;
        output.status.total = None;
        self.check_cancelled()?;
        match report {
            Ok(report) if report.exit.success() => {
                let preparation = &report.diagnostics.preparation;
                if let Some(reason) = &preparation.pipeline_unavailable {
                    output.note(format!(
                        "First start: shaders prepared; pipelines not prepared: {reason}. Run Prepare Shaders again when this is resolved."
                    ));
                } else if !preparation.pipeline_complete {
                    output.note("First start: shaders prepared; recorded pipeline preparation was not confirmed");
                } else {
                    output.note("First start: shaders prepared");
                }
            }
            Ok(_) => output.note("First start: shader preparation failed; the game compiles its pipelines itself"),
            Err(error) => output.note(format!(
                "First start: shader preparation failed ({error:#}); the game compiles its pipelines itself"
            )),
        }
        Ok(())
    }

    pub(super) fn should_translate(
        &self,
        kind: Kind,
        report: &RunReport,
        mode: &str,
    ) -> Result<bool> {
        if kind != Kind::Shaders || report.exit.success() || self.active.lock().unwrap().cancelled {
            return Ok(false);
        }
        let _ = mode;
        Ok(report.unknown_prepare)
    }

    fn execute(
        &self,
        command: Command,
        output: &mut Output,
        minimize_window: bool,
    ) -> Result<RunReport> {
        self.check_cancelled()?;
        let started = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut running = crate::platform::RunningChild::spawn(command, &mut output.installation)?;
        // The Unix wrapper's PID cannot identify a guest crash record.
        let pid = if !crate::platform::WRAPPED {
            running.child.id()
        } else {
            0
        };
        let stdout = running.child.stdout.take().unwrap();
        let stderr = running.child.stderr.take().unwrap();

        if output.status.kind == Kind::Play {
            output.message(if !crate::platform::WRAPPED {
                "Game running"
            } else {
                "Starting the Linux runner"
            });
            if !crate::platform::WRAPPED
                && minimize_window
                && let Some(window) = output.app.get_webview_window("main")
            {
                let _ = window.minimize();
            }
        } else if output.status.kind == Kind::Profile {
            output.message("Applying NVIDIA shader profile");
        } else if !output.status.message.starts_with("Translating") {
            output.message("Preparing shaders");
        }
        let (send, receive) = mpsc::sync_channel(256);
        let error_send = send.clone();
        thread::spawn(move || read_lines(stdout, "stdout", send));
        thread::spawn(move || read_lines(stderr, "stderr", error_send));
        let mut unknown_prepare = false;
        let mut diagnostics = Diagnostics::default();
        let mut guest_started = false;
        let mut exit = None;
        let mut disconnected = false;
        let mut exited_at = None;
        while exit.is_none() || !disconnected {
            let mut lines = Vec::new();
            match receive.recv_timeout(Duration::from_millis(60)) {
                Ok(line) => lines.push(line),
                Err(mpsc::RecvTimeoutError::Disconnected) => disconnected = true,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            for _ in 0..255 {
                match receive.try_recv() {
                    Ok(line) => lines.push(line),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            let mut update = None;
            for line in &lines {
                let lower = line.text.to_ascii_lowercase();
                if crate::platform::WRAPPED
                    && !guest_started
                    && output.status.kind == Kind::Play
                    && (lower.contains("larp_gpu::") || lower.contains("larp_loader::"))
                {
                    guest_started = true;
                    output.message("Game running");
                    if minimize_window && let Some(window) = output.app.get_webview_window("main") {
                        let _ = window.minimize();
                    }
                }
                diagnostics.observe(output.status.kind, line, &lower);
                if crate::platform::WRAPPED && output.status.kind == Kind::Shaders {
                    diagnostics.preparation.combined(line);
                }
                unknown_prepare |= unsupported_preparation(&lower);
                if output.status.kind == Kind::Shaders {
                    if let Some((done, total)) = progress(&line.text) {
                        output.status.done = Some(done);
                        output.status.total = Some(total);
                        update = Some(line.text.clone());
                    } else if lower.starts_with("containers ") || lower.starts_with("programs ") {
                        update = Some(line.text.clone());
                    }
                }
            }
            if !lines.is_empty() {
                output.lines(&lines);
            }
            if let Some(message) = update {
                output.message(message);
            }
            if exit.is_none() {
                let cancelled = self.active.lock().unwrap().cancelled;
                exit = match running.poll(cancelled) {
                    Ok(status) => status,
                    Err(error) => {
                        // A failed signal must surface promptly. Keep a reaper
                        // even when the runner outlives the operation.
                        thread::spawn(move || {
                            let _ = running.child.wait();
                        });
                        return Err(error);
                    }
                };
                if exit.is_some() {
                    output.installation.reaped();
                    exited_at = Some(Instant::now());
                }
            }
            if lines.is_empty()
                && exited_at.is_some_and(|time| time.elapsed() > Duration::from_secs(1))
            {
                break;
            }
            if disconnected && exit.is_none() {
                thread::sleep(Duration::from_millis(60));
            }
        }
        // ZvkVI: the session's time, for the home page.
        if output.status.kind == Kind::Play {
            use tauri::Manager;
            crate::playtime::record(&output.app.state::<crate::Launcher>().base, started);
        }
        Ok(RunReport {
            exit: exit.unwrap(),
            pid,
            started,
            unknown_prepare,
            compatibility_mode: false,
            diagnostics,
        })
    }
}

#[test]
fn oversized_launcher_log_replaces_the_previous_backup_before_append() {
    let temp = tempfile::tempdir().unwrap();
    let logs = temp.path().join("logs");
    fs::create_dir(&logs).unwrap();
    File::create(logs.join("launcher.log"))
        .unwrap()
        .set_len(MAX_LAUNCHER_LOG_BYTES + 1)
        .unwrap();
    let backup = logs.join("launcher.log.1");
    fs::write(&backup, b"previous backup").unwrap();
    open_launcher_log(&logs)
        .unwrap()
        .write_all(b"new session")
        .unwrap();
    assert_eq!(
        fs::metadata(backup).unwrap().len(),
        MAX_LAUNCHER_LOG_BYTES + 1
    );
    assert_eq!(fs::read(logs.join("launcher.log")).unwrap(), b"new session");
}

#[test]
fn launcher_log_at_or_below_the_limit_is_preserved() {
    let temp = tempfile::tempdir().unwrap();
    let logs = temp.path();
    for size in [1, MAX_LAUNCHER_LOG_BYTES] {
        File::create(logs.join("launcher.log"))
            .unwrap()
            .set_len(size)
            .unwrap();
        open_launcher_log(logs).unwrap().write_all(b"!").unwrap();
        assert_eq!(
            fs::metadata(logs.join("launcher.log")).unwrap().len(),
            size + 1
        );
        assert!(!logs.join("launcher.log.1").exists());
    }
}

#[test]
fn failed_rotation_still_appends_to_the_launcher_log() {
    let temp = tempfile::tempdir().unwrap();
    let logs = temp.path();
    File::create(logs.join("launcher.log"))
        .unwrap()
        .set_len(MAX_LAUNCHER_LOG_BYTES + 1)
        .unwrap();
    fs::create_dir(logs.join("launcher.log.1")).unwrap();
    open_launcher_log(logs).unwrap().write_all(b"!").unwrap();
    assert_eq!(
        fs::metadata(logs.join("launcher.log")).unwrap().len(),
        MAX_LAUNCHER_LOG_BYTES + 2
    );
}

#[test]
fn a_cancelled_reservation_does_not_cancel_the_next_operation() {
    let runner = Runner::default();
    let guard = runner.reserve(Kind::Shaders).unwrap();
    assert!(runner.reserve(Kind::Play).is_err());
    runner.stop().unwrap();
    assert!(runner.check_cancelled().is_err());
    assert!(runner.busy());
    drop(guard);
    runner.stop().unwrap();
    let _next = runner.reserve(Kind::Play).unwrap();
    assert!(runner.check_cancelled().is_ok());
}

#[test]
fn terminal_event_precedes_release_even_after_stop() {
    let runner = Runner::default();
    for cancelled in [false, true] {
        let guard = runner.reserve(Kind::Play).unwrap();
        let mut status = Status::starting(Kind::Play);
        if cancelled {
            runner.stop().unwrap();
        }
        status.cancelled = runner.active.lock().unwrap().cancelled;
        let mut events = Vec::new();
        guard.finish(status, "finished".into(), |s| {
            assert!(runner.busy());
            assert!(runner.reserve(Kind::Shaders).is_err());
            events.push(serde_json::to_value(s).unwrap());
        });
        assert!(!runner.busy());
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["active"], false);
        assert_eq!(events[0]["cancelled"], cancelled);
        assert_eq!(events[0]["message"], "finished");
    }
}
