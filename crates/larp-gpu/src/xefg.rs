//! Intel XeSS frame generation (`LARP_XESS_FG=<2..6>`, the multiplier: 2x to 4x, or experimental 6x, within what the card offers) from
//! Intel's `libxess_fg.dll` and `libxell.dll` in `LARP_XESS_PATH`. Unlike [`crate::dlssfg`], whose own pacer shows
//! the frames it generates, XeSS FG is a swap chain: Intel's proxy is made in place of ours ([`swap_chain`]) and
//! generates and paces the frames itself at each present. It needs Intel's latency library (XeLL) beside it, whose
//! markers carry each frame's present id.
//!
//! Each frame's inputs are the ones the upscaler's dispatch gives frame generation ([`crate::dlssfg::dispatched`]:
//! our copies of its depth and motion vectors, its jitter and motion-vector scale, the camera), tagged on the list
//! that copies the frame into the back buffer ([`tag`]), with the picture before the title's interface as the
//! HUD-less picture ([`crate::hudless`]'s copy of it, or the scene's plane where the interface is a plane of its own),
//! and Intel's composition of the interface on: the interface is kept out of the generated frames and laid over them
//! as the title drew it. Where the interface is a plane of its own that plane is handed over too ([`HudPlane`]), its
//! alpha with it; without it Intel's library tells the interface from the difference of the two pictures, which it
//! cannot do well where the interface is translucent. The menu puts the interface back into the generated frames
//! ([`ask_interface_apart`]). Works with any upscaler of the layer's (FSR, XeSS, DLSS), not with the title's own (no
//! dispatch of ours gives the inputs).
//!
//! Ported from MrEikka/jaxe (GPL-3.0, as larp), `crates/jaxe-gpu/src/xefg.rs`. While its swap chain presents,
//! FSR/DLSS frame generation ([`crate::dlssfg`]) and AMD's swap chain ([`crate::fsrfg`]) stay off: one generator.
//! Another generator chosen in the menu, or Off, takes it down ([`destroy`]) and `crate::host` makes the window's
//! swap chain anew.
//!
//! Off Intel cards Intel's library generates one frame (2x) at most. For the known `libxess_fg.dll` 1.3.1.78 (XeSS
//! SDK 3.0.1 / 3.0.2), that cap is lifted in memory before its context is made ([`crate::xeunlock`]), up to three
//! (4x), and its present thread is made to give each generated frame a time slot of its own ([`crate::xepacing`]).
//! Both from HJY-hajiyang/VDL-FSR (GPL-3.0), after OptiScaler / AMD-NR's XeFGUnlock and XeFGPacing. The multiplier
//! then follows F10's frame generation count in game (2x, 3x, 4x, 6x or Off), within the most the library takes.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_STATES, ID3D12CommandQueue, ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_DESC1, IDXGIFactory2, IDXGISwapChain3, IDXGISwapChain4};
use windows::core::{GUID, Interface};

use crate::dlssfg::{View, XefgInputs};

type Handle = *mut c_void;
type LogFn = unsafe extern "C" fn(*const c_char, u32, *mut c_void);

const SUCCESS: i32 = 0;
// xefg_swapchain.h, xefg_swapchain_d3d12.h, xell.h (XeSS SDK 3.0).
const INIT_INVERTED_DEPTH: u32 = 1 << 0;
const INIT_HIGH_RES_MV: u32 = 1 << 2;
const INIT_JITTERED_MV: u32 = 1 << 4;
const RES_HUDLESS_COLOR: u32 = 0;
const RES_DEPTH: u32 = 1;
const RES_MOTION_VECTOR: u32 = 2;
const RES_UI: u32 = 3;
const RV_ONLY_NOW: u32 = 1;
/// `XEFG_SWAPCHAIN_UI_MODE_AUTO`: how the interface is laid over follows what each frame is tagged with.
const UI_MODE_AUTO: u32 = 0;
/// `XEFG_SWAPCHAIN_UI_COMPOSITION_STATE_DISABLED` and `_ENABLED`. Off by default in the SDK 3.0 library, and then the
/// mode above "has no effect": the interface is generated with the picture, and warps with what moves behind it.
const UI_COMPOSITION: [u32; 2] = [0, 1];
const LOG_WARNING: u32 = 2;
const XELL_SIMULATION_START: u32 = 0;
const XELL_SIMULATION_END: u32 = 1;
const XELL_RENDERSUBMIT_START: u32 = 2;
const XELL_RENDERSUBMIT_END: u32 = 3;
const XELL_PRESENT_START: u32 = 4;
const XELL_PRESENT_END: u32 = 5;

#[repr(C)]
struct InitParams {
    application_swap_chain: *mut c_void,
    init_flags: u32,
    max_interpolated_frames: u32,
    creation_node_mask: u32,
    visible_node_mask: u32,
    temp_buffer_heap: *mut c_void,
    buffer_heap_offset: u64,
    temp_texture_heap: *mut c_void,
    texture_heap_offset: u64,
    pipeline_library: *mut c_void,
    ui_mode: u32,
}

#[repr(C)]
struct ResourceData {
    kind: u32,
    validity: u32,
    base: [u32; 2],
    size: [u32; 2],
    resource: *mut c_void,
    incoming_state: i32,
}

#[repr(C)]
struct FrameConstants {
    view: [f32; 16],
    projection: [f32; 16],
    jitter: [f32; 2],
    motion_scale: [f32; 2],
    reset_history: u32,
    frame_render_time: f32,
}

#[repr(C)]
#[derive(Default)]
struct PresentStatus {
    frames_presented: u32,
    frame_gen_result: i32,
    is_frame_gen_enabled: u32,
}

#[repr(C)]
#[derive(Default)]
struct Properties {
    required_descriptor_count: u32,
    temp_buffer_heap_size: u64,
    temp_texture_heap_size: u64,
    constant_buffer_size: u64,
    max_supported_interpolations: u32,
}

#[repr(C)]
#[derive(Default)]
struct Version {
    major: u16,
    minor: u16,
    patch: u16,
    reserved: u16,
}

#[repr(C)]
struct SleepParams {
    minimum_interval_us: u32,
    bits: u32,
}

const _: () = {
    assert!(size_of::<InitParams>() == 72);
    assert!(size_of::<ResourceData>() == 40);
    assert!(size_of::<FrameConstants>() == 152);
    assert!(size_of::<Properties>() == 40);
};

struct Api {
    create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    set_logging: unsafe extern "C" fn(Handle, u32, LogFn, *mut c_void) -> i32,
    set_latency: unsafe extern "C" fn(Handle, Handle) -> i32,
    init_from_desc: unsafe extern "C" fn(Handle, HWND, *const DXGI_SWAP_CHAIN_DESC1, *const c_void, *mut c_void, *mut c_void, *const InitParams) -> i32,
    swap_chain_ptr: unsafe extern "C" fn(Handle, *const GUID, *mut *mut c_void) -> i32,
    properties: unsafe extern "C" fn(Handle, *mut Properties) -> i32,
    set_interpolated: unsafe extern "C" fn(Handle, u32) -> i32,
    set_enabled: unsafe extern "C" fn(Handle, u32) -> i32,
    tag_resource: unsafe extern "C" fn(Handle, *mut c_void, u32, *const ResourceData) -> i32,
    tag_constants: unsafe extern "C" fn(Handle, u32, *const FrameConstants) -> i32,
    set_present_id: unsafe extern "C" fn(Handle, u32) -> i32,
    last_status: unsafe extern "C" fn(Handle, *mut PresentStatus) -> i32,
    xell_create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    xell_sleep_mode: unsafe extern "C" fn(Handle, *const SleepParams) -> i32,
    xell_sleep: unsafe extern "C" fn(Handle, u32) -> i32,
    xell_marker: unsafe extern "C" fn(Handle, u32, u32) -> i32,
    /// Not in the libraries before XeSS SDK 3.0, where the mode alone turns the composition on.
    set_ui_composition: Option<unsafe extern "C" fn(Handle, u32) -> i32>,
    destroy: unsafe extern "C" fn(Handle) -> i32,
    xell_destroy: unsafe extern "C" fn(Handle) -> i32,
}

/// The most multiplier XeSS is asked for: the experimental 6x (five generated frames, [`crate::xeunlock`]).
const MOST_MULTIPLIER: u32 = 6;

static API: OnceLock<Result<Api, String>> = OnceLock::new();
static VERSION: OnceLock<String> = OnceLock::new();

/// The multiplier asked for now (2 to 6; 0: off, or another generator): the settings' (`frame_generator = xess` and a
/// count, at the start or from the F10 menu at any time), or `LARP_XESS_FG`, which the launcher sets, until the menu's
/// generator or count first changes.
fn asked() -> u32 {
    static VARIABLE: OnceLock<Option<u32>> = OnceLock::new();
    let variable = *VARIABLE.get_or_init(|| multiplier_named(std::env::var("LARP_XESS_FG").ok().as_deref()));
    asked_of(variable, menu_took_over(), crate::dlssfg::asked_xess_multiplier())
}

/// `LARP_XESS_FG`'s multiplier (`4` or `4x`); 0 for anything but 2 to 6; none where it is not set.
fn multiplier_named(variable: Option<&str>) -> Option<u32> {
    let named = variable?.trim();
    if named.is_empty() {
        return None;
    }
    Some(named.trim_end_matches(['x', 'X']).parse().ok().filter(|n| (2..=MOST_MULTIPLIER).contains(n)).unwrap_or(0))
}

/// [`asked`], of the variable's multiplier, whether the menu has taken over from it, and the settings' own.
fn asked_of(variable: Option<u32>, took_over: bool, settings: u32) -> u32 {
    variable.filter(|_| !took_over).unwrap_or(settings)
}

/// The settings' generator and count ([`crate::dlssfg::menu`]) when the first swap chain was made: until one of them
/// changes, a run given `LARP_XESS_FG` generates by it, whatever they say.
static MENU_AT_START: OnceLock<(u32, u32)> = OnceLock::new();

fn menu_took_over() -> bool {
    static TOOK_OVER: AtomicBool = AtomicBool::new(false);
    if TOOK_OVER.load(Relaxed) {
        return true;
    }
    let changed = MENU_AT_START.get().is_some_and(|start| *start != crate::dlssfg::menu());
    if changed {
        TOOK_OVER.store(true, Relaxed);
    }
    changed
}

/// `LARP_XESS_FG_FORCE=1`: a test, the multiplier asked for is asked of Intel's swap chain even past the most its
/// library says the card has (2x off Intel Arc).
fn force_asked() -> bool {
    static FORCE: OnceLock<bool> = OnceLock::new();
    *FORCE.get_or_init(|| {
        std::env::var("LARP_XESS_FG_FORCE")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
    })
}

/// Whether the interface is kept out of the generated frames ([`ask_interface_apart`]).
static INTERFACE_APART: AtomicBool = AtomicBool::new(true);

/// The menu's choice (F10, or `LARP_XESS_FG_UI`), taken by the next frame: the interface kept out of the generated
/// frames and laid over them as the title drew it (`true`, the default), or generated with the picture, Intel's
/// default (it moves as smoothly as the world, but warps with what moves behind it).
pub fn ask_interface_apart(apart: bool) {
    INTERFACE_APART.store(apart, Relaxed);
}

/// Whether the interface is to be kept out of the generated frames.
pub(crate) fn interface_apart() -> bool {
    INTERFACE_APART.load(Relaxed)
}

/// How Intel's library lays the interface over (`xefg_swapchain_ui_mode_t`), given once, as the swap chain is made.
/// `LARP_XESS_FG_UI_MODE` (0 to 5): a test.
fn ui_mode() -> u32 {
    std::env::var("LARP_XESS_FG_UI_MODE")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .filter(|mode| *mode <= 5)
        .unwrap_or(UI_MODE_AUTO)
}

/// XeSS frame generation is asked for now (the upscaler dispatch then gathers its inputs).
pub(crate) fn on() -> bool {
    asked() > 0
}

/// XeSS frame generation is asked for and Intel's libraries load: the window's swap chain is to be Intel's
/// (`crate::host`). The first ask, as the first swap chain is made, is what the menu's changes are told from.
pub(crate) fn wanted() -> bool {
    MENU_AT_START.get_or_init(crate::dlssfg::menu);
    on() && api().is_some()
}

/// Intel's swap chain goes: another generator was chosen in the menu, or none. Called once the layer holds no
/// reference of its own to the swap chain and every list tagged for it has run; the library's present thread ends
/// with it, and XeLL's context goes after it, as Intel's guide asks.
pub(crate) fn destroy() {
    let taken = held().take();
    PRESENTS.store(false, Release);
    SHOWN_EACH.store(0, Relaxed);
    CAPPED_TO.store(0, Relaxed);
    let Some(r) = taken else { return };
    let Some(api) = api() else { return };
    let (fg, xell) = undo(api, r.fg, r.xell);
    if fg == SUCCESS && xell == SUCCESS {
        tracing::info!("XeSS frame generation: Intel's swap chain is gone");
    } else {
        tracing::warn!(fg, xell, "XeSS frame generation: Intel's contexts were not both destroyed");
    }
}

/// Destroys the contexts of a swap chain that is done with (or was not made whole), in the order Intel's guide asks.
/// A frame generation context that is refused still uses XeLL's, which is then left alone.
fn undo(api: &Api, fg: Handle, xell: Handle) -> (i32, i32) {
    // SAFETY: contexts of the library's, used by nothing after this.
    let gone = if fg.is_null() { SUCCESS } else { unsafe { (api.destroy)(fg) } };
    if gone < SUCCESS {
        return (gone, gone);
    }
    // What the pacing knows is of the present thread and the context that just went.
    crate::xepacing::forget();
    (gone, if xell.is_null() { SUCCESS } else { unsafe { (api.xell_destroy)(xell) } })
}

/// Intel's swap chain presents now. Read without [`RUNNING`]'s lock: the presenting thread holds it through XeLL's
/// wait ([`sleep`]), and other threads ask this each frame.
pub(crate) fn presents() -> bool {
    PRESENTS.load(Acquire)
}

static PRESENTS: AtomicBool = AtomicBool::new(false);
/// The interpolated frames Intel's library was unlocked for ([`crate::xeunlock`]; 0: its own cap).
static UNLOCKED: AtomicU32 = AtomicU32::new(0);

/// The frames shown to each of the title's while XeSS FG generates now (0: not generating).
static SHOWN_EACH: AtomicU32 = AtomicU32::new(0);
/// If the user asked for a higher multiplier than Intel's library takes on this GPU
/// (3x/4x on NVIDIA/AMD with a `libxess_fg` the unlock does not know, where Intel caps it
/// at 2x), stores the capped multiplier (`> 0`) so the overlay and logs can explain why.
static CAPPED_TO: AtomicU32 = AtomicU32::new(0);
static GENERATED: AtomicU64 = AtomicU64::new(0);

/// The frames shown to each of the title's while it generates (0: it does not).
pub(crate) fn shown_each() -> u32 {
    SHOWN_EACH.load(Relaxed)
}

/// For the overlay: XeSS FG's version and the multiplier while it generates.
pub(crate) fn status() -> Option<(String, u32)> {
    let each = shown_each();
    (each > 1).then(|| (VERSION.get().cloned().unwrap_or_default(), each))
}

/// If XeSS FG was clamped below the requested multiplier (Intel caps non-Intel
/// GPUs at 2x, unless its library was unlocked), returns `(requested, active)`.
pub(crate) fn capped() -> Option<(u32, u32)> {
    let cap = CAPPED_TO.load(Relaxed);
    let wanted = asked();
    (cap > 0 && wanted > cap).then_some((wanted, cap))
}

fn resolve_xess_dir() -> Result<std::path::PathBuf, String> {
    let exe = std::env::current_exe().ok();
    resolve_xess_dir_from(std::env::var("LARP_XESS_PATH").ok().as_deref(), exe.as_deref().and_then(std::path::Path::parent))
}

/// Both of Intel's libraries are in `dir`.
fn has_xess_files(dir: &std::path::Path) -> bool {
    dir.join("libxess_fg.dll").is_file() && dir.join("libxell.dll").is_file()
}

/// The XeSS folder: the one `env` (`LARP_XESS_PATH`) names, taken as given,
/// else `xess\` or the program's own folder when the libraries are there.
fn resolve_xess_dir_from(env: Option<&str>, exe_dir: Option<&std::path::Path>) -> Result<std::path::PathBuf, String> {
    if let Some(trimmed) = env.map(str::trim)
        && !trimmed.is_empty()
    {
        return Ok(std::path::PathBuf::from(trimmed));
    }
    if let Some(parent) = exe_dir {
        for candidate in [parent.join("xess"), parent.to_path_buf()] {
            if has_xess_files(&candidate) {
                return Ok(candidate);
            }
        }
    }
    Err("LARP_XESS_PATH unset (and libxess_fg.dll/libxell.dll not found beside exe or in xess\\)".to_owned())
}

/// The folder resolves and both libraries are in it. A set `LARP_XESS_PATH`
/// alone proves nothing: the launcher always sets it.
fn files_present_from(env: Option<&str>, exe_dir: Option<&std::path::Path>) -> bool {
    resolve_xess_dir_from(env, exe_dir).is_ok_and(|dir| has_xess_files(&dir))
}

fn load() -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
    let dir = resolve_xess_dir()?;
    let dir = dir.to_string_lossy();
    let open = |name: &str| -> Result<_, String> {
        let path = format!(r"{}\{name}", dir.trim_end_matches(['\\', '/']));
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: a terminated path.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if module.is_null() { Err(format!("no {path}")) } else { Ok(module) }
    };
    let xell = open("libxell.dll")?;
    let fg = open("libxess_fg.dll")?;
    // Before any context is made: up to the experimental 6x whenever XeSS is asked for, so F10 can switch 2x, 3x,
    // 4x and 6x in game. Only the known build is patched; any other keeps Intel's cap.
    if crate::xeunlock::enabled() {
        const MOST: u32 = MOST_MULTIPLIER - 1;
        match crate::xeunlock::apply(fg, MOST) {
            Ok(build) => {
                UNLOCKED.store(MOST, Relaxed);
                tracing::info!(%build, most = MOST + 1, "XeSS frame generation: unlocked for more than one generated frame");
                // The library paces only one generated frame itself: above 2x the rest would come in a clump.
                crate::xepacing::install(fg);
            }
            Err(why) => tracing::warn!(%why, "XeSS frame generation: not unlocked past Intel's cap"),
        }
    }
    let find = |m, name: &CStr| -> Result<usize, String> {
        // SAFETY: a loaded module and a terminated name.
        unsafe { GetProcAddress(m, name.as_ptr().cast()) }.map(|f| f as usize).ok_or_else(|| format!("no {}", name.to_string_lossy()))
    };
    macro_rules! f {
        ($m:expr, $n:literal) => {
            // SAFETY: the SDK's export of the field's signature.
            unsafe { std::mem::transmute::<usize, _>(find($m, $n)?) }
        };
    }
    let mut v = Version::default();
    let get_version: unsafe extern "C" fn(*mut Version) -> i32 = f!(fg, c"xefgSwapChainGetVersion");
    // SAFETY: room for the answer.
    if unsafe { get_version(&mut v) } == SUCCESS {
        let _ = VERSION.set(format!("{}.{}.{}", v.major, v.minor, v.patch));
    }
    Ok(Api {
        create: f!(fg, c"xefgSwapChainD3D12CreateContext"),
        set_logging: f!(fg, c"xefgSwapChainSetLoggingCallback"),
        set_latency: f!(fg, c"xefgSwapChainSetLatencyReduction"),
        init_from_desc: f!(fg, c"xefgSwapChainD3D12InitFromSwapChainDesc"),
        swap_chain_ptr: f!(fg, c"xefgSwapChainD3D12GetSwapChainPtr"),
        properties: f!(fg, c"xefgSwapChainGetProperties"),
        set_interpolated: f!(fg, c"xefgSwapChainSetNumInterpolatedFrames"),
        set_enabled: f!(fg, c"xefgSwapChainSetEnabled"),
        tag_resource: f!(fg, c"xefgSwapChainD3D12TagFrameResource"),
        tag_constants: f!(fg, c"xefgSwapChainTagFrameConstants"),
        set_present_id: f!(fg, c"xefgSwapChainSetPresentId"),
        last_status: f!(fg, c"xefgSwapChainGetLastPresentStatus"),
        xell_create: f!(xell, c"xellD3D12CreateContext"),
        xell_sleep_mode: f!(xell, c"xellSetSleepMode"),
        xell_sleep: f!(xell, c"xellSleep"),
        xell_marker: f!(xell, c"xellAddMarkerData"),
        set_ui_composition: find(fg, c"xefgSwapChainSetUiCompositionState")
            .ok()
            // SAFETY: the SDK's export of the field's signature.
            .map(|f| unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(Handle, u32) -> i32>(f) }),
        destroy: f!(fg, c"xefgSwapChainDestroy"),
        xell_destroy: f!(xell, c"xellDestroyContext"),
    })
}

fn api() -> Option<&'static Api> {
    match API.get_or_init(load) {
        Ok(api) => Some(api),
        Err(why) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(why, "XeSS frame generation: not loaded; frames are presented as they are");
            }
            None
        }
    }
}

unsafe extern "C" fn log(message: *const c_char, level: u32, _: *mut c_void) {
    if message.is_null() {
        return;
    }
    // SAFETY: the SDK passes a terminated message for the call.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    if level >= 3 {
        tracing::warn!(%text, "XeSS frame generation");
    } else {
        tracing::info!(%text, "XeSS frame generation");
    }
}

/// The running context: XeSS FG's and XeLL's, the present id both carry, the flags it was made with.
struct Running {
    fg: Handle,
    xell: Handle,
    /// The title's queue, which the swap chain was made on.
    queue: ID3D12CommandQueue,
    id: u32,
    flags: u32,
    enabled: bool,
    tagged: bool,
    /// The multiplier last handed to Intel's swap chain (2 to 6; one it refused is not asked again).
    multiplier: u32,
    /// The most interpolated frames the library takes (its own most, or the unlocked one).
    max_interpolated: u32,
    /// The multiplier was just changed: the next tagged frame starts the history over.
    retune_reset: bool,
    /// Intel's composition of the interface as last set ([`compose`]).
    composed: bool,
    /// The frame id last given to `xellSleep`.
    slept: Option<u32>,
    /// The last tagged frame's camera, which the next one's is told to be a cut from or not.
    earlier: Option<View>,
    meter: Meter,
}

/// What a log line every 5 s says of the presents through Intel's swap chain: the times between them, the pictures
/// shown, XeLL's waits, and the frames generation paused for (no inputs, or switched off and on again).
struct Meter {
    start: std::time::Instant,
    last: Option<std::time::Instant>,
    presents: u32,
    shown: u64,
    longest_ms: f32,
    over_50: u32,
    over_100: u32,
    untagged: u32,
    /// Frames whose interface was apart from the picture, those of them it was handed over as a picture of its own
    /// for ([`HudPlane`]), and those that began the history anew at a camera cut the title did not mark.
    bare: u32,
    planes: u32,
    cuts: u32,
    pauses: u32,
    sleep_ms: f64,
    sleep_longest_ms: f32,
}

impl Meter {
    fn new() -> Meter {
        Meter {
            start: std::time::Instant::now(),
            last: None,
            presents: 0,
            shown: 0,
            longest_ms: 0.0,
            over_50: 0,
            over_100: 0,
            untagged: 0,
            bare: 0,
            planes: 0,
            cuts: 0,
            pauses: 0,
            sleep_ms: 0.0,
            sleep_longest_ms: 0.0,
        }
    }

    fn presented(&mut self, shown: u32) {
        let now = std::time::Instant::now();
        if let Some(last) = self.last {
            let ms = now.duration_since(last).as_secs_f32() * 1000.0;
            self.longest_ms = self.longest_ms.max(ms);
            self.over_50 += u32::from(ms > 50.0);
            self.over_100 += u32::from(ms > 100.0);
        }
        self.last = Some(now);
        self.presents += 1;
        self.shown += u64::from(shown.max(1));
        let secs = now.duration_since(self.start).as_secs_f64();
        if secs >= 5.0 {
            tracing::info!(
                "XeSS frame generation: {:.1} presents a second, {:.1} pictures shown; between presents longest {:.1} ms, {} over 50 ms, {} over 100 ms; {} without inputs, {} paused, {} with the interface apart ({} as the title's own plane), {} camera cuts; XeLL waited {:.1} ms a present, longest {:.1}",
                f64::from(self.presents) / secs,
                self.shown as f64 / secs,
                self.longest_ms,
                self.over_50,
                self.over_100,
                self.untagged,
                self.pauses,
                self.bare,
                self.planes,
                self.cuts,
                self.sleep_ms / f64::from(self.presents.max(1)),
                self.sleep_longest_ms,
            );
            let last = self.last;
            *self = Meter::new();
            self.last = last;
        }
    }
}

// SAFETY: used under the presenter's lock, one thread at a time.
unsafe impl Send for Running {}

static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

fn held() -> std::sync::MutexGuard<'static, Option<Running>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Intel's proxy swap chain for `hwnd` in place of a plain one, when XeSS FG is asked for; `None` (asked for or
/// not) leaves the plain one to the caller. Depth inverted, motion vectors at render size without jitter: the
/// title's; a frame of another kind is presented without generation.
pub(crate) fn swap_chain(
    factory: &IDXGIFactory2,
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> Option<IDXGISwapChain3> {
    // Read once: the menu may change it meanwhile.
    let asked = asked();
    if asked < 2 {
        return None;
    }
    let api = api()?;
    let mut xell = null_mut();
    // SAFETY: the host device and room for the handle.
    if unsafe { (api.xell_create)(device.as_raw(), &mut xell) } != SUCCESS || xell.is_null() {
        tracing::warn!("XeSS frame generation: XeLL could not be made; presenting without it");
        return None;
    }
    // SAFETY: a made XeLL context. Latency reduction on (`bLowLatencyMode`, bit 0): Intel's swap chain generates
    // nothing while it is off ("Frame generation will be disabled if XeLL is not initialized and enabled",
    // xess_fg_developer_guide); each frame id is first given to `xellSleep` ([`sleep`]).
    unsafe { (api.xell_sleep_mode)(xell, &SleepParams { minimum_interval_us: 0, bits: 1 }) };
    let mut fg = null_mut();
    // SAFETY: as above.
    if unsafe { (api.create)(device.as_raw(), &mut fg) } != SUCCESS || fg.is_null() {
        tracing::warn!("XeSS frame generation: not supported on this device; presenting without it");
        undo(api, null_mut(), xell);
        return None;
    }
    let flags = INIT_INVERTED_DEPTH;
    let params = InitParams {
        application_swap_chain: null_mut(),
        init_flags: flags,
        // The most the card offers (a fixed number past it is refused: "invalid argument" off Intel cards, which
        // offer one); the multiplier asked is set below within it.
        max_interpolated_frames: u32::MAX,
        creation_node_mask: 0,
        visible_node_mask: 0,
        temp_buffer_heap: null_mut(),
        buffer_heap_offset: 0,
        temp_texture_heap: null_mut(),
        texture_heap_offset: 0,
        pipeline_library: null_mut(),
        ui_mode: ui_mode(),
    };
    let mut chain = null_mut();
    // SAFETY: live handles; the description, factory and queue outlive the call.
    let code = unsafe {
        (api.set_logging)(fg, LOG_WARNING, log, null_mut());
        (api.set_latency)(fg, xell);
        let code = (api.init_from_desc)(fg, hwnd, desc, null(), queue.as_raw(), factory.as_raw(), &params);
        if code == SUCCESS { (api.swap_chain_ptr)(fg, &IDXGISwapChain4::IID, &mut chain) } else { code }
    };
    if code != SUCCESS || chain.is_null() {
        tracing::warn!(code, "XeSS frame generation: its swap chain could not be made; presenting without it");
        undo(api, fg, xell);
        return None;
    }
    let mut props = Properties::default();
    // SAFETY: a made context and room for the answer.
    unsafe { (api.properties)(fg, &mut props) };
    let max_interpolated = props.max_supported_interpolations.max(UNLOCKED.load(Relaxed));
    let mut interpolated = (asked - 1).min(max_interpolated.max(1));
    let most = max_interpolated.saturating_add(1);
    let actual = interpolated.saturating_add(1);
    if asked > most {
        CAPPED_TO.store(actual, Relaxed);
        tracing::warn!(
            asked,
            most,
            "XeSS frame generation: requested {}x, but this libxess_fg caps it at {}x (the unlock takes only 1.3.1.78); running at {}x",
            asked,
            most,
            actual,
        );
    } else {
        CAPPED_TO.store(0, Relaxed);
    }
    // `LARP_XESS_FG_FORCE=1` (a test): past the most Intel's library says the card has, ask its swap chain for the
    // multiplier asked anyway; where it refuses, the most it offers, as without the switch.
    let wanted = asked - 1;
    let forced = force_asked() && wanted > interpolated && {
        // SAFETY: as above.
        let code = unsafe { (api.set_interpolated)(fg, wanted) };
        if code == SUCCESS {
            tracing::warn!(
                multiplier = wanted + 1,
                most = props.max_supported_interpolations.saturating_add(1),
                "XeSS frame generation: past the card's most by LARP_XESS_FG_FORCE (a test; unsupported by Intel off \
                 Arc cards: if the picture or pacing breaks, take the switch away)"
            );
            interpolated = wanted;
            CAPPED_TO.store(0, Relaxed);
            true
        } else {
            tracing::warn!(
                code,
                multiplier = wanted + 1,
                "XeSS frame generation: Intel's library refused the multiplier LARP_XESS_FG_FORCE asked for; the most \
                 it offers is taken"
            );
            false
        }
    };
    if !forced {
        // SAFETY: as above.
        unsafe { (api.set_interpolated)(fg, interpolated) };
    }
    // SAFETY: the SDK hands out an IDXGISwapChain4 with a reference for us.
    let swap_chain: IDXGISwapChain3 = match unsafe { IDXGISwapChain4::from_raw(chain) }.cast() {
        Ok(sc) => sc,
        Err(e) => {
            tracing::warn!(error = %e, "XeSS frame generation: swap chain did not cast to IDXGISwapChain3; presenting without it");
            undo(api, fg, xell);
            return None;
        }
    };
    // The interface laid over the generated frames as the title drew it ([`UI_COMPOSITION`]).
    let composed = interface_apart();
    let interface = match set_composition(api, fg, composed) {
        Some(true) if composed => "laid over the generated frames",
        Some(true) => "generated with the picture",
        Some(false) => "as the library has it (it refused the change)",
        None => "as the library's mode has it",
    };
    tracing::info!(
        version = VERSION.get().map_or("?", String::as_str),
        asked,
        most,
        multiplier = interpolated.saturating_add(1),
        unlocked = UNLOCKED.load(Relaxed) > 1,
        interface,
        "XeSS frame generation: its swap chain presents"
    );
    *held() = Some(Running {
        fg,
        xell,
        queue: queue.clone(),
        id: 0,
        flags,
        enabled: false,
        tagged: false,
        multiplier: interpolated.saturating_add(1),
        // `LARP_XESS_FG_FORCE` may have set more than the library says it takes.
        max_interpolated: max_interpolated.max(interpolated),
        retune_reset: false,
        composed,
        slept: None,
        earlier: None,
        meter: Meter::new(),
    });
    SHOWN_EACH.store(0, Relaxed);
    PRESENTS.store(true, Release);
    Some(swap_chain)
}

fn flat(m: [[f32; 4]; 4]) -> [f32; 16] {
    let mut out = [0.0; 16];
    for (i, row) in m.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(row);
    }
    out
}

const IDENTITY: [f32; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// The title's interface alone, premultiplied by its alpha on a picture of the back buffer's size and format that is
/// transparent elsewhere ("FinalColor.RGB = UIonly.RGB + (1 - UIonly.Alpha) * HUDlessColor.RGB", xess_fg_developer_guide),
/// and the state it is in.
pub(crate) type HudPlane<'a> = (&'a ID3D12Resource, D3D12_RESOURCE_STATES);

/// The composition of the interface switched on or off: whether the library took it, none where it has no switch.
fn set_composition(api: &Api, fg: Handle, on: bool) -> Option<bool> {
    let set = api.set_ui_composition?;
    // SAFETY: a live context.
    let code = unsafe { set(fg, UI_COMPOSITION[usize::from(on)]) };
    if code != SUCCESS {
        tracing::warn!(code, on, "XeSS frame generation: the interface's place could not be changed");
    }
    Some(code == SUCCESS)
}

/// The menu's choice for the interface ([`ask_interface_apart`]) handed to Intel's swap chain when it changes. One it
/// refuses is not asked for again.
fn compose(api: &Api, r: &mut Running) {
    let apart = interface_apart();
    if apart != r.composed {
        r.composed = apart;
        if set_composition(api, r.fg, apart) == Some(true) {
            tracing::info!(apart, "XeSS frame generation: the interface's place changed in game");
        }
    }
}

/// Tags the frame about to be presented, on `list` (the one that copies it into the back buffer): its depth and
/// motion vectors, `hudless` (the picture before the title's interface where `apart`, else the picture as it is shown;
/// in `hudless_state`, `size`), the `interface` alone where it is known, and constants. Without inputs (no dispatch of the layer's upscaler this frame)
/// generation pauses; another count in the menu changes the multiplier at once.
///
/// Returns the depth and motion vector copies tagged: the caller holds them on the list until it has run. Intel's
/// swap chain records its reads of them into `list` (valid only now), and the copies' other holders (the layer's
/// slot, the title's list that wrote them) may let go of them before this list runs: a new pair is made when the
/// title's textures change size, and the title's list is reset once it has landed, while this one may still wait
/// on the card. Without this hold the card could read freed memory.
#[must_use]
pub(crate) fn tag(
    list: &ID3D12GraphicsCommandList,
    hudless: &ID3D12Resource,
    hudless_state: D3D12_RESOURCE_STATES,
    size: [u32; 2],
    apart: bool,
    interface: Option<HudPlane>,
) -> Option<[ID3D12Resource; 2]> {
    let mut running = held();
    let r = running.as_mut()?;
    tag_frame(api()?, r, list, crate::dlssfg::take_for_xefg(), (hudless, hudless_state, apart), interface, size, asked())
}

/// [`tag`] for the running context `r`, of the frame's `input` and the multiplier `asked`.
#[allow(clippy::too_many_arguments)]
fn tag_frame(
    api: &Api,
    r: &mut Running,
    list: &ID3D12GraphicsCommandList,
    input: Option<XefgInputs>,
    (hudless, hudless_state, apart): (&ID3D12Resource, D3D12_RESOURCE_STATES, bool),
    interface: Option<HudPlane>,
    size: [u32; 2],
    asked: u32,
) -> Option<[ID3D12Resource; 2]> {
    let id = r.id;
    sleep(api, r);
    // SAFETY: a live XeLL context; markers of the frame's id.
    unsafe {
        for marker in [XELL_SIMULATION_START, XELL_SIMULATION_END, XELL_RENDERSUBMIT_START] {
            (api.xell_marker)(r.xell, id, marker);
        }
    }
    r.tagged = false;
    let Some(input) = input else {
        r.meter.untagged += 1;
        set_enabled(api, r, false);
        r.earlier = None;
        return None;
    };
    // The menu's count (F10) applies at once: 2x to 6x is handed to Intel's swap chain within the most it takes. Off,
    // or another generator, pauses this frame, and the next present makes the window's swap chain anew.
    if asked == 0 {
        set_enabled(api, r, false);
        return None;
    }
    retune(api, r, asked);
    compose(api, r);
    let want = (if input.depth_inverted { INIT_INVERTED_DEPTH } else { 0 })
        | (if input.vectors_jittered { INIT_JITTERED_MV } else { 0 })
        | (if input.vectors_at_output { INIT_HIGH_RES_MV } else { 0 });
    if want != r.flags {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(made = r.flags, frame = want, "XeSS frame generation: the frame's motion vectors or depth are of another kind; presented as they are (said once)");
        }
        set_enabled(api, r, false);
        return None;
    }
    let tag = |kind: u32, res: &ID3D12Resource, size: [u32; 2], state: D3D12_RESOURCE_STATES| ResourceData {
        kind,
        validity: RV_ONLY_NOW,
        base: [0, 0],
        size,
        resource: res.as_raw(),
        incoming_state: state.0,
    };
    let rest = crate::dlssfg::XEFG_INPUT_STATE;
    // A jump of the camera the title does not mark as one: nothing is generated from across it.
    let cut = matches!((&r.earlier, &input.view), (Some(earlier), Some(view)) if view.discontinuity_from(earlier));
    r.meter.cuts += u32::from(cut && !input.reset);
    r.meter.bare += u32::from(apart && r.composed);
    r.meter.planes += u32::from(interface.is_some() && r.composed);
    let (view, projection) = input.view.map_or((IDENTITY, IDENTITY), |view| {
        let (world, clip) = view.world_and_projection();
        (flat(world), flat(clip))
    });
    r.earlier = input.view;
    let constants = FrameConstants {
        view,
        projection,
        jitter: input.jitter,
        motion_scale: input.vectors_scale,
        reset_history: u32::from(input.reset || cut || !r.enabled || r.retune_reset),
        frame_render_time: fed_frame_time(),
    };
    crate::xepacing::note_fed_frame_time(f64::from(constants.frame_render_time));
    let raw = list.as_raw();
    // SAFETY: a live context and an open list; the resources live until the list has run (the frame's copies are
    // kept by the next frame's dispatch only after this present).
    let code = unsafe {
        let mut code = (api.tag_resource)(r.fg, raw, id, &tag(RES_DEPTH, &input.depth, input.vectors_size, rest));
        if code == SUCCESS {
            code = (api.tag_resource)(r.fg, raw, id, &tag(RES_MOTION_VECTOR, &input.vectors, input.vectors_size, rest));
        }
        if code == SUCCESS {
            code = (api.tag_resource)(r.fg, raw, id, &tag(RES_HUDLESS_COLOR, hudless, size, hudless_state));
        }
        if code == SUCCESS && let Some((interface, state)) = interface {
            code = (api.tag_resource)(r.fg, raw, id, &tag(RES_UI, interface, size, state));
        }
        if code == SUCCESS {
            code = (api.tag_constants)(r.fg, id, &constants);
        }
        code
    };
    if code != SUCCESS {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(code, "XeSS frame generation: a frame could not be tagged; presented as it is (said once)");
        }
        set_enabled(api, r, false);
        // Some may have been tagged (recorded into the list) before the failure.
        return Some([input.depth, input.vectors]);
    }
    r.tagged = true;
    r.retune_reset = false;
    set_enabled(api, r, true);
    Some([input.depth, input.vectors])
}

/// `frameRenderTime`, in milliseconds: the whole time of a real frame ("inverse of the current frame rate"), which
/// the library holds its schedule of the generated frames to, or 0 to leave it to its own measure. Up to 1.0.8 it was
/// given the frame less the pacing's own waits, about a third of it, and cut every burst's schedule short by that.
fn fed_frame_time() -> f32 {
    0.0
}

/// Hands the multiplier `want` (2 to 6) to Intel's swap chain when it is not the one it runs at, within the most it
/// takes; generation pauses for the change and the next tagged frame starts the history over.
fn retune(api: &Api, r: &mut Running, want: u32) {
    let interpolated = want.saturating_sub(1).clamp(1, r.max_interpolated.max(1));
    let multiplier = interpolated + 1;
    CAPPED_TO.store(if want > multiplier { multiplier } else { 0 }, Relaxed);
    if multiplier == r.multiplier {
        return;
    }
    set_enabled(api, r, false);
    // SAFETY: a live context. Intel's library may switch its model here (a shader compile): only on a change.
    let code = unsafe { (api.set_interpolated)(r.fg, interpolated) };
    if code == SUCCESS {
        tracing::info!(asked = want, multiplier, from = r.multiplier, "XeSS frame generation: multiplier changed in game");
        r.multiplier = multiplier;
        r.retune_reset = true;
    } else {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(code, asked = want, kept = r.multiplier, "XeSS frame generation: the multiplier could not be changed; the running one is kept (said once)");
        }
        // Not asked again each frame: what it runs at stands until the menu changes.
        r.multiplier = multiplier;
    }
}

/// XeLL's wait before the frame of `r.id`, once per id: the first XeLL call with a new id while latency reduction is on.
fn sleep(api: &Api, r: &mut Running) {
    if r.slept != Some(r.id) {
        let started = std::time::Instant::now();
        // SAFETY: a live XeLL context.
        unsafe { (api.xell_sleep)(r.xell, r.id) };
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        r.meter.sleep_ms += f64::from(ms);
        r.meter.sleep_longest_ms = r.meter.sleep_longest_ms.max(ms);
        r.slept = Some(r.id);
    }
}

fn set_enabled(api: &Api, r: &mut Running, on: bool) {
    if r.enabled != on {
        // SAFETY: a live context.
        unsafe { (api.set_enabled)(r.fg, u32::from(on)) };
        r.enabled = on;
        if !on {
            r.meter.pauses += 1;
            SHOWN_EACH.store(0, Relaxed);
        }
    }
}

/// Whether pictures are generated before the frame about to be presented ([`tag`] took its inputs): the present call
/// then waits for the last picture of the burst before.
pub(crate) fn generating() -> bool {
    held().as_ref().is_some_and(|r| r.enabled && r.tagged)
}

/// Right before the present call: the frame's id handed to the swap chain.
pub(crate) fn before_present() {
    let running = held();
    // Not running: nothing to load (the loader's "not loaded" line is for a run that asked).
    let Some(r) = running.as_ref() else { return };
    let Some(api) = api() else { return };
    // SAFETY: live contexts.
    unsafe {
        (api.xell_marker)(r.xell, r.id, XELL_RENDERSUBMIT_END);
        (api.set_present_id)(r.fg, r.id);
        (api.xell_marker)(r.xell, r.id, XELL_PRESENT_START);
    }
    crate::xepacing::frame_ready(&r.queue);
}

/// Pictures the last present showed, its own with them; many where that is not known.
static LAST_SHOWN: AtomicU32 = AtomicU32::new(u32::MAX);

/// Whether the last present showed its own picture alone: the next one has no burst to wait for.
pub(crate) fn last_was_alone() -> bool {
    LAST_SHOWN.load(Relaxed) <= 1
}

/// Right after the present call: what the present showed.
pub(crate) fn after_present() {
    let mut running = held();
    let Some(r) = running.as_mut() else { return };
    let Some(api) = api() else { return };
    let mut status = PresentStatus::default();
    // SAFETY: live contexts and room for the answer.
    let answered = unsafe {
        (api.xell_marker)(r.xell, r.id, XELL_PRESENT_END);
        (api.last_status)(r.fg, &mut status)
    };
    r.id = r.id.wrapping_add(1);
    LAST_SHOWN.store(if answered == SUCCESS { status.frames_presented } else { u32::MAX }, Relaxed);
    if answered != SUCCESS {
        // No answer: the zeroed status would read as nothing shown and a
        // successful generation. Neither is known, so neither is counted.
        sleep(api, r);
        return;
    }
    r.meter.presented(status.frames_presented);
    // The next frame starts here on the presenting thread: XeLL's wait for it.
    sleep(api, r);
    if r.enabled && status.frame_gen_result < 0 {
        // Said for the first few: generation is enabled again at the next tagged frame, so a lasting failure would
        // otherwise say it every other frame.
        static SAID: AtomicU32 = AtomicU32::new(0);
        if SAID.fetch_add(1, Relaxed) < 20 {
            tracing::warn!(result = status.frame_gen_result, "XeSS frame generation: generating failed; paused for this frame");
        }
        set_enabled(api, r, false);
        return;
    }
    if status.frames_presented > 1 {
        if GENERATED.fetch_add(u64::from(status.frames_presented - 1), Relaxed) == 0 {
            tracing::info!(shown = status.frames_presented, "XeSS frame generation: generating");
        }
        SHOWN_EACH.store(status.frames_presented, Relaxed);
    }
}
/// Intel's frame generation and latency libraries are found
/// (both DLLs in the folder `LARP_XESS_PATH` names, or in `xess\` or beside
/// the program); checked without loading them.
pub(crate) fn files_present() -> bool {
    let exe = std::env::current_exe().ok();
    files_present_from(std::env::var("LARP_XESS_PATH").ok().as_deref(), exe.as_deref().and_then(std::path::Path::parent))
}

#[cfg(test)]
mod tests {
    use super::{asked_of, files_present_from, multiplier_named};

    #[test]
    fn the_variable_names_a_multiplier_of_2_to_6() {
        assert_eq!(multiplier_named(None), None);
        assert_eq!(multiplier_named(Some("  ")), None);
        assert_eq!(multiplier_named(Some("4")), Some(4));
        assert_eq!(multiplier_named(Some(" 6X ")), Some(6));
        for off in ["0", "1", "7", "on", "-2"] {
            assert_eq!(multiplier_named(Some(off)), Some(0), "{off}");
        }
    }

    #[test]
    fn the_variable_counts_until_the_menu_takes_over() {
        // The launcher's `LARP_XESS_FG=4`, whatever the settings say of it.
        assert_eq!(asked_of(Some(4), false, 0), 4);
        assert_eq!(asked_of(Some(4), false, 2), 4);
        // Another count, Off, or another generator in the menu (the settings' multiplier is then 0).
        assert_eq!(asked_of(Some(4), true, 6), 6);
        assert_eq!(asked_of(Some(4), true, 0), 0);
        // Without the variable the settings alone count, from the start.
        assert_eq!(asked_of(None, false, 3), 3);
        assert_eq!(asked_of(None, true, 0), 0);
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("larp-xefg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        dir
    }

    #[test]
    fn set_path_without_files_is_not_present() {
        let dir = scratch("empty");
        assert!(!files_present_from(Some(dir.to_str().unwrap()), None));
        // One of the two is still not enough.
        std::fs::write(dir.join("libxess_fg.dll"), b"").unwrap();
        assert!(!files_present_from(Some(dir.to_str().unwrap()), None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn both_files_are_present() {
        let dir = scratch("both");
        std::fs::write(dir.join("libxess_fg.dll"), b"").unwrap();
        std::fs::write(dir.join("libxell.dll"), b"").unwrap();
        assert!(files_present_from(Some(dir.to_str().unwrap()), None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_xess_folder_beside_program() {
        let exe_dir = scratch("default");
        assert!(!files_present_from(None, Some(&exe_dir)));
        let xess = exe_dir.join("xess");
        std::fs::create_dir_all(&xess).unwrap();
        std::fs::write(xess.join("libxess_fg.dll"), b"").unwrap();
        std::fs::write(xess.join("libxell.dll"), b"").unwrap();
        assert!(files_present_from(None, Some(&exe_dir)));
        let _ = std::fs::remove_dir_all(&exe_dir);
    }
}
