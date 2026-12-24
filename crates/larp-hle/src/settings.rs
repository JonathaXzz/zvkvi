//! The layer's settings for the title (`larp_game::settings`): the
//! settings file beside the saves, the values it gives put into the
//! title's settings blocks at the title's own points, and the menu over
//! the game that changes them (F10, [`input`]).
//!
//! How a value reaches the title: at the entry of every
//! `frame_settings_mgr_apply` ([`applying`]), the block the title is about
//! to make current gets every value of ours, so the boot apply has them
//! before anything reads them. What this run puts in is fixed at the start
//! for an option that takes effect at the next start. An option that takes
//! effect while the title runs is changed the way the title's menu pages
//! change a setting: at the entry of the condition of the settings
//! manager's update ([`asking`]), which the title asks every frame, a copy
//! of the current block with the new value goes to the manager's set. The set keeps it as
//! pending, which the update then commits through the apply, or, for a
//! field of the title's restart list, as restart-pending with a frame
//! reset asked for, which the render thread commits at its next frame
//! boundary before it makes the renderer's resources again
//! (`larp_game::settings::When::Reset`).
//!
//! The same way, once the world draws, the HDR black level is given one
//! step off for a frame and then back, so the title's HDR picture takes its
//! HDR settings at a start where it would not (`hdr_step`).
//!
//! An option the title takes only at its start (the output size) is given
//! at the launch by its environment variable and is in neither the file nor
//! the menu (`larp_game::settings::Setting::at_launch`).

mod file;
mod held;
mod menu;
mod panels;
mod pt;
mod zh;

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use larp_game::hooks::SettingsManager;
use larp_game::settings::{BLOCK_SIZE, Kind, SETTINGS, ScreenEffect, Setting, Target, When, size, size_of};

pub use menu::{
    BACK, CONFIRM, DOWN, FIRST_PERSON, LEFT, NEXT_PAGE, PREV_PAGE, RESET, RIGHT, TOGGLE, UP, input,
    input_with_keys,
};
pub(crate) use menu::pointer;

/// An option's value: one of its choices, or `None`, the title's own (the
/// layer's, for one of the layer's options).
type Pick = Option<usize>;

/// The title's options and the layer's, then the overlays' own looks that
/// only the layer has ([`panels::EXTRA`]).
fn definitions() -> impl Iterator<Item = &'static Setting> {
    SETTINGS.iter().chain(panels::EXTRA)
}

/// The text of what the layer does with one of its own options left at
/// default ([`Target::layer_default`]), by key for the overlays' looks.
fn layer_default(def: &Setting) -> Option<&'static str> {
    match def.key {
        "panel_position" => Some("top-left"),
        "overlay_opacity" => Some("80%"),
        _ => def.target.layer_default(),
    }
}

/// Gives the layer the value of one of its options: the overlays' looks by
/// key ([`panels::apply`]), the rest by target ([`ours`]).
fn apply_ours(def: &Setting, value: Option<f64>) {
    if def.target == Target::PanelScale {
        panels::apply(def, value);
    } else {
        ours(def.target, value);
    }
}

/// The frame cap the title runs at, for the performance advisor's
/// `FPS cap` limiter (`frame_rate`: ours, else the title's own; 0 none).
fn note_frame_cap(fps: Option<f64>) {
    larp_gpu::overlay::advisor::note_frame_cap(fps.map(|v| v.round() as u32));
}

struct Opt {
    def: &'static Setting,
    /// The file's value.
    wanted: Pick,
    /// What this run puts into the title: the file's value at the start for
    /// an option that takes effect at the next start, the last one given to
    /// the title for one that takes effect at once.
    running: Pick,
    /// A change of an option that takes effect at once, waiting for the
    /// manager's next update.
    queued: Option<Pick>,
    /// The title's own value as its blocks carry it where ours is not in
    /// them (read at its first apply for every option).
    title: Option<f64>,
    /// The environment's value, when a variable fixes the option: its text
    /// and the number.
    env: Option<(String, f64)>,
}

impl Opt {
    // Install saved and live caps through the same path. A return to "title"
    // removes the persistent cap even if the title currently requests 30 fps.
    fn sync_fps_cap(&self) {
        if self.def.key == "frame_rate" {
            larp_gpu::frame::set_fps_cap(self.written().map(|v| v.round() as u32));
            note_frame_cap(self.written().or(self.title));
        }
    }

    /// The number this run writes, if any.
    fn written(&self) -> Option<f64> {
        self.env
            .as_ref()
            .map(|e| e.1)
            .or_else(|| self.running.map(|i| self.def.choices[i].value))
    }

    /// When a change takes effect in this run. One of the layer's own
    /// options does not go through the title's settings manager.
    fn when(&self, live: bool) -> When {
        match self.def.when {
            When::Now | When::Reset if !live && self.def.target.in_block() => {
                When::Start("no hook of the condition of the settings manager's update")
            }
            When::Reset if matches!(self.def.target, Target::Upscaler | Target::UpscalerScale) => {
                static DEFER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
                let defer = *DEFER.get_or_init(|| larp_core::switch::on("LARP_DEFER_UPSCALER_RESET"));
                upscaler_when(larp_gpu::dlss::live(), defer)
            }
            w => w,
        }
    }

    fn text(&self, pick: Pick) -> String {
        match pick {
            None if self.def.target == Target::FirstPersonFov => "Game default".to_owned(),
            Some(i) if self.def.target == Target::FirstPersonFov => format!("{} deg", self.def.choices[i].text),
            Some(i) => self.def.choices[i].text.to_owned(),
            None if let Some(ours) = layer_default(self.def) => format!("default ({ours})"),
            None => match self.title {
                Some(v) => format!("title ({})", self.number(v)),
                None => "title".to_owned(),
            },
        }
    }

    /// A number as its choice's text if one has it.
    fn number(&self, v: f64) -> String {
        if let Some(c) = self.def.choices.iter().find(|c| (c.value - v).abs() < 1e-4) {
            return c.text.to_owned();
        }
        if let Target::OutputSize { .. } = self.def.target {
            let (w, h) = size_of(v);
            return format!("{w}x{h}");
        }
        let t = format!("{v:.3}");
        t.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

struct State {
    path: PathBuf,
    file: file::File,
    /// The file was read (or there was none): a change may write it. Not
    /// for one that could not be read, which a rewrite would empty.
    writable: bool,
    opts: Vec<Opt>,
    menu: menu::Menu,
    /// The title's settings manager as the hooks found it, and whether its
    /// update is hooked (changes at once).
    manager: Option<&'static SettingsManager>,
    live: bool,
    /// The title's first apply was seen.
    applied: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static SWAP_FACE_BUTTONS: AtomicBool = AtomicBool::new(false);

pub(crate) fn swap_face_buttons() -> bool {
    SWAP_FACE_BUTTONS.load(Ordering::Relaxed)
}

// The menu writes only the choice; the weather thread (`apps/larp` `rain.rs`)
// owns every change to the title's memory. 0 follows the launcher, 1 off, 2 on.
static RAIN_FIX: AtomicU8 = AtomicU8::new(0);
static RAIN_HOOK: AtomicBool = AtomicBool::new(false);

/// The F10 override of the launcher's Rain fix: `None` follows
/// `LARP_RAIN_FIX`, so the launcher's value never locks F10.
pub fn rain_fix() -> Option<bool> {
    match RAIN_FIX.load(Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Called once at startup, after the weather update hook is in.
pub fn set_rain_hook_available() {
    RAIN_HOOK.store(true, Ordering::Relaxed);
}

// Whole degrees, with zero reserved for the game's own camera. The camera
// reads this on its hot path.
static FIRST_PERSON_FOV: AtomicU8 = AtomicU8::new(0);

/// Horizontal first-person FOV at 16:9, or None to leave the game in control.
pub fn first_person_fov() -> Option<f32> {
    let degrees = FIRST_PERSON_FOV.load(Ordering::Relaxed);
    (degrees != 0).then_some(f32::from(degrees))
}

/// A change waits for the manager's update: the one thing the update's
/// hook reads while none does.

static QUEUED: AtomicBool = AtomicBool::new(false);

/// Motion blur under frame generation: the title's blur is as long as one of
/// its frames, and frame generation shows each of them as `n + 1` pictures,
/// the generated ones interpolated from the blurred colour with the
/// unblurred motion vectors. The blur's smear crosses the edges the vectors
/// keep sharp, which the generation draws out into double and triple
/// copies behind whatever the camera follows at speed (a driven vehicle).
/// So while `n` frames are generated to each, the blur's scale (the file's
/// or the title's) is divided by `n + 1`: the blur of one shown picture.
/// `LARP_FG_MOTION_BLUR=0` leaves it as it is.
const BLUR_SCALE_KEY: &str = "motion_blur_scale";
/// The divisor the title's current block was given (1: none).
static BLUR_DIVISOR_PUT: AtomicU32 = AtomicU32::new(1);
/// The bits of the scaled value last written, so an apply does not take
/// it for the title's own (0: none written).
static BLUR_PUT_BITS: AtomicU32 = AtomicU32::new(0);

fn blur_scaling_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| {
        let off = std::env::var("LARP_FG_MOTION_BLUR")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no"));
        if off {
            tracing::info!("settings: LARP_FG_MOTION_BLUR=0, motion blur kept as it is under frame generation");
        }
        off
    })
}

/// What the blur's scale is divided by now: from the frame generation
/// asked for, not the one running. The running count is 0 in the menus and
/// turns on with the first gameplay frame; following it re-applied the
/// title's whole settings block at that frame, which rebuilt its post
/// effects and showed one green (zeroed YCoCg) frame on entering the game.
/// The asked count is set before the title's first apply and changes only
/// when the player changes frame generation.
fn blur_divisor() -> u32 {
    if blur_scaling_off() { 1 } else { larp_gpu::dlssfg::asked_each() + 1 }
}

/// The blur's scale for a divisor: the file's value, else the title's own.
fn scaled_blur(base: f64, divisor: u32) -> f64 {
    base / f64::from(divisor.max(1))
}

/// Puts the blur's scale for the current divisor into `block`, if there is
/// one to put (a divisor other than 1, or one put before to take back);
/// the divisor it put, if it did.
///
/// # Safety
/// `block` must be a writable settings block of [`BLOCK_SIZE`] bytes.
unsafe fn put_blur(block: *mut u8, opts: &[Opt]) -> Option<u32> {
    let divisor = blur_divisor();
    // Settled for this divisor even when nothing can be put, so the
    // manager's condition does not try again every frame.
    BLUR_DIVISOR_PUT.store(divisor, Ordering::Relaxed);
    if divisor == 1 && BLUR_PUT_BITS.load(Ordering::Relaxed) == 0 {
        return None;
    }
    let o = opts.iter().find(|o| o.def.key == BLUR_SCALE_KEY)?;
    let base = o.written().or(o.title)?;
    let v = scaled_blur(base, divisor);
    // SAFETY: the caller's block; the option is a field inside it.
    unsafe { put(block, o.def.target, v) };
    BLUR_PUT_BITS.store(if divisor == 1 { 0 } else { (v as f32).to_bits() }, Ordering::Relaxed);
    Some(divisor)
}

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The choice of `s` whose text is `value` (any case) or whose number it
/// is; `Some(None)` for `default`, `None` if it is neither.
fn parse(s: &Setting, value: &str) -> Option<Pick> {
    if value.eq_ignore_ascii_case("default") {
        return Some(None);
    }
    if let Some(i) = s
        .choices
        .iter()
        .position(|c| c.text.eq_ignore_ascii_case(value))
    {
        return Some(Some(i));
    }
    let n = value.parse::<f64>().ok()?;
    s.choices
        .iter()
        .position(|c| (c.value - n).abs() < 1e-4)
        .map(Some)
}

fn parse_scale_env(text: &str, min: f64, max: f64) -> Option<f64> {
    let t = text.trim();
    let v = if let Some(pct) = t.strip_suffix('%') {
        pct.trim().parse::<f64>().ok()? / 100.0
    } else {
        t.parse::<f64>().ok()?
    };
    (v.is_finite() && (min..=max).contains(&v)).then_some(v)
}

/// The output size `larp-ultrawide` patches the title to with the
/// Ultrawide toggle ([`fix_output`]), in place of the Resolution option's.
static FIXED_OUTPUT: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();

/// Fixes this run's output size at `width` x `height`, whatever the
/// Resolution option (`LARP_RESOLUTION`) says: `apps/larp` mods, with the
/// Ultrawide toggle, for the size `larp-ultrawide` patches the title's
/// output to (its auto_res or res_x/res_y), so [`output_size`] and the
/// title's settings block ([`applying`]) carry the size the title draws at
/// and the back-buffer budget is sized for it (`apps/larp` hooks'
/// `backbuffer_budget`). Call before [`load`].
pub fn fix_output(width: u32, height: u32) {
    let _ = FIXED_OUTPUT.set((width, height));
}

/// What fixes an option's value: the Ultrawide toggle's size for the
/// output size ([`fix_output`]), else its variable.
fn fixed_by(s: &Setting) -> &'static str {
    match s.target {
        Target::OutputSize { .. } if FIXED_OUTPUT.get().is_some() => "the Ultrawide toggle's size",
        _ => s.env.unwrap_or_default(),
    }
}

/// The environment's value for `s`, if a variable fixes it.
fn env(s: &Setting) -> Option<(String, f64)> {
    if let Target::OutputSize { .. } = s.target
        && let Some(&(w, h)) = FIXED_OUTPUT.get()
    {
        return Some((format!("{w}x{h}"), size(w, h)));
    }
    let var = s.env?;
    let text = std::env::var(var).ok()?;
    let value = match s.target {
        Target::UpscalerScale => text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| (0.33..=1.0).contains(v)),
        Target::Field { .. } => text
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|r| (1..=1000).contains(r))
            .map(f64::from),
        // One of the option's own values, by its text, or its number; off
        // also leaves the title's upscaler unhooked
        // (`larp_gpu::dlss::wanted`).
        Target::Upscaler | Target::FrameGenerator => match text.trim() {
            "0" if s.target == Target::Upscaler => Some(0.0),
            "1" => Some(1.0),
            "2" => Some(2.0),
            "3" if s.target == Target::Upscaler => Some(3.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        // A strength from 0 to 1, or off.
        Target::Sharpening => match text.trim() {
            t if t.eq_ignore_ascii_case("off") => Some(0.0),
            t => t.parse::<f64>().ok().filter(|v| (0.0..=1.0).contains(v)),
        },
        // Upscaler sharpening filter: rcas (0), cas (1) or nis (2).
        Target::Sharpener => match text.trim().to_ascii_lowercase().as_str() {
            "0" | "rcas" => Some(0.0),
            "1" | "cas" => Some(1.0),
            "2" | "nis" => Some(2.0),
            _ => None,
        },
        // FSR 4 or FSR 3.1, by the version's number (`4`, `4.0`, `3.1`,
        // `3.1.6`) or its name (`fsr4`, `fsr3.1`).
        Target::FsrVersion => {
            let t = text.trim().to_ascii_lowercase();
            let t = t.strip_prefix("fsr").unwrap_or(&t).trim();
            if t == "4" || t.starts_with("4.") {
                Some(4.0)
            } else if t == "3" || t.starts_with("3.") {
                Some(3.1)
            } else {
                None
            }
        }
        // One of the option's own values, by its text.
        Target::Reflex | Target::AntiLag | Target::NeuralRenderingScale | Target::NeuralReuse | Target::NeuralLook(_) => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(text.trim())).map(|c| c.value),
        Target::FrameWarp => larp_gpu::framewarp::Mode::parse(&text).map(|m| f64::from(m as u8)),
        Target::FrameWarpReach => larp_gpu::framewarp::parse_reach_env(&text).map(f64::from),
        Target::HdrPaperWhite => larp_gpu::hdr::parse_paper_white(&text).map(f64::from),
        // No variable of their own.
        Target::FirstPersonFov | Target::StickSensitivity(_) | Target::StickCurve(_) => None,
        // The same, or the variable's numbers: 0 none, 1 or 2 one picture
        // to each frame, 3 two, 4 three, 6 five (XeSS's experimental 6x).
        Target::FrameGeneration => match text.trim() {
            "0" => Some(0.0),
            "1" | "2" => Some(1.0),
            "3" => Some(2.0),
            "4" => Some(3.0),
            "6" => Some(5.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        // One of the title's sizes, by its text (`2560x1440`).
        Target::OutputSize { .. } => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(text.trim())).map(|c| c.value),
        // The levels down, 0 to 2 (0 or 1 for a switch), or one of the
        // option's own values.
        Target::TextureDetail | Target::SwapFaceButtons | Target::FirstPerson => match text.trim() {
            "0" => Some(0.0),
            "1" => Some(1.0),
            "2" if s.target == Target::TextureDetail => Some(2.0),
            t => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(t)).map(|c| c.value),
        },
        Target::RayReconstruction
        | Target::NeuralRendering
        | Target::ScreenEffect(_)
        | Target::Hdr
        | Target::RainFix
        | Target::InterfaceApart => {
            match text.trim().to_ascii_lowercase().as_str() {
                "0" | "off" | "false" | "no" => Some(0.0),
                "1" | "on" | "true" | "yes" => Some(1.0),
                _ => None,
            }
        }
        Target::DisplayMode => match text.trim().to_ascii_lowercase().as_str() {
            "windowed" | "window" | "0" => Some(0.0),
            "borderless" | "borderless-fullscreen" | "borderless_fullscreen" | "fullscreen" | "exclusive" | "1" => {
                Some(1.0)
            }
            _ => None,
        },
        Target::DrawScale => parse_scale_env(&text, 0.20, 1.50),
        Target::CrowdDensity | Target::TrafficDensity => parse_scale_env(&text, 0.0, 1.50),
        Target::PanelScale => match s.key {
            "panel_position" => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(text.trim())).map(|c| c.value),
            "menu_scale" => panels::parse_percent_env(&text, 75, 115),
            "overlay_opacity" => panels::parse_percent_env(&text, 40, 100),
            _ => panels::parse_percent_env(&text, 75, 200),
        },
        // `game`, or a level from 2 to 16.
        Target::Anisotropy => larp_gpu::parse_anisotropy(&text).map(f64::from),
        Target::PerfAlerts => s.choices.iter().find(|c| c.text.eq_ignore_ascii_case(text.trim())).map(|c| c.value),
    };
    match value {
        Some(v) => Some((text.trim().to_owned(), v)),
        None => {
            tracing::warn!("settings: {var}={text} is not a value this option takes, not used");
            None
        }
    }
}

/// Gives the layer the value of one of its own options that takes effect
/// while the title runs (`None`: its default); nothing for the others.
fn ours(target: Target, value: Option<f64>) {
    use crate::modules::gameinput::sticks;
    use larp_gpu::reflex::{self, Mode};
    match target {
        Target::AntiLag => larp_gpu::antilag::set(value != Some(0.0)),
        Target::Reflex => reflex::set(match value {
            Some(0.0) => Mode::Off,
            Some(2.0) => Mode::Boost,
            _ => Mode::On,
        }),
        Target::FrameWarp => larp_gpu::framewarp::set_mode(larp_gpu::framewarp::Mode::from_u8(
            value.unwrap_or(0.0) as u8,
        )),
        Target::FrameWarpReach => larp_gpu::framewarp::set_reach(value.map(|v| v as f32)),
        Target::FrameGeneration => {
            larp_gpu::dlssfg::ask(value.unwrap_or(0.0) as u32);
        }
        Target::Upscaler => larp_gpu::dlss::ask_upscaler(value.map(|v| v as u32)),
        Target::UpscalerScale => larp_gpu::dlss::ask_scale(value.unwrap_or(0.5)),
        Target::Sharpening => larp_gpu::sharpen::ask(value.unwrap_or(0.2)),
        Target::Sharpener => larp_gpu::sharpen::ask_mode(value.unwrap_or(0.0) as u32),
        Target::FsrVersion => larp_gpu::fsr::ask_version(value.map(|v| if v >= 4.0 { 4 } else { 3 })),
        Target::RayReconstruction => larp_gpu::rr::ask(value.map(|v| v != 0.0)),
        Target::NeuralRendering => larp_gpu::nr::ask(value.is_some_and(|v| v != 0.0)),
        Target::NeuralRenderingScale => larp_gpu::nr::ask_scale(value.unwrap_or(1.0)),
        Target::NeuralReuse => larp_gpu::nr::ask_reuse(value.unwrap_or(0.0) as u32),
        Target::NeuralLook(look) => {
            use larp_game::settings::NeuralLook as N;
            use larp_gpu::nr::Look;
            let look = match look {
                N::Style => Look::Style,
                N::Intensity => Look::Intensity,
                N::LocalStructure => Look::LocalStructure,
                N::LocalTone => Look::LocalTone,
                N::SkinStructure => Look::SkinStructure,
                N::AutomaticMask => Look::AutomaticMask,
            };
            larp_gpu::nr::ask_look(look, value);
        }
        Target::FrameGenerator => larp_gpu::dlssfg::ask_generator(value.map(|v| v as u32)),
        Target::InterfaceApart => larp_gpu::xefg::ask_interface_apart(value != Some(0.0)),
        Target::TextureDetail => larp_gpu::cardmem::ask_texture_drop(value.unwrap_or(0.0) as u32),
        // Read once, at the first sampler or pipeline.
        Target::Anisotropy => larp_gpu::ask_anisotropy(value.map(|v| v as u32)),
        Target::SwapFaceButtons => SWAP_FACE_BUTTONS.store(value == Some(1.0), Ordering::Relaxed),
        Target::RainFix => RAIN_FIX.store(value.map_or(0, |v| if v == 0.0 { 1 } else { 2 }), Ordering::Relaxed),
        Target::FirstPerson => crate::firstperson::set(value == Some(1.0)),
        Target::FirstPersonFov => FIRST_PERSON_FOV.store(value.unwrap_or(0.0) as u8, Ordering::Relaxed),
        // Read once, at the first translation; the aim vignette by `apps/larp` through
        // [`screen_effect_kept`].
        Target::ScreenEffect(effect) => {
            let kept = value.is_none_or(|v| v >= 0.5);
            match effect {
                ScreenEffect::DepthOfField => larp_gpu::shader_cache::ask_depth_of_field(kept),
                ScreenEffect::Vignette => larp_gpu::shader_cache::ask_vignette(kept),
                ScreenEffect::DarkEdges => larp_gpu::shader_cache::ask_dark_edges(kept),
                ScreenEffect::HeatHaze => larp_gpu::shader_cache::ask_heat_haze(kept),
                ScreenEffect::AimVignette => {}
            }
        }
        // Borderless fullscreen by default unless windowed is chosen.
        Target::DisplayMode => larp_gpu::ask_display_mode(value.is_none_or(|v| v >= 0.5)),
        Target::Hdr => larp_gpu::hdr::ask_hdr(value.is_some_and(|v| v >= 0.5)),
        Target::HdrPaperWhite => larp_gpu::hdr::ask_paper_white(value.map(|v| v as f32)),
        Target::CrowdDensity => crate::population::set_crowd(value.map(|v| v as f32)),
        Target::TrafficDensity => crate::population::set_traffic(value.map(|v| v as f32)),
        Target::StickSensitivity(stick) => sticks::set_sensitivity(stick, value.unwrap_or(1.0)),
        Target::StickCurve(stick) => sticks::set_quadratic(stick, value == Some(1.0)),
        Target::PerfAlerts => {
            use larp_gpu::overlay::advisor;
            advisor::set_mode(advisor::Mode::from_setting(value));
        }
        // By key, through [`apply_ours`].
        Target::PanelScale => {}
        Target::Field { .. } | Target::OutputSize { .. } | Target::DrawScale => {}
    }
}

/// How one of the layer's own options stands, where it can say: a line
/// for the menu, empty with nothing to say.
fn ours_status(def: &Setting) -> String {
    if matches!(def.key, "hdr_peak_brightness" | "hdr_black_level" | "hdr_brightness" | "hdr_paper_white") {
        if !larp_gpu::hdr::hdr_active() {
            return "No effect while HDR10 is inactive.".into();
        }
        if def.key == "hdr_peak_brightness"
            && let Some([_, peak, _]) = larp_gpu::hdr::display_info()
        {
            return format!("HDR10 display peak used by the game is {peak:.0} nits.");
        }
    }
    match def.target {
        Target::Reflex => larp_gpu::reflex::status(),
        Target::AntiLag => larp_gpu::antilag::status(),
        Target::FrameWarp | Target::FrameWarpReach => larp_gpu::framewarp::status(),
        Target::FrameGeneration => larp_gpu::dlssfg::status(),
        Target::Upscaler | Target::UpscalerScale => larp_gpu::dlss::status(),
        Target::Sharpening | Target::Sharpener => larp_gpu::sharpen::status(),
        Target::FsrVersion => larp_gpu::fsr::version_status(),
        Target::RayReconstruction => larp_gpu::rr::status(),
        Target::NeuralRendering | Target::NeuralRenderingScale | Target::NeuralReuse | Target::NeuralLook(_) => {
            larp_gpu::nr::status()
        }
        Target::FrameGenerator | Target::InterfaceApart => larp_gpu::dlssfg::status(),
        Target::TextureDetail => larp_gpu::cardmem::texture_drop_status(),
        Target::DisplayMode => larp_gpu::display_mode_status(),
        Target::Hdr | Target::HdrPaperWhite => larp_gpu::hdr::status(),
        Target::CrowdDensity => crate::population::crowd_status(),
        Target::TrafficDensity => crate::population::traffic_status(),
        Target::RainFix if !RAIN_HOOK.load(Ordering::Relaxed) => {
            "Rain Fix unavailable. Requires the weather hook for build 1.0.2.1.".into()
        }
        Target::StickSensitivity(_) | Target::StickCurve(_) => {
            if crate::mouselook::pad_screens_supported() {
                String::new()
            } else {
                "Stick response inactive on this build. Your choices are saved.".into()
            }
        }
        Target::PerfAlerts => larp_gpu::overlay::advisor::status(),
        Target::PanelScale
        | Target::Anisotropy
        | Target::SwapFaceButtons
        | Target::RainFix
        | Target::FirstPerson
        | Target::FirstPersonFov
        | Target::ScreenEffect(_)
        | Target::DrawScale
        | Target::Field { .. }
        | Target::OutputSize { .. } => String::new(),
    }
}

/// Writes the file's text, through a new file put in its place.
fn save(path: &Path, text: &str) -> std::io::Result<()> {
    let new = path.with_extension("ini.new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, path)
}

/// Reads only the shader-affecting settings, without creating or changing files,
/// menu state, or display/upscaler configuration. Missing files use gameplay's
/// defaults and the same environment precedence; malformed files remain errors.
/// Returns whether an existing settings file was read.
pub fn prepare_shaders(path: Option<&std::path::Path>) -> std::io::Result<bool> {
    let (text, found) = preparation_text(path)?;
    let file = file::File::parse(&text);
    let opts = read_options(&file, true, env).map_err(std::io::Error::other)?;
    for o in opts {
        if matches!(o.def.target, Target::ScreenEffect(_) | Target::Anisotropy) {
            ours(o.def.target, o.written());
        }
    }
    Ok(found)
}

fn preparation_text(path: Option<&std::path::Path>) -> std::io::Result<(String, bool)> {
    match path.map(std::fs::read_to_string).transpose() {
        Ok(Some(text)) => Ok((text, true)),
        Ok(None) => Ok((file::default_text(), false)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((file::default_text(), false)),
        Err(e) => Err(e),
    }
}

fn read_options(
    file: &file::File,
    strict: bool,
    environment: impl Fn(&Setting) -> Option<(String, f64)>,
) -> Result<Vec<Opt>, String> {
    let mut opts: Vec<Opt> = definitions().map(|def| Opt {
        def, wanted: None, running: None, queued: None, title: None, env: environment(def),
    }).collect();
    for line in file.strays() {
        if strict {
            return Err(format!("settings line {line}: not a `key = value` line"));
        }
        tracing::warn!("settings line {line}: not a `key = value` line, ignored");
    }
    for e in file.entries() {
        let Some(o) = opts.iter_mut().find(|o| o.def.key == e.key) else {
            tracing::warn!("settings line {}: unknown key `{}`, ignored", e.line, e.key);
            continue;
        };
        if o.def.at_launch() {
            if !e.value.eq_ignore_ascii_case("default") {
                tracing::warn!("settings line {}: {} is given at launch ({}), not in this file; ignored",
                    e.line, e.key, o.def.env.unwrap_or_default());
            }
            continue;
        }
        match parse(o.def, e.value) {
            Some(pick) => o.wanted = pick,
            None if strict => return Err(format!("settings line {}: `{}` is not a value of {}", e.line, e.value, e.key)),
            None => tracing::warn!("settings line {}: `{}` is not a value of {} ({}), ignored",
                e.line, e.value, e.key, file::values(o.def)),
        }
    }
    for o in &mut opts {
        o.running = o.wanted;
    }
    Ok(opts)
}

/// Reads the settings file at `path`, writing it with its defaults first
/// if there is none, and says in the log what it changes. Call before the
/// title runs.
pub fn load(path: PathBuf) {
    // F9, the notices and F10 speak the same language ([`zh::enabled`], [`pt::enabled`]).
    larp_overlay::lang::set_chinese(zh::enabled());
    larp_overlay::lang::set_portuguese(pt::enabled());
    let mut writable = true;
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let text = file::default_text();
            match save(&path, &text) {
                Ok(()) => println!(
                    "settings       {} written with its defaults",
                    path.display()
                ),
                Err(e) => tracing::warn!(
                    "settings: {} not written ({e}), the defaults are used",
                    path.display()
                ),
            }
            text
        }
        Err(e) => {
            tracing::warn!(
                "settings: {} not read ({e}), the defaults are used and it is not written",
                path.display()
            );
            writable = false;
            String::new()
        }
    };
    let file = file::File::parse(&text);
    let mut opts = read_options(&file, false, env).expect("non-strict settings parsing");
    for o in &mut opts {
        o.sync_fps_cap();
        apply_ours(o.def, o.written());
    }
    let set: Vec<String> = opts
        .iter()
        .filter(|o| o.wanted.is_some())
        .map(|o| format!("{}={}", o.def.key, o.text(o.wanted)))
        .collect();
    let fixed: Vec<String> = opts
        .iter()
        .filter_map(|o| {
            o.env
                .as_ref()
                .map(|(t, _)| format!("{}={t} ({})", o.def.key, fixed_by(o.def)))
        })
        .collect();
    println!(
        "settings       {}: {}{}",
        path.display(),
        if set.is_empty() {
            "every option at default (the title's own values)".to_owned()
        } else {
            format!(
                "{} of {} options set: {}",
                set.len(),
                opts.iter().filter(|o| !o.def.at_launch()).count(),
                set.join(", ")
            )
        },
        if fixed.is_empty() {
            String::new()
        } else {
            format!("; fixed by the environment: {}", fixed.join(", "))
        }
    );
    for o in opts.iter().filter(|o| matches!(o.def.target, Target::OutputSize { .. })) {
        let given = match &o.env {
            Some((_, v)) => format!("{} from {}", o.number(*v), fixed_by(o.def)),
            None => "the title's own, its saved setting".to_owned(),
        };
        println!("resolution     the title's output size this run: {given}");
    }
    *state() = Some(State {
        path,
        file,
        writable,
        opts,
        menu: menu::Menu::default(),
        manager: None,
        live: false,
        applied: false,
    });
}

/// The output size this run asks for (the environment's); `None` where the
/// title keeps its own saved one. Known from [`load`] on.
pub fn output_size() -> Option<(u32, u32)> {
    let guard = state();
    let s = guard.as_ref()?;
    let o = s.opts.iter().find(|o| matches!(o.def.target, Target::OutputSize { .. }))?;
    o.env.as_ref().map(|(_, v)| size_of(*v))
}

/// Whether this run keeps one of the title's screen effects (the variable's value, else the
/// file's at the start; kept at default except `AimVignette` which defaults to off unless
/// `aim_vignette=on`, `LARP_AIM_VIGNETTE=1`, or `LARP_NO_AIM_VIGNETTE=0`): for `apps/larp`'s
/// patch before the title runs.
pub fn screen_effect_kept(effect: ScreenEffect) -> bool {
    let default_kept = !matches!(effect, ScreenEffect::AimVignette);
    if matches!(effect, ScreenEffect::AimVignette)
        && let Ok(v) = std::env::var("LARP_NO_AIM_VIGNETTE")
    {
        let v = v.trim();
        if v == "0" || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false") {
            return true;
        }
        if v == "1" || v.eq_ignore_ascii_case("on") || v.eq_ignore_ascii_case("true") {
            return false;
        }
    }
    let guard = state();
    let Some(s) = guard.as_ref() else {
        return default_kept;
    };
    s.opts
        .iter()
        .find(|o| o.def.target == Target::ScreenEffect(effect))
        .and_then(Opt::written)
        .map_or(default_kept, |v| v >= 0.5)
}

/// The title's settings manager is hooked: its apply always, its update's
/// condition if `live` (else every change waits for the next start).
pub fn hooked(manager: &'static SettingsManager, live: bool) {
    if let Some(s) = state().as_mut() {
        s.manager = Some(manager);
        s.live = live;
    }
    #[cfg(feature = "diagnostics")]
    if live {
        let _ = count::TABLE.set(manager);
        larp_gpu::on_report(count::report);
    }
}

/// Diagnostics: what the hooks of the manager's update and of its condition
/// saw since the last report, so a run's log says whether a change made in
/// the menu was given, held by a flag of the manager ([`asking`] gives
/// nothing while either is set), and committed by an update.
#[cfg(feature = "diagnostics")]
mod count {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use larp_game::hooks::SettingsManager;

    /// The manager's offsets, read at every entry without the state's lock.
    pub(super) static TABLE: OnceLock<&'static SettingsManager> = OnceLock::new();
    /// Updates entered, and times the update's condition was asked.
    static CALLS: AtomicU64 = AtomicU64::new(0);
    static ASKED: AtomicU64 = AtomicU64::new(0);
    /// Of them, with the pending flag set and with the restart flag set at
    /// entry, whether or not a change of ours waited.
    static PENDING: AtomicU64 = AtomicU64::new(0);
    static RESTART: AtomicU64 = AtomicU64::new(0);
    /// Of them, with a change of ours waiting, and of those held by a flag.
    static WAITING: AtomicU64 = AtomicU64::new(0);
    static HELD: AtomicU64 = AtomicU64::new(0);
    /// Sets of ours given, and of those the title took as no change.
    static GIVEN: AtomicU64 = AtomicU64::new(0);
    static UNCHANGED: AtomicU64 = AtomicU64::new(0);

    /// At the update's entry.
    ///
    /// # Safety
    /// As [`super::updating`].
    pub(super) unsafe fn entered(manager: usize) {
        CALLS.fetch_add(1, Relaxed);
        let Some(m) = TABLE.get() else { return };
        // SAFETY: the manager's flag bytes (the caller; offsets of the table).
        let (pending, restart) = unsafe {
            (
                ((manager + m.pending_flag_at) as *const u8).read() != 0,
                ((manager + m.restart_flag_at) as *const u8).read() != 0,
            )
        };
        PENDING.fetch_add(u64::from(pending), Relaxed);
        RESTART.fetch_add(u64::from(restart), Relaxed);
    }

    pub(super) fn asked() {
        ASKED.fetch_add(1, Relaxed);
    }

    pub(super) fn waiting() {
        WAITING.fetch_add(1, Relaxed);
    }

    pub(super) fn held() {
        HELD.fetch_add(1, Relaxed);
    }

    pub(super) fn given(changed: bool) {
        GIVEN.fetch_add(1, Relaxed);
        UNCHANGED.fetch_add(u64::from(!changed), Relaxed);
    }

    /// The report's line: when the update ran or a change of ours waits.
    pub(super) fn report() {
        let take = |c: &AtomicU64| c.swap(0, Relaxed);
        let (calls, asked) = (take(&CALLS), take(&ASKED));
        let (pending, restart) = (take(&PENDING), take(&RESTART));
        let (waiting, held) = (take(&WAITING), take(&HELD));
        let (given, unchanged) = (take(&GIVEN), take(&UNCHANGED));
        let queued = super::QUEUED.load(Relaxed);
        if calls == 0 && given == 0 && !queued {
            return;
        }
        tracing::debug!(
            "settings manager's update since the last report: {calls} calls, at entry the pending flag set in \
             {pending} and the restart flag in {restart}; its condition asked {asked} times, {waiting} with a \
             change of ours waiting, {held} of them held by a flag; {given} sets given ({unchanged} taken as no \
             change); a change of ours waiting now: {}",
            if queued { "yes" } else { "no" }
        );
    }
}

/// Reads a field of a settings block.
///
/// # Safety
/// `block` must be a settings block of [`BLOCK_SIZE`] bytes.
unsafe fn read(block: *const u8, at: usize, kind: Kind) -> f64 {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => f64::from(p.read()),
            Kind::U32 => f64::from(p.cast::<u32>().read_unaligned()),
            Kind::I32 => f64::from(p.cast::<i32>().read_unaligned()),
            Kind::F32 => f64::from(p.cast::<f32>().read_unaligned()),
        }
    }
}

/// Writes a field of a settings block.
///
/// # Safety
/// As [`read`], and the block writable.
unsafe fn write(block: *mut u8, at: usize, kind: Kind, v: f64) {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => p.write(u8::from(v != 0.0)),
            Kind::U32 => p.cast::<u32>().write_unaligned(v as u32),
            Kind::I32 => p.cast::<i32>().write_unaligned(v as i32),
            Kind::F32 => p.cast::<f32>().write_unaligned(v as f32),
        }
    }
}

/// The value an option has in a settings block; `None` for one of the
/// layer's own options.
///
/// # Safety
/// As [`read`].
unsafe fn get(block: *const u8, target: Target) -> Option<f64> {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => Some(read(block, at, kind)),
            Target::OutputSize { width_at, height_at } => Some(size(
                read(block, width_at, Kind::U32) as u32,
                read(block, height_at, Kind::U32) as u32,
            )),
            Target::UpscalerScale
            | Target::Reflex
            | Target::AntiLag
            | Target::FrameWarp
            | Target::Upscaler
            | Target::Sharpening
            | Target::Sharpener
            | Target::FsrVersion
            | Target::RayReconstruction
            | Target::NeuralRendering
            | Target::NeuralRenderingScale
            | Target::NeuralReuse
            | Target::NeuralLook(_)
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::InterfaceApart
            | Target::TextureDetail
            | Target::Anisotropy
            | Target::SwapFaceButtons
            | Target::FirstPerson
            | Target::ScreenEffect(_)
            | Target::PanelScale
            | Target::PerfAlerts
            | Target::DisplayMode
            | Target::Hdr
            | Target::DrawScale
            | Target::CrowdDensity
            | Target::TrafficDensity
            | Target::RainFix
            | Target::FrameWarpReach
            | Target::FirstPersonFov
            | Target::HdrPaperWhite
            | Target::StickSensitivity(_)
            | Target::StickCurve(_) => None,
        }
    }
}

/// Puts an option's value into a settings block; nothing for one of the
/// layer's own options.
///
/// # Safety
/// As [`write`].
unsafe fn put(block: *mut u8, target: Target, v: f64) {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => write(block, at, kind, v),
            Target::OutputSize { width_at, height_at } => {
                let (w, h) = size_of(v);
                write(block, width_at, Kind::U32, f64::from(w));
                write(block, height_at, Kind::U32, f64::from(h));
            }
            Target::UpscalerScale
            | Target::Reflex
            | Target::AntiLag
            | Target::FrameWarp
            | Target::Upscaler
            | Target::Sharpening
            | Target::Sharpener
            | Target::FsrVersion
            | Target::RayReconstruction
            | Target::NeuralRendering
            | Target::NeuralRenderingScale
            | Target::NeuralReuse
            | Target::NeuralLook(_)
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::InterfaceApart
            | Target::TextureDetail
            | Target::Anisotropy
            | Target::SwapFaceButtons
            | Target::FirstPerson
            | Target::ScreenEffect(_)
            | Target::PanelScale
            | Target::PerfAlerts
            | Target::DisplayMode
            | Target::Hdr
            | Target::DrawScale
            | Target::CrowdDensity
            | Target::TrafficDensity
            | Target::RainFix
            | Target::FrameWarpReach
            | Target::FirstPersonFov
            | Target::HdrPaperWhite
            | Target::StickSensitivity(_)
            | Target::StickCurve(_) => {}
        }
    }
}

fn is_draw_scale_controlled(key: &str) -> bool {
    matches!(key, "lod_scale" | "grass_lod" | "small_cull_threshold")
}

fn draw_scale_value(opts: &[Opt]) -> Option<f64> {
    opts.iter()
        .find(|o| o.def.target == Target::DrawScale)
        .and_then(Opt::written)
}

/// Scales un-overridden draw-distance fields (`lod_scale`, `grass_lod`,
/// and inverse `small_cull_threshold` for `< 1.0`) from their captured base `o.title`,
/// or restores `o.title` when `scale` is `None`.
///
/// # Safety
/// `block` must be a writable settings block of [`BLOCK_SIZE`] bytes.
unsafe fn apply_draw_scale(block: *mut u8, opts: &[Opt], scale: Option<f64>) {
    for o in opts {
        if !is_draw_scale_controlled(o.def.key) || o.written().is_some() {
            continue;
        }
        let Some(base) = o.title else {
            continue;
        };
        let val = match scale {
            None => base,
            Some(s) => match o.def.key {
                "lod_scale" => {
                    if base > 0.0 {
                        (base * s).clamp(0.15, 4.0)
                    } else {
                        base
                    }
                }
                "grass_lod" => {
                    if base > 0.0 {
                        (base * s).clamp(0.10, 4.0)
                    } else {
                        base
                    }
                }
                "small_cull_threshold" => {
                    if s < 1.0 {
                        if base > 0.0 {
                            (base / s).min(4.0)
                        } else {
                            ((1.0 - s) * 2.5).clamp(0.0, 4.0)
                        }
                    } else {
                        base
                    }
                }
                _ => base,
            },
        };
        // SAFETY: `o.def.target` is a valid `Target::Field` within `BLOCK_SIZE` bytes of `block`.
        unsafe { put(block, o.def.target, val) };
    }
}

/// At the entry of `frame_settings_mgr_apply(manager, block, flag)`: our
/// values into `block`, which the title is about to make current; the
/// title's own values read from it first where ours are not in it.
///
/// # Safety
/// `block` must be the title's settings block, [`BLOCK_SIZE`] bytes,
/// writable, and not read by another thread meanwhile.
pub unsafe fn applying(block: *mut u8) {
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let first = !s.applied;
    s.applied = true;
    let draw_scale = draw_scale_value(&s.opts);
    let mut ours = Vec::new();
    for o in &mut s.opts {
        // SAFETY: the caller's block.
        let Some(was) = (unsafe { get(block, o.def.target) }) else {
            continue;
        };
        // Never remember the one-frame refresh as the title's default.
        // A genuine change by the title still wins, including during the step.
        let was = if o.def.key == "hdr_black_level" {
            let step = HDR_STEP.load(Ordering::Acquire);
            hdr_title_level(was, step, STEP_FROM.load(Ordering::Relaxed))
        } else {
            was
        };
        // Our scaled blur in the block is not the title's own value.
        let ours_scaled = o.def.key == BLUR_SCALE_KEY
            && o.title.is_some()
            && BLUR_PUT_BITS.load(Ordering::Relaxed) != 0
            && (was as f32).to_bits() == BLUR_PUT_BITS.load(Ordering::Relaxed);
        match o.written() {
            None => {
                if !ours_scaled
                    && (first
                        || o.title.is_none()
                        || !(draw_scale.is_some() && is_draw_scale_controlled(o.def.key)))
                {
                    o.title = Some(was);
                }
                // A retail value that breaks the picture is held (`held`).
                if let Some(v) = held::value(o.def.key, None, o.title)
                    && v != was
                {
                    // SAFETY: as above, and writable (the caller).
                    unsafe { put(block, o.def.target, v) };
                    if first {
                        ours.push(format!("{} {} (held; the title's {})", o.def.key, o.number(v), o.number(was)));
                    }
                }
            }
            Some(v) => {
                if first {
                    o.title = Some(was);
                }
                let v = held::value(o.def.key, Some(v), o.title).unwrap_or(v);
                // SAFETY: as above, and writable (the caller).
                unsafe { put(block, o.def.target, v) };
                if first {
                    ours.push(format!(
                        "{} {} (the title's {})",
                        o.def.key,
                        o.number(v),
                        o.number(was)
                    ));
                }
                if o.def.env == Some("LARP_FRAME_RATE") && o.env.is_some() && was != v {
                    println!(
                        "frame rate     the title's settings held a cap of {was} frames a second: made {v} (LARP_FRAME_RATE)"
                    );
                }
            }
        }
    }
    if let Some(o) = s.opts.iter().find(|o| o.def.key == "frame_rate") {
        note_frame_cap(o.written().or(o.title));
    }
    if let Some(scale) = draw_scale {
        // SAFETY: `block` is writable (`BLOCK_SIZE` bytes) per caller contract.
        unsafe { apply_draw_scale(block, &s.opts, Some(scale)) };
        if first {
            ours.push(format!("draw_scale {}%", (scale * 100.0).round() as u32));
        }
    }
    // SAFETY: the caller's block, writable.
    if let Some(divisor) = unsafe { put_blur(block, &s.opts) }
        && divisor != 1
        && first
    {
        ours.push(format!("motion_blur_scale / {divisor} (frame generation)"));
    }
    // SAFETY: the caller's block, writable.
    unsafe { ui_layout(block, first) };
    if HDR_STEP.load(Ordering::Acquire) == STEP_GIVEN {
        if let Some(at) = black_level_at() {
            // SAFETY: the caller's block, writable; a field of the table.
            let level = unsafe { read(block, at, Kind::U32) as u32 };
            let from = STEP_FROM.load(Ordering::Relaxed);
            if let Some(to) = keep_hdr_step(level, from) {
                // The apply of our step: our own black level, if set, would undo it.
                // SAFETY: the caller's block, writable; a field of the table.
                unsafe { write(block, at, Kind::U32, f64::from(to)) };
                HDR_STEP.store(STEP_BACK, Ordering::Release);
            } else {
                HDR_STEP.store(STEP_DONE, Ordering::Release);
                println!(
                    "settings       HDR refresh left the title's changed black level ({level}) alone"
                );
            }
        } else {
            HDR_STEP.store(STEP_DONE, Ordering::Release);
        }
    }
    if first {
        println!(
            "settings       the title's first settings apply: {}",
            if ours.is_empty() {
                "nothing of ours in it".to_owned()
            } else {
                format!("ours put in: {}", ours.join(", "))
            }
        );
    }
}

/// The output this run's first settings apply made current.
struct RunOutput {
    /// The size the title makes its targets at, once (`(0, 0)` before it).
    size: (u32, u32),
    /// Whether that is the listed size put in place of one the title does
    /// not list ([`settle_output`]): kept so at every apply.
    fell_back: bool,
}

static RUN_OUTPUT: std::sync::Mutex<RunOutput> = std::sync::Mutex::new(RunOutput {
    size: (0, 0),
    fell_back: false,
});

/// The run's output size in `block` (its width and height at `at`): read at
/// the first apply into `run`. A size the title does not list (16:10: asked
/// for, or saved from a run that had `larp-ultrawide`'s any-resolution
/// patches) without such patches in (`patched`, asked then: none asked
/// for, or they declined) would leave the title on one of its own modes
/// while the budget was sized for this one, so the listed size inside it
/// takes its place; the budget follows (`ON_OUTPUT`). That stays so at every
/// later apply, which would otherwise put the environment's size back
/// (`applying`) for the next frame reset to build its targets at.
///
/// # Safety
/// `block` must be a writable settings block of [`BLOCK_SIZE`] bytes.
unsafe fn settle_output(
    block: *mut u8,
    (width_at, height_at): (usize, usize),
    first: bool,
    run: &mut RunOutput,
    patched: impl FnOnce() -> bool,
) {
    // SAFETY: inside the block (the table), by the caller.
    unsafe {
        if first {
            run.size = (
                read(block, width_at, Kind::U32) as u32,
                read(block, height_at, Kind::U32) as u32,
            );
            let (w, h) = run.size;
            if w != 0 && h != 0 && !larp_game::settings::title_lists(w, h) && !patched() {
                let (lw, lh) = listed_within(w, h);
                println!(
                    "ui layout      output {w}x{h} is not one of the title's sizes and no any-resolution patches are in (see the uw: lines): {lw}x{lh}"
                );
                run.size = (lw, lh);
                run.fell_back = true;
            }
        }
        if run.fell_back {
            write(block, width_at, Kind::U32, f64::from(run.size.0));
            write(block, height_at, Kind::U32, f64::from(run.size.1));
        }
    }
}

/// Called once with the run's output size at the first settings apply,
/// before the title makes its back buffers ([`on_output`]).
static ON_OUTPUT: std::sync::OnceLock<Box<dyn Fn(u32, u32) + Send + Sync>> = std::sync::OnceLock::new();

/// `f` is called once with the run's output size, at the title's first
/// settings apply: the size whichever way it was chosen (the environment,
/// or the title's own saved one), for what must be sized from it
/// before the title makes its back buffers (`apps/larp` hooks'
/// `backbuffer_budget`).
pub fn on_output(f: impl Fn(u32, u32) + Send + Sync + 'static) {
    let _ = ON_OUTPUT.set(Box::new(f));
}

/// Whether `larp-ultrawide`'s any-resolution patches are in the title this
/// run (`apps/larp` mods, before the title starts, give the question;
/// [`ui_layout`] asks it once, at the first settings apply): only then does
/// the title take an output size it does not list.
static ANY_SIZE: std::sync::OnceLock<Box<dyn Fn() -> bool + Send + Sync>> =
    std::sync::OnceLock::new();

/// Gives [`ANY_SIZE`]'s question: `patched` answers whether the
/// any-resolution patches are in, and from then on that they stay as they
/// are (`larp_ultrawide::settle`).
pub fn any_size_patches(patched: impl Fn() -> bool + Send + Sync + 'static) {
    let _ = ANY_SIZE.set(Box::new(patched));
}

fn any_size() -> bool {
    ANY_SIZE.get().is_some_and(|patched| patched())
}

/// The largest of the title's own sizes inside `w` x `h` (the smallest of
/// them when none fits).
fn listed_within(w: u32, h: u32) -> (u32, u32) {
    larp_game::settings::TITLE_SIZES
        .iter()
        .copied()
        .filter(|&(lw, lh)| lw <= w && lh <= h)
        .max_by_key(|&(lw, lh)| u64::from(lw) * u64::from(lh))
        .unwrap_or((1280, 720))
}

/// Retail b99f876b: the UI plane (the video settings' `uiOverlay` +0x638 and
/// `uiResolution` +0x63C, +0x640). With it on, the title makes a second set
/// of back buffers at that size, draws its interface into it and hands both
/// planes over (`larp_gpu` planes stretches each over the window). With an
/// output other than 4K it is on at 4K, as the back-buffer budget sized for
/// that output expects (`apps/larp` hooks' `backbuffer_budget`), also for a
/// size the title does not list (16:10): `larp-ultrawide` reads this layer's
/// detour of the settings apply as a fork that forces 3840x2160 here, and
/// maps its UI from that size; at 4K it is
/// off unless the run explicitly budgets a separate 4K plane (a flag from a run at
/// another size would otherwise stay on). The size is the run's, from its
/// first apply: the title makes its back buffers once.
///
/// # Safety
/// `block` must be the title's settings block, writable.
unsafe fn ui_layout(block: *mut u8, first: bool) {
    let Some((width_at, height_at)) = SETTINGS.iter().find_map(|d| match d.target {
        Target::OutputSize { width_at, height_at } => Some((width_at, height_at)),
        _ => None,
    }) else {
        return;
    };
    let mut guard = RUN_OUTPUT.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: inside the block (the table), by the caller.
    unsafe {
        settle_output(block, (width_at, height_at), first, &mut guard, any_size);
        let run = &guard.size;
        if first {
            println!(
                "ui layout      output {}x{}; the title's UI plane as it came: on {}, {}x{}",
                run.0,
                run.1,
                read(block, 0x638, Kind::Bool),
                read(block, 0x63C, Kind::U32),
                read(block, 0x640, Kind::U32)
            );
            if let Some(f) = ON_OUTPUT.get() {
                f(run.0, run.1);
            }
        }
        match *run {
            (0, _) | (_, 0) => {}
            (3840, 2160) if !larp_gpu::dlssfg::separate_4k_ui() => write(block, 0x638, Kind::Bool, 0.0),
            _ => {
                write(block, 0x638, Kind::Bool, 1.0);
                write(block, 0x63C, Kind::U32, 3840.0);
                write(block, 0x640, Kind::U32, 2160.0);
            }
        }
    }
}

/// At the entry of `frame_settings_mgr_update(manager)`, in a diagnostics
/// build: counted.
///
/// # Safety
/// `manager` must be the title's settings manager.
#[cfg(feature = "diagnostics")]
pub unsafe fn updating(manager: usize) {
    // SAFETY: the caller's.
    unsafe { count::entered(manager) };
}

/// At the entry of `frame_settings_mgr_needs_update(manager)`: a change
/// waiting to take effect in this run goes to the manager's set in a copy
/// of its current block, unless the manager holds a pending or a
/// restart-pending block of its own (then at a later frame).
///
/// The place is the title's: the manager's update is a node of a job
/// graph the title begins every frame, and this function is the node's
/// condition. With the settings file idle and nothing pending it answers
/// no and the update is not entered, which is every frame of the world;
/// the update itself is no place to hand a change over. The condition is
/// asked every frame, after the frame before's run of the graph was waited
/// for and before this one's update can be queued, so the set races with
/// no update, and its answer then has the pending flag the set raised:
/// the update commits the change in the same frame. A change of the
/// restart list needs no update (`larp_game::settings::When::Reset`).
///
/// # Safety
/// `manager` must be the title's settings manager, at the entry of its
/// update's condition.
pub unsafe fn asking(manager: usize) {
    #[cfg(feature = "diagnostics")]
    count::asked();
    if HDR_STEP.load(Ordering::Acquire) != STEP_DONE {
        // SAFETY: the caller's.
        unsafe { hdr_step(manager) };
    }
    // Frame generation turned on, off or to another count: the blur follows.
    let blur_due = blur_divisor() != BLUR_DIVISOR_PUT.load(Ordering::Relaxed);
    if !QUEUED.load(Ordering::Acquire) && !blur_due {
        return;
    }
    #[cfg(feature = "diagnostics")]
    count::waiting();
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let Some(m) = s.manager else { return };
    // SAFETY: the manager's flag bytes (the caller; offsets of the table).
    let busy = unsafe {
        ((manager + m.pending_flag_at) as *const u8).read() != 0
            || ((manager + m.restart_flag_at) as *const u8).read() != 0
    };
    if busy {
        #[cfg(feature = "diagnostics")]
        count::held();
        return;
    }
    // Aligned as the title's own blocks; a copy the title only reads.
    let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
    let block = copy.as_mut_ptr().cast::<u8>();
    // SAFETY: the manager's current block, BLOCK_SIZE bytes; written only
    // on this thread (by the apply).
    unsafe {
        std::ptr::copy_nonoverlapping((manager + m.current_at) as *const u8, block, BLOCK_SIZE)
    };
    let mut given = Vec::new();
    let mut live_frame_rate: Option<Option<u32>> = None;
    let mut recalc_draw_scale = false;
    for o in &mut s.opts {
        let Some(pick) = o.queued.take() else {
            continue;
        };
        o.running = pick;
        o.sync_fps_cap();
        if o.def.target == Target::DrawScale {
            recalc_draw_scale = true;
            given.push(format!(
                "draw_scale={}",
                pick.map_or("default", |i| o.def.choices[i].text)
            ));
        } else if o.def.target.in_block()
            && let Some(v) = pick.map(|i| o.def.choices[i].value).or(o.title)
        {
            // SAFETY: our copy, BLOCK_SIZE bytes.
            unsafe { put(block, o.def.target, v) };
            given.push(format!("{}={}", o.def.key, o.number(v)));
            if o.def.key == "frame_rate" {
                live_frame_rate = Some(Some(v.round() as u32));
            }
            if is_draw_scale_controlled(o.def.key) && pick.is_none() {
                recalc_draw_scale = true;
            }
        } else if o.def.key == "frame_rate" {
            live_frame_rate = Some(None);
        }
    }
    if recalc_draw_scale {
        let scale = draw_scale_value(&s.opts);
        // SAFETY: our copy, BLOCK_SIZE bytes.
        unsafe { apply_draw_scale(block, &s.opts, scale) };
    }
    // A queued blur scale is the unscaled one: scaled again. Not before the
    // title's first apply, which reads its own value.
    if s.applied {
        // SAFETY: our copy, BLOCK_SIZE bytes.
        if let Some(divisor) = unsafe { put_blur(block, &s.opts) }
            && blur_due
        {
            given.push(format!("motion_blur_scale / {divisor} (frame generation)"));
        }
    }
    QUEUED.store(false, Ordering::Release);
    drop(guard);
    if given.is_empty() {
        return;
    }
    if let Some(fps) = live_frame_rate {
        larp_gpu::frame::apply_live_fps(fps);
    }
    // SAFETY: the caller's manager and our aligned copy of its block.
    let changed = unsafe { give(manager, m, block) };
    #[cfg(feature = "diagnostics")]
    count::given(changed);
    println!(
        "settings       given at once to the title's settings manager ({}): {}{}",
        thread(),
        given.join(", "),
        if changed { "" } else { "; it took no change" }
    );
    drop(copy);
}

/// Give the manager a settings block. Its set method copies the block
/// (frame_settings_copy into its pending block), does not keep it, and
/// returns the change bit.
///
/// # Safety
/// As [`asking`]. `m` must describe this manager and `block` must point to
/// an aligned, readable copy of its current settings with our changes.
unsafe fn give(manager: usize, m: &SettingsManager, block: *const u8) -> bool {
    // SAFETY: the manager's vtable and its set slot (the table).
    unsafe {
        let vtable = *(manager as *const usize);
        let set: extern "system" fn(usize, usize) -> u8 =
            std::mem::transmute(*((vtable + m.set_slot) as *const usize));
        set(manager, block as usize) & 1 != 0
    }
}

/// Where the one-frame step of the title's HDR black level stands
/// ([`hdr_step`]).
static HDR_STEP: AtomicU8 = AtomicU8::new(STEP_WAITING);
/// For the world to draw.
const STEP_WAITING: u8 = 0;
/// Given with the level one step off; [`applying`] keeps the step.
const STEP_GIVEN: u8 = 1;
/// Applied; the level goes back at the next frame.
const STEP_BACK: u8 = 2;
const STEP_DONE: u8 = 3;
/// The black level the step went from.
static STEP_FROM: AtomicU32 = AtomicU32::new(0);

#[derive(Debug, PartialEq, Eq)]
enum PendingHdrStep {
    Applied,
    Restore(u32),
    Changed(u32),
    NotApplied(u32),
}

fn pending_hdr_step(step: u8, level: u32, from: u32) -> PendingHdrStep {
    let to = stepped(from);
    match (step, level) {
        (STEP_GIVEN, level) if level == to => PendingHdrStep::Applied,
        (STEP_GIVEN, level) if level == from => PendingHdrStep::NotApplied(level),
        (STEP_GIVEN, level) => PendingHdrStep::Changed(level),
        (STEP_BACK, level) if level == to => PendingHdrStep::Restore(from),
        (STEP_BACK, level) => PendingHdrStep::Changed(level),
        _ => PendingHdrStep::NotApplied(level),
    }
}

fn keep_hdr_step(level: u32, from: u32) -> Option<u32> {
    let to = stepped(from);
    (level == from || level == to).then_some(to)
}

fn hdr_title_level(was: f64, step: u8, from: u32) -> f64 {
    if matches!(step, STEP_GIVEN | STEP_BACK) && was == f64::from(stepped(from)) {
        f64::from(from)
    } else {
        was
    }
}

fn parse_hdr_refresh(value: &str) -> bool {
    !matches!(value.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
}

fn hdr_refresh_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        let enabled = std::env::var("LARP_HDR_REFRESH").map_or(true, |v| parse_hdr_refresh(&v));
        if !enabled {
            println!("settings       startup HDR refresh disabled by LARP_HDR_REFRESH");
        }
        enabled
    })
}

#[derive(Debug, PartialEq, Eq)]
enum HdrStartup {
    Unavailable,
    Wait,
    Ready,
}

fn hdr_startup(available: bool, active: bool) -> HdrStartup {
    if !available {
        HdrStartup::Unavailable
    } else if !active {
        HdrStartup::Wait
    } else {
        HdrStartup::Ready
    }
}

/// Startup workaround for intermittent dim HDR. The display query is cached,
/// but the title sometimes misses its first HDR settings apply. Replace this
/// step once the renderer's initialization or listener ordering is understood.
/// Setting unchanged values has no effect. After two seconds of world draws,
/// change black level for one frame, then restore it even if HDR goes inactive.
/// Only with HDR10 opted in and Windows HDR on; `LARP_HDR_REFRESH=0`
/// disables the workaround for diagnosis.
///
/// # Safety
/// As [`asking`].
unsafe fn hdr_step(manager: usize) {
    let step = HDR_STEP.load(Ordering::Acquire);
    if step == STEP_DONE {
        return;
    }
    if step == STEP_WAITING {
        // display_info is cached for the run and includes the HDR opt-in.
        // Swap-chain activity can change on resize or Alt+Enter.
        let available = hdr_refresh_enabled() && larp_gpu::hdr::display_info().is_some();
        match hdr_startup(available, larp_gpu::hdr::hdr_active()) {
            HdrStartup::Unavailable => {
                HDR_STEP.store(STEP_DONE, Ordering::Release);
                return;
            }
            HdrStartup::Wait => return,
            HdrStartup::Ready if !world_drawn() => return,
            HdrStartup::Ready => {}
        }
    }
    let Some(at) = black_level_at() else {
        HDR_STEP.store(STEP_DONE, Ordering::Release);
        return;
    };
    let Some(m) = state().as_ref().and_then(|s| s.manager) else {
        return;
    };
    // SAFETY: the manager's flag bytes (the caller; offsets of the table).
    let busy = unsafe {
        ((manager + m.pending_flag_at) as *const u8).read() != 0
            || ((manager + m.restart_flag_at) as *const u8).read() != 0
    };
    if busy {
        return;
    }
    let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
    let block = copy.as_mut_ptr().cast::<u8>();
    // SAFETY: the manager's current block, BLOCK_SIZE bytes, as in `asking`.
    unsafe {
        std::ptr::copy_nonoverlapping((manager + m.current_at) as *const u8, block, BLOCK_SIZE)
    };
    // SAFETY: our copy.
    let level = unsafe { read(block, at, Kind::U32) } as u32;
    let from = STEP_FROM.load(Ordering::Relaxed);
    let to = if step == STEP_WAITING {
        STEP_FROM.store(level, Ordering::Relaxed);
        HDR_STEP.store(STEP_GIVEN, Ordering::Release);
        stepped(level)
    } else {
        match pending_hdr_step(step, level, from) {
            PendingHdrStep::Applied => {
                // The apply hook did not run, but the title now holds our
                // temporary value. Restore it on the next settings pass.
                HDR_STEP.store(STEP_BACK, Ordering::Release);
                println!(
                    "settings       HDR refresh apply was observed; restoring on the next pass"
                );
                return;
            }
            PendingHdrStep::Restore(value) => {
                HDR_STEP.store(STEP_DONE, Ordering::Release);
                value
            }
            PendingHdrStep::Changed(value) => {
                HDR_STEP.store(STEP_DONE, Ordering::Release);
                println!(
                    "settings       HDR refresh kept the title's changed black level ({value})"
                );
                return;
            }
            PendingHdrStep::NotApplied(value) => {
                HDR_STEP.store(STEP_DONE, Ordering::Release);
                println!("settings       HDR refresh was not applied; keeping black level {value}");
                return;
            }
        }
    };
    // SAFETY: our copy.
    unsafe { write(block, at, Kind::U32, f64::from(to)) };
    // SAFETY: the caller's manager and our aligned copy of its block.
    let changed = unsafe { give(manager, m, block) };
    if !changed {
        // Nothing pending, so no apply comes.
        HDR_STEP.store(STEP_DONE, Ordering::Release);
    }
    println!(
        "settings       the title's HDR picture: black level {level} -> {to} {}{}",
        if step == STEP_WAITING {
            "for a frame, so the picture takes its HDR settings"
        } else {
            "(back)"
        },
        if changed { "" } else { " (no change)" }
    );
    drop(copy);
}

/// The black level one step off, within 0 to 100.
fn stepped(level: u32) -> u32 {
    if level < 100 { level + 1 } else { level - 1 }
}

/// Where the title's settings block holds its HDR black level.
fn black_level_at() -> Option<usize> {
    SETTINGS.iter().find(|s| s.key == "hdr_black_level").and_then(|s| match s.target {
        Target::Field { at, .. } => Some(at),
        _ => None,
    })
}

/// Whether the title has drawn its world for two seconds without a break.
fn world_drawn() -> bool {
    larp_gpu::world_drawn_for().is_some_and(|t| t >= std::time::Duration::from_secs(2))
}

/// The calling thread, for the log.
fn thread() -> String {
    // SAFETY: a plain query.
    let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    format!("thread {id}")
}

/// The menu writes the new value to disk in all three cases. On affected
/// cards avoid reallocating upscaler targets while frames are in flight.
fn upscaler_when(live: bool, defer: bool) -> When {
    if !live {
        When::Start("none of DLSS, FSR and XeSS is there, or no hook of the title's frame reset")
    } else if defer {
        When::Start("upscaler changes deferred by LARP_DEFER_UPSCALER_RESET")
    } else {
        When::Reset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_shader_settings_missing_file_uses_defaults_without_writing() {
        let root = PathBuf::from("target").join(format!("offline-settings-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.ini");
        let (text, found) = preparation_text(Some(&path)).unwrap();
        assert!(!found);
        assert!(!path.exists());
        let file = file::File::parse(&text);
        let opts = read_options(&file, true, |_| None).unwrap();
        assert!(opts.iter().filter(|o| matches!(o.def.target, Target::ScreenEffect(_)))
            .all(|o| o.written().is_none_or(|v| v >= 0.5)));
        assert!(preparation_text(Some(&root)).is_err(), "non-files must not silently use defaults");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn offline_shader_settings_share_gameplay_file_and_environment_precedence() {
        let file = file::File::parse("depth_of_field = off\nvignette = off\n");
        let environment = |def: &Setting| {
            (def.key == "depth_of_field").then(|| ("1".to_owned(), 1.0))
        };
        let offline = read_options(&file, true, environment).unwrap();
        let gameplay = read_options(&file, false, environment).unwrap();
        let effects = |opts: &[Opt]| opts.iter()
            .filter(|o| matches!(o.def.target, Target::ScreenEffect(_)))
            .map(|o| (o.def.key, o.written())).collect::<Vec<_>>();
        assert_eq!(effects(&offline), effects(&gameplay));
        assert_eq!(offline.iter().find(|o| o.def.key == "depth_of_field").unwrap().written(), Some(1.0));
        assert_eq!(offline.iter().find(|o| o.def.key == "vignette").unwrap().written(), Some(0.0));
        assert!(read_options(&file::File::parse("vignette = broken"), true, |_| None).is_err());
        assert!(read_options(&file::File::parse("not settings"), true, |_| None).is_err());
    }

    #[test]
    fn motion_blur_is_one_shown_picture_long_under_frame_generation() {
        assert_eq!(scaled_blur(1.0, 1), 1.0);
        assert_eq!(scaled_blur(1.0, 2), 0.5);
        assert_eq!(scaled_blur(1.5, 4), 0.375);
        assert_eq!(scaled_blur(1.0, 0), 1.0);
        let def = SETTINGS.iter().find(|s| s.key == BLUR_SCALE_KEY).unwrap();
        assert!(matches!(def.target, Target::Field { kind: Kind::F32, .. }));
        assert_eq!(def.when, When::Now);
    }

    #[test]
    fn sharpener_accepts_nis_and_keeps_rcas_default() {
        let def = SETTINGS.iter().find(|d| d.target == Target::Sharpener).unwrap();
        assert_eq!(parse(def, "default"), Some(None));
        assert_eq!(def.target.layer_default(), Some("rcas"));
        assert_eq!(parse(def, "rcas"), Some(Some(0)));
        assert_eq!(parse(def, "cas"), Some(Some(1)));
        assert_eq!(parse(def, "NIS"), Some(Some(2)));
        assert_eq!(parse(def, "2"), Some(Some(2)));
        assert_eq!(parse(def, "3"), None);
    }

    #[test]
    fn saved_fps_choices_and_environment_use_the_same_rate() {
        let def = SETTINGS.iter().find(|s| s.key == "frame_rate").unwrap();
        let mut opt = Opt { def, wanted: None, running: None, queued: None, title: Some(30.0), env: None };
        assert_eq!(def.choices.len(), 15);
        for fps in (20..=60).step_by(5).chain([120, 144, 165, 180, 200, 240]) {
            opt.running = parse(def, &fps.to_string()).unwrap();
            assert_eq!(opt.written(), Some(f64::from(fps)));
        }
        opt.running = parse(def, "45").unwrap();
        opt.env = Some(("40".into(), 40.0));
        assert_eq!(opt.written(), Some(40.0));
        opt.env = None;
        assert_eq!(opt.written(), Some(45.0));
        opt.running = parse(def, "default").unwrap();
        assert_eq!(opt.written(), None);
    }

    #[test]
    fn the_hud_is_kept_out_of_generated_frames_unless_switched_off() {
        let def = SETTINGS.iter().find(|s| s.key == "hud_outside_generation").unwrap();
        assert_eq!((def.target, def.when, def.env), (Target::InterfaceApart, When::Now, Some("LARP_XESS_FG_UI")));
        assert_eq!(def.target.layer_default(), Some("on"));
        assert_eq!(def.choices.iter().map(|c| (c.text, c.value)).collect::<Vec<_>>(), [("off", 0.0), ("on", 1.0)]);
        // One of the layer's own: nothing of the title's settings block is touched for it.
        assert!(!def.target.in_block());
    }

    #[test]
    fn frame_generation_offers_the_experimental_6x() {
        let def = SETTINGS.iter().find(|s| s.key == "frame_generation").unwrap();
        let texts: Vec<&str> = def.choices.iter().map(|c| c.text).collect();
        assert_eq!(texts, ["off", "2x", "3x", "4x", "6x"]);
        // 6x is five generated frames to each of the title's.
        assert_eq!(def.choices[4].value, 5.0);
        assert_eq!(parse(def, "6x"), Some(Some(4)));
        assert_eq!(parse(def, "4x"), Some(Some(3)));
    }

    #[test]
    fn upscaler_reset_can_be_deferred_without_disabling_live_frame_generation() {
        assert_eq!(upscaler_when(true, false), When::Reset);
        assert!(matches!(upscaler_when(true, true), When::Start(_)));
        assert!(matches!(upscaler_when(false, false), When::Start(_)));
        assert!(matches!(upscaler_when(false, true), When::Start(_)));
        let def = SETTINGS.iter().find(|s| s.key == "frame_generation").unwrap();
        let opt = Opt { def, wanted: None, running: None, queued: None, title: None, env: None };
        assert_eq!(opt.when(true), When::Now);
    }

    #[test]
    fn the_output_settles_once_and_a_fallback_holds_at_later_applies() {
        let (width_at, height_at) = SETTINGS
            .iter()
            .find_map(|d| match d.target {
                Target::OutputSize {
                    width_at,
                    height_at,
                } => Some((width_at, height_at)),
                _ => None,
            })
            .unwrap();
        let mut block = vec![0u8; BLOCK_SIZE];
        let b = block.as_mut_ptr();
        let size = |b: *mut u8| unsafe {
            (
                read(b, width_at, Kind::U32) as u32,
                read(b, height_at, Kind::U32) as u32,
            )
        };
        let put = |b: *mut u8, (w, h): (u32, u32)| unsafe {
            write(b, width_at, Kind::U32, f64::from(w));
            write(b, height_at, Kind::U32, f64::from(h));
        };

        // 16:10 asked for, the patches declined: 2560x1440, and still at a
        // later apply that puts the environment's 2560x1600 back.
        let mut run = RunOutput {
            size: (0, 0),
            fell_back: false,
        };
        put(b, (2560, 1600));
        unsafe { settle_output(b, (width_at, height_at), true, &mut run, || false) };
        assert_eq!(
            (run.size, run.fell_back, size(b)),
            ((2560, 1440), true, (2560, 1440))
        );
        put(b, (2560, 1600));
        unsafe {
            settle_output(b, (width_at, height_at), false, &mut run, || {
                panic!("asked once")
            })
        };
        assert_eq!((run.size, size(b)), ((2560, 1440), (2560, 1440)));

        // The patches in: 16:10 stays.
        let mut run = RunOutput {
            size: (0, 0),
            fell_back: false,
        };
        put(b, (2560, 1600));
        unsafe { settle_output(b, (width_at, height_at), true, &mut run, || true) };
        assert_eq!(
            (run.size, run.fell_back, size(b)),
            ((2560, 1600), false, (2560, 1600))
        );

        // A listed size: the patches are not asked about.
        let mut run = RunOutput {
            size: (0, 0),
            fell_back: false,
        };
        put(b, (1920, 1080));
        unsafe {
            settle_output(b, (width_at, height_at), true, &mut run, || {
                panic!("not asked")
            })
        };
        assert_eq!(
            (run.size, run.fell_back, size(b)),
            ((1920, 1080), false, (1920, 1080))
        );
    }

    #[test]
    fn an_unlisted_size_without_the_patches_falls_back_to_the_listed_one_inside() {
        assert_eq!(listed_within(2560, 1600), (2560, 1440));
        assert_eq!(listed_within(3840, 2400), (3840, 2160));
        assert_eq!(listed_within(1920, 1200), (1920, 1080));
        assert_eq!(listed_within(1680, 1050), (1664, 936));
        assert_eq!(listed_within(1280, 800), (1280, 720));
        assert_eq!(listed_within(800, 600), (1280, 720));
    }

    #[test]
    fn hdr_refresh_waits_for_transient_hdr_off() {
        assert_eq!(hdr_startup(false, false), HdrStartup::Unavailable);
        assert_eq!(hdr_startup(true, false), HdrStartup::Wait);
        assert_eq!(hdr_startup(true, true), HdrStartup::Ready);
    }

    #[test]
    fn hdr_refresh_is_enabled_unless_explicitly_disabled() {
        for value in ["0", " off ", "FaLsE", "NO"] {
            assert!(!parse_hdr_refresh(value), "{value:?}");
        }
        for value in ["", "1", "on", "true", "yes", "invalid"] {
            assert!(parse_hdr_refresh(value), "{value:?}");
        }
    }

    #[test]
    fn hdr_refresh_does_not_replace_the_title_default() {
        for step in [STEP_GIVEN, STEP_BACK] {
            assert_eq!(hdr_title_level(51.0, step, 50), 50.0);
            assert_eq!(hdr_title_level(99.0, step, 100), 100.0);
            assert_eq!(hdr_title_level(55.0, step, 50), 55.0);
        }
        assert_eq!(hdr_title_level(51.0, STEP_DONE, 50), 51.0);
    }

    #[test]
    fn hdr_refresh_preserves_changes_and_recovers_when_apply_is_missing() {
        assert_eq!(keep_hdr_step(50, 50), Some(51));
        assert_eq!(keep_hdr_step(51, 50), Some(51));
        assert_eq!(keep_hdr_step(55, 50), None);
        assert_eq!(keep_hdr_step(100, 100), Some(99));
        assert_eq!(pending_hdr_step(STEP_GIVEN, 50, 50), PendingHdrStep::NotApplied(50));
        assert_eq!(pending_hdr_step(STEP_GIVEN, 51, 50), PendingHdrStep::Applied);
        assert_eq!(pending_hdr_step(STEP_GIVEN, 55, 50), PendingHdrStep::Changed(55));
        assert_eq!(pending_hdr_step(STEP_BACK, 51, 50), PendingHdrStep::Restore(50));
        assert_eq!(pending_hdr_step(STEP_BACK, 55, 50), PendingHdrStep::Changed(55));
        assert_eq!(pending_hdr_step(STEP_BACK, 99, 100), PendingHdrStep::Restore(100));
        assert_eq!(black_level_at(), Some(0x488));
    }

    #[test]
    fn hdr_paper_white_setting_reaches_the_hud_at_once() {
        let def = SETTINGS.iter().find(|d| d.target == Target::HdrPaperWhite).unwrap();
        assert!(file::default_text().contains("hdr_paper_white = default\n"));
        assert_eq!(parse(def, "190"), None);
        // A variable of the host's own would win over the setting.
        larp_gpu::hdr::ask_paper_white(None);
        if larp_gpu::hdr::paper_white() != 150.0 {
            return;
        }
        for (text, nits) in [("203", 203.0), ("80", 80.0), ("default", 150.0)] {
            let pick = parse(def, text).unwrap();
            ours(def.target, pick.map(|i| def.choices[i].value));
            assert_eq!(larp_gpu::hdr::paper_white(), nits, "{text}");
        }
    }

    #[test]
    fn hdr_picture_settings_say_they_wait_for_hdr10() {
        if larp_gpu::hdr::hdr_active() {
            return;
        }
        for key in ["hdr_peak_brightness", "hdr_black_level", "hdr_brightness", "hdr_paper_white"] {
            let def = SETTINGS.iter().find(|d| d.key == key).unwrap();
            assert_eq!(ours_status(def), "No effect while HDR10 is inactive.", "{key}");
            assert!(file::default_text().contains(&format!("{key} = default\n")), "{key}");
        }
    }

    #[test]
    fn first_person_fov_has_a_native_default_and_whole_degree_choices() {
        let def = SETTINGS.iter().find(|s| s.key == "first_person_fov").unwrap();
        assert_eq!(def.target, Target::FirstPersonFov);
        assert!(!def.target.in_block());
        assert_eq!(def.when, When::Now);
        assert_eq!(parse(def, "default"), Some(None));
        assert!(file::default_text().contains("first_person_fov = default\n"));
        assert_eq!(file::values(def), "default, 70 to 120");
        for (i, value) in (70..=120).enumerate() {
            assert_eq!(parse(def, &value.to_string()), Some(Some(i)));
            assert_eq!(def.choices[i].value, f64::from(value));
        }
        assert_eq!(parse(def, "90.0"), parse(def, "90"));
        for invalid in ["", "0", "69", "121", "90.5", "NaN", "inf"] {
            assert_eq!(parse(def, invalid), None);
        }
    }

    #[test]
    fn first_person_fov_reaches_the_camera_and_reads_in_degrees() {
        let def = SETTINGS.iter().find(|s| s.key == "first_person_fov").unwrap();
        let i = parse(def, "91").unwrap().unwrap();
        ours(def.target, Some(def.choices[i].value));
        assert_eq!(first_person_fov(), Some(91.0));
        ours(def.target, None);
        assert_eq!(first_person_fov(), None);
        let opt = Opt { def, wanted: None, running: None, queued: None, title: None, env: None };
        assert_eq!(opt.text(None), "Game default");
        assert_eq!(opt.text(Some(i)), "91 deg");
    }

    #[test]
    fn frame_warp_reach_is_kept_in_the_file_and_given_to_the_warp() {
        let def = SETTINGS.iter().find(|d| d.target == Target::FrameWarpReach).unwrap();
        assert!(!file::default_text().contains("frame_warp_reach"));
        assert_eq!(parse(def, "3.0"), Some(Some(4)));
        assert_eq!(parse(def, "default"), Some(None));
        assert_eq!(parse(def, "2.0"), None);
    }

    #[test]
    fn stick_responses_default_to_the_plain_stick() {
        for key in ["left_stick_sensitivity", "left_stick_curve", "right_stick_sensitivity", "right_stick_curve"] {
            let def = SETTINGS.iter().find(|d| d.key == key).unwrap();
            assert!(file::default_text().contains(&format!("{key} = default\n")), "{key}");
            assert_eq!(parse(def, "default"), Some(None), "{key}");
            assert_eq!(env(def), None, "{key}");
        }
    }

    #[test]
    fn neural_rendering_goes_to_the_layer_and_back_off() {
        ours(Target::NeuralRendering, Some(1.0));
        assert!(larp_gpu::nr::asked());
        ours(Target::NeuralRendering, None);
        assert!(!larp_gpu::nr::asked());
        let def = SETTINGS.iter().find(|d| d.target == Target::NeuralRendering).unwrap();
        assert_eq!(ours_status(def), "");
    }

    #[test]
    fn ray_reconstruction_changes_live_and_saves_from_picture_menu() {
        let def = SETTINGS.iter().find(|setting| setting.target == Target::RayReconstruction).unwrap();
        let path = std::env::temp_dir().join(format!("larp-rr-menu-{}.ini", std::process::id()));
        let contents = "[picture]\nray_reconstruction = off\n";
        let off = parse(def, "off").unwrap();
        let on = parse(def, "on").unwrap();
        *state() = Some(State {
            path: path.clone(),
            file: file::File::parse(contents),
            writable: true,
            opts: vec![Opt { def, wanted: off, running: off, queued: None, title: None, env: None }],
            menu: menu::Menu::default(),
            manager: None,
            live: false,
            applied: false,
        });
        ours(def.target, Some(0.0));

        let press = |action| {
            assert!(input(action, true));
            input(0, false);
        };
        // The redesigned F10 steps the row with confirm and commits the pending step
        // when the tab is left (as upstream vodka's menu).
        press(TOGGLE);
        press(CONFIRM);
        press(NEXT_PAGE);
        assert!(larp_gpu::rr::asked());
        assert_eq!(state().as_ref().unwrap().opts[0].running, on);
        assert!(std::fs::read_to_string(&path).unwrap().contains("ray_reconstruction = on"));

        press(PREV_PAGE);
        press(CONFIRM);
        press(NEXT_PAGE);
        assert!(!larp_gpu::rr::asked());
        assert_eq!(state().as_ref().unwrap().opts[0].running, off);
        assert!(std::fs::read_to_string(&path).unwrap().contains("ray_reconstruction = off"));

        press(TOGGLE);
        *state() = None;
        larp_gpu::rr::ask(None);
        std::fs::remove_file(path).unwrap();
    }
}
