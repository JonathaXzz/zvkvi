//! Sharpening of the upscaled picture, one strength for whichever upscaler
//! answers the title's (the layer's settings, [`ask`]), and a filter
//! selectable live via [`ask_mode`]: **AMD FidelityFX RCAS** (default, with
//! anti-ringing + denoise), **AMD FidelityFX CAS** (contrast-adaptive
//! micro-contrast) or **NVIDIA Image Scaling** (NIS, sharpening only).
//! DLSS and XeSS have no sharpening of their own, so a compute pass of ours
//! runs on their output with the chosen filter. FSR sharpens with its own
//! RCAS, given the strength in its dispatch (`crate::fsr`), unless NIS is
//! chosen and ready: then FSR's RCAS is off and ours runs NIS on its output,
//! so the picture is never sharpened twice. CAS under FSR keeps FSR's RCAS.
//! With the title's own upscaler nothing is sharpened.
//!
//! # HDR-safe math (`SHARPEN_HDR`)
//!
//! When the upscaler runs pre-tonemap on linear, scene-referred HDR
//! (`FFX_HDR`), naive sharpening creates dark halos around bright edges and
//! spikes specular highlights into bloom blowups. Both RCAS and CAS wrap
//! their taps in a hue-preserving transform with a square-root response
//! near black over the full finite FP16 range (`tm = sqrt(log2(1 + m) /
//! 16)`), then invert back to linear HDR with a local neighborhood radiance
//! ceiling and the FP16 maximum (65504), so highlights stay crisp without
//! fireflies or halo rings and peaks are not clipped. NIS runs in its own
//! linear HDR mode (`NIS_HDR_MODE 1`).
//!
//! # Zero-copy dispatch ([`prepare_target`], [`record_from`])
//!
//! The upscaler writes directly into our scratch UAV texture (`src`), then
//! this pass reads `src` (`SRV`) and writes the sharpened image straight
//! into the title's `output` (`UAV`) with zero full-frame copy. The scratch
//! texture is dropped once sharpening is turned off ([`trim_disabled`]).

use std::ffi::c_void;
use std::sync::atomic::Ordering::{AcqRel, Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::barriers::{ACCESS_SHADER_RESOURCE, LAYOUT_UNORDERED_ACCESS};
use crate::host::HostList;

/// Which sharpening filter runs on the upscaled output ([`ask_mode`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Mode {
    /// AMD FidelityFX RCAS: analytical anti-ringing lobe bounds + single-pixel
    /// noise damping (best default for DLSS + ray tracing).
    Rcas = 0,
    /// AMD FidelityFX CAS: 3x3 contrast-adaptive micro-contrast sharpening.
    Cas = 1,
    /// NVIDIA Image Scaling, sharpening only.
    Nis = 2,
}

impl Mode {
    fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Cas,
            2 => Self::Nis,
            _ => Self::Rcas,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Rcas => "AMD RCAS",
            Self::Cas => "AMD CAS",
            Self::Nis => "NVIDIA NIS",
        }
    }

    fn index(self, hdr: bool) -> usize {
        (self as usize) * 2 + usize::from(hdr)
    }
}

/// The strength asked for, 0 (off) to 1, as an `f32`'s bits.
static ASKED: AtomicU32 = AtomicU32::new(0);
/// Sharpening was turned off: the scratch texture is dropped at the next
/// present ([`trim_disabled`]).
static TRIM_DISABLED: AtomicBool = AtomicBool::new(false);

/// Which sharpening filter is selected (`Mode::Rcas` by default).
static MODE: AtomicU32 = AtomicU32::new(Mode::Rcas as u32);

/// Asks for a strength, 0 (off) to 1; taken at the next dispatch.
pub fn ask(strength: f64) {
    // Off always has zero bits, including for negative zero and values that
    // round to zero.
    let s = if strength.is_finite() && strength > 0.0 { strength.min(1.0) as f32 } else { 0.0 };
    if ASKED.swap(s.to_bits(), AcqRel) != 0 && s == 0.0 {
        TRIM_DISABLED.store(true, Release);
    }
}

/// Drops the idle scratch texture once sharpening is off, at a present
/// (driver work stays out of the settings callback). Lists already recorded
/// hold their own references to it (#3741).
pub(crate) fn trim_disabled() {
    if TRIM_DISABLED.load(Relaxed)
        && TRIM_DISABLED.swap(false, AcqRel)
        && let Some(Some(pass)) = PASS.get()
    {
        drop(take_disabled_copy(&ASKED, &pass.copy));
    }
}

fn take_disabled_copy<T>(asked: &AtomicU32, copy: &Mutex<Option<T>>) -> Option<T> {
    let mut copy = copy.lock().unwrap_or_else(|e| e.into_inner());
    // Sharpening may have been turned on again while the request waited.
    if asked.load(Acquire) == 0 { copy.take() } else { None }
}

/// The strength asked for, 0 (off) to 1.
pub fn strength() -> f32 {
    f32::from_bits(ASKED.load(Relaxed))
}

/// Selects the sharpening filter used on upscaled output (`0` = RCAS,
/// `1` = CAS, `2` = NIS); taken at the next dispatch.
pub fn ask_mode(mode: u32) {
    MODE.store(Mode::from_u32(mode) as u32, Relaxed);
}

/// The currently selected sharpening filter.
pub fn mode() -> Mode {
    Mode::from_u32(MODE.load(Relaxed))
}

const GROUP_DIM: u32 = 8;

/// Views in our heap, used as a ring: a pass writes two (our scratch texture's
/// SRV, the title output's UAV), which last until its list has run.
const VIEWS: u32 = 64;

/// The first subresource, as a barrier's range.
const FIRST: [u32; 6] = [0; 6];

/// Why a filter was given up for the run, by [`Mode`]: one failing (NIS's
/// sampler or a format it cannot sample) leaves the others.
static GIVEN_UP: [OnceLock<String>; 3] = [const { OnceLock::new() }; 3];
/// The frame of the last sharpening request ([`prepare_target`]; 0: none
/// yet) and whether it was linear HDR.
static LAST_REQUEST: AtomicU64 = AtomicU64::new(0);
static HDR: AtomicBool = AtomicBool::new(false);
/// Passes recorded since the last report; scratch textures made since start.
static PASSES: AtomicU64 = AtomicU64::new(0);
static MADE: AtomicU64 = AtomicU64::new(0);

fn give_up(mode: Mode, why: String) {
    if GIVEN_UP[mode as usize].set(why.clone()).is_ok() {
        tracing::warn!(filter = mode.label(), "sharpening: filter given up for the run; the picture is not sharpened by it: {why}");
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Params {
    width: u32,
    height: u32,
    strength: f32,
    _pad: u32,
}

const CONSTANTS: u32 = (size_of::<Params>() / 4) as u32;
const _: () = assert!(CONSTANTS == 4);

// NVIDIA Image Scaling SDK 1.0.3 (MIT, nis/LICENSE.txt), sharpen only. The
// shader is compiled at run time from these sources, as RCAS and CAS are.
// Each 32x32 tile is shared by four wave32 or two wave64 groups of lanes.
const NIS_BLOCK: u32 = 32;
const NIS_THREADS: u32 = 128;
const NIS_MAIN: &str = include_str!("nis/NIS_Main.hlsl");
const NIS_SCALER: &str = include_str!("nis/NIS_Scaler.h");

/// `NISConfig` (`NIS_Config.h`), the shader's constants in their order
/// (read by the shader alone, from the bytes).
#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct NisConfig {
    detect_ratio: f32,
    detect_thres: f32,
    min_contrast_ratio: f32,
    ratio_norm: f32,
    contrast_boost: f32,
    eps: f32,
    sharp_start_y: f32,
    sharp_scale_y: f32,
    sharp_strength_min: f32,
    sharp_strength_scale: f32,
    sharp_limit_min: f32,
    sharp_limit_scale: f32,
    scale: [f32; 2],
    dst_norm: [f32; 2],
    src_norm: [f32; 2],
    input_viewport: [u32; 4],
    output_viewport: [u32; 4],
    reserved: [f32; 2],
}

/// The constants' 32-bit values.
const NIS_CONSTANTS: u32 = (size_of::<NisConfig>() / 4) as u32;
const _: () = assert!(NIS_CONSTANTS == 28);

/// `NVSharpenUpdateConfig` (`NIS_Config.h`) for the whole of a `width` x
/// `height` texture, sharpness `sharpness`, linear HDR (`hdr`) or SDR.
fn nis_config(sharpness: f32, width: u32, height: u32, hdr: bool) -> NisConfig {
    let slider = sharpness.clamp(0.0, 1.0) - 0.5;
    // Different scales below and above the middle: 0 sharpens nothing, 1
    // not too much.
    let (max_scale, min_scale, limit_scale) = if slider >= 0.0 { (1.25, 1.25, 1.25) } else { (1.75, 1.0, 1.0) };
    let (detect_thres, min_contrast, max_contrast, start_y, end_y) =
        if hdr { (32.0 / 1024.0, 1.5, 5.0, 0.3, 0.5) } else { (64.0 / 1024.0, 2.0, 10.0, 0.45, 0.9) };
    let (strength_min, strength_max, limit_min, limit_max) = if hdr {
        (
            (0.4 + slider * min_scale * 1.1f32).max(0.0),
            2.2 + slider * max_scale * 1.8,
            (0.10 + slider * limit_scale * 0.28f32).max(0.06),
            0.6 + slider * limit_scale * 0.6,
        )
    } else {
        (
            (0.4 + slider * min_scale * 1.2f32).max(0.0),
            1.6 + slider * max_scale * 1.8,
            (0.14 + slider * limit_scale * 0.32f32).max(0.1),
            0.5 + slider * limit_scale * 0.6,
        )
    };
    let norm = [1.0 / width as f32, 1.0 / height as f32];
    NisConfig {
        detect_ratio: 2.0 * 1127.0 / 1024.0,
        detect_thres,
        min_contrast_ratio: min_contrast,
        ratio_norm: 1.0 / (max_contrast - min_contrast),
        contrast_boost: 1.0,
        eps: 1.0 / 255.0,
        sharp_start_y: start_y,
        sharp_scale_y: 1.0 / (end_y - start_y),
        sharp_strength_min: strength_min,
        sharp_strength_scale: strength_max - strength_min,
        sharp_limit_min: limit_min,
        sharp_limit_scale: limit_max - limit_min,
        scale: [1.0, 1.0],
        dst_norm: norm,
        src_norm: norm,
        input_viewport: [0, 0, width, height],
        output_viewport: [0, 0, width, height],
        reserved: [0.0; 2],
    }
}

/// NIS's shader source: its options ahead of its main file, its header in
/// the place the main file includes it.
fn nis_source(hdr: bool) -> String {
    let options = format!(
        "#define NIS_SCALER 0\n#define NIS_VIEWPORT_SUPPORT 1\n#define NIS_HDR_MODE {}\n#define NIS_CLAMP_OUTPUT {}\n\
         #define NIS_BLOCK_WIDTH {NIS_BLOCK}\n#define NIS_BLOCK_HEIGHT {NIS_BLOCK}\n#define NIS_THREAD_GROUP_SIZE {NIS_THREADS}\n",
        u8::from(hdr),
        u8::from(!hdr)
    );
    options + &NIS_MAIN.replacen("#include \"NIS_Scaler.h\"", NIS_SCALER, 1)
}

const SHADER_BODY: &str = r#"
cbuffer Params : register(b0) {
    uint g_width;
    uint g_height;
    float g_strength;
    uint g_pad;
};

Texture2D<float4> g_src : register(t0);
RWTexture2D<float4> g_dst : register(u0);

float3 sanitize(float3 c) {
    return float3(
        (c.r > 0.0) ? min(c.r, 65504.0) : 0.0,
        (c.g > 0.0) ? min(c.g, 65504.0) : 0.0,
        (c.b > 0.0) ? min(c.b, 65504.0) : 0.0
    );
}

float4 load_clamped(int2 p) {
    int2 max_coord = max(int2((int)g_width - 1, (int)g_height - 1), int2(0, 0));
    int2 q = clamp(p, int2(0, 0), max_coord);
    return g_src.Load(int3(q, 0));
}

float3 to_work(float3 c) {
    c = sanitize(c);
#if SHARPEN_HDR
    // Map the full finite FP16 range into [0, 1] without losing highlight
    // headroom to an inverse asymptote (Reinhard's clipped peaks above
    // ~5000), with a square-root response near black. Hue-preserving.
    float m = max(c.r, max(c.g, c.b));
    float tm = sqrt(log2(1.0 + m) * (1.0 / 16.0));
    return (m > 0.0) ? c * (tm / m) : float3(0.0, 0.0, 0.0);
#else
    return saturate(c);
#endif
}

float3 from_work(float3 t, float max_linear) {
#if SHARPEN_HDR
    t = max(t, 0.0);
    float tm = max(t.r, max(t.g, t.b));
    if (tm <= 1e-7) {
        return float3(0.0, 0.0, 0.0);
    }
    float u = min(tm, 1.0);
    float m = exp2(u * u * 16.0) - 1.0;
    // Limit overshoot both locally (no bloom blowups or fireflies at bright
    // edges) and at the FP16 storage boundary.
    m = min(m, max_linear * 1.25 + 0.25);
    m = min(m, 65504.0);
    return t * (m / tm);
#else
    return saturate(t);
#endif
}

float fast_luma(float3 c) {
    return 0.25 * c.r + 0.5 * c.g + 0.25 * c.b;
}

float max3(float3 v) {
    return max(v.r, max(v.g, v.b));
}

[numthreads(8, 8, 1)]
void main(uint3 tid : SV_DispatchThreadID) {
    if (tid.x >= g_width || tid.y >= g_height) {
        return;
    }
    int2 pos = int2(tid.xy);
    float4 center = load_clamped(pos);
    float3 b_lin = sanitize(load_clamped(pos + int2( 0, -1)).rgb);
    float3 d_lin = sanitize(load_clamped(pos + int2(-1,  0)).rgb);
    float3 e_lin = sanitize(center.rgb);
    float3 f_lin = sanitize(load_clamped(pos + int2( 1,  0)).rgb);
    float3 h_lin = sanitize(load_clamped(pos + int2( 0,  1)).rgb);

    float3 b = to_work(b_lin);
    float3 d = to_work(d_lin);
    float3 e = to_work(e_lin);
    float3 f = to_work(f_lin);
    float3 h = to_work(h_lin);

    float max_lin = max(max(max(max3(b_lin), max3(d_lin)), max(max3(f_lin), max3(h_lin))), max3(e_lin));
    float s = saturate(g_strength);

#if SHARPEN_CAS
    // AMD FidelityFX CAS (Contrast Adaptive Sharpening) with 3x3 soft min/max.
    float3 a_lin = sanitize(load_clamped(pos + int2(-1, -1)).rgb);
    float3 c_lin = sanitize(load_clamped(pos + int2( 1, -1)).rgb);
    float3 g_lin = sanitize(load_clamped(pos + int2(-1,  1)).rgb);
    float3 i_lin = sanitize(load_clamped(pos + int2( 1,  1)).rgb);
    float3 a = to_work(a_lin);
    float3 c = to_work(c_lin);
    float3 g = to_work(g_lin);
    float3 i = to_work(i_lin);
    max_lin = max(max_lin, max(max(max3(a_lin), max3(c_lin)), max(max3(g_lin), max3(i_lin))));

    float3 mnRGB = min(min(min(d, e), min(f, b)), h);
    float3 mnRGB2 = min(mnRGB, min(min(a, c), min(g, i)));
    mnRGB += mnRGB2;

    float3 mxRGB = max(max(max(d, e), max(f, b)), h);
    float3 mxRGB2 = max(mxRGB, max(max(a, c), max(g, i)));
    mxRGB += mxRGB2;

    float3 rcpMRGB = rcp(max(mxRGB, 1e-5));
    float3 ampRGB = sqrt(saturate(min(mnRGB, 2.0 - mxRGB) * rcpMRGB));

    // Scale linearly from 0.0 (off) to 1.0 (full official CAS peak -1/5) so
    // low values (0.1..0.3) are genuinely subtle instead of jumping straight
    // to -1/8.
    float3 wRGB = ampRGB * (-0.2 * s);
    float3 rcpWeightRGB = rcp(1.0 + 4.0 * wRGB);
    float3 outRGB = (b * wRGB + d * wRGB + f * wRGB + h * wRGB + e) * rcpWeightRGB;
#else
    // AMD FidelityFX RCAS (Robust Contrast Adaptive Sharpening) with single-
    // pixel denoise damping and analytical anti-ringing lobe bounds.
    float bL = fast_luma(b);
    float dL = fast_luma(d);
    float eL = fast_luma(e);
    float fL = fast_luma(f);
    float hL = fast_luma(h);

    float nz = 0.25 * (bL + dL + fL + hL) - eL;
    float maxL = max(max(max(bL, dL), max(fL, hL)), eL);
    float minL = min(min(min(bL, dL), min(fL, hL)), eL);
    nz = saturate(abs(nz) * rcp(max(maxL - minL, 1e-5)));
    nz = -0.5 * nz + 1.0;

    float3 mn4 = min(min(b, d), min(f, h));
    float3 mx4 = max(max(b, d), max(f, h));

    float3 hitMin = min(mn4, e) * rcp(max(4.0 * mx4, 1e-5));
    float3 hitMax = (1.0 - max(mx4, e)) * rcp(min(4.0 * mn4 - 4.0, -1e-5));
    float3 lobeRGB = max(-hitMin, hitMax);

    // RCAS limit: 0.25 - 1/16 = 0.1875.
    float lobe = max(-0.1875, min(max3(lobeRGB), 0.0)) * s * nz;
    float3 outRGB = (lobe * (b + d + f + h) + e) * rcp(4.0 * lobe + 1.0);
#endif

    g_dst[pos] = float4(from_work(outRGB, max_lin), center.a);
}
"#;

/// The HLSL compute shader source for `mode` (RCAS, CAS or NIS) and `hdr`
/// (linear HDR or SDR).
fn source(mode: Mode, hdr: bool) -> String {
    if mode == Mode::Nis {
        return nis_source(hdr);
    }
    format!(
        "#define SHARPEN_HDR {}\n#define SHARPEN_CAS {}\n{SHADER_BODY}",
        u8::from(hdr),
        u8::from(mode == Mode::Cas),
    )
}

/// What the pass records with: the heap of its views, the root signatures
/// (NIS's with its sampler, made when NIS is first chosen), pipelines for
/// `(RCAS|CAS|NIS) x (SDR|HDR)`, and our scratch texture with the filter its
/// format was last checked for.
struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    /// Lazy, so a sampler or signature failure affects NIS alone.
    nis_root: OnceLock<windows::core::Result<ID3D12RootSignature>>,
    pipelines: [OnceLock<Option<ID3D12PipelineState>>; 6],
    copy: Mutex<Option<(ID3D12Resource, Mode)>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

static PASS: OnceLock<Option<Pass>> = OnceLock::new();

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    PASS.get_or_init(|| {
        Pass::new(device)
            .map_err(|e| {
                for mode in [Mode::Rcas, Mode::Cas, Mode::Nis] {
                    give_up(mode, format!("its heap or root signature ({e})"));
                }
            })
            .ok()
    })
    .as_ref()
}

impl Pass {
    /// The serialized root signature: the constants (RCAS and CAS's four or
    /// NIS's [`NIS_CONSTANTS`]) and the table of `t0`, `u0`; NIS's also has
    /// its linear clamp sampler at `s0`.
    fn signature(nis: bool) -> windows::core::Result<Vec<u8>> {
        let range = |kind, at| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: 1,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: at,
        };
        // t0, then u0.
        let ranges = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 0), range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 1)];
        let params = [
            crate::host::root_param_constants(0, if nis { NIS_CONSTANTS } else { CONSTANTS }),
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: ranges.len() as u32,
                        pDescriptorRanges: ranges.as_ptr(),
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        // s0: NIS's `samplerLinearClamp`.
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderRegister: 0,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: u32::from(nis),
            pStaticSamplers: if nis { &sampler } else { std::ptr::null() },
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        // SAFETY: the description points at the live parameters, ranges and
        // sampler; the blob's bytes are copied before it is dropped.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            Ok(bytes.to_vec())
        }
    }

    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let bytes = Self::signature(false)?;
        // SAFETY: the serialized signature's bytes are live; plain heap creation.
        unsafe {
            let root: ID3D12RootSignature = device.CreateRootSignature(0, &bytes)?;
            let views: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(Pass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                root,
                nis_root: OnceLock::new(),
                pipelines: [const { OnceLock::new() }; 6],
                copy: Mutex::new(None),
            })
        }
    }

    /// NIS's root signature, made at its first use.
    fn nis_root(&self, device: &ID3D12Device) -> windows::core::Result<&ID3D12RootSignature> {
        self.nis_root
            .get_or_init(|| {
                let bytes = Self::signature(true)?;
                // SAFETY: the serialized NIS signature is live through creation.
                unsafe { device.CreateRootSignature(0, &bytes) }
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    /// The pipeline for `(mode, hdr)`.
    fn pipeline(&self, device: &ID3D12Device, mode: Mode, hdr: bool) -> Option<&ID3D12PipelineState> {
        self.pipelines[mode.index(hdr)]
            .get_or_init(|| {
                let made = self.make(device, mode, hdr);
                made.map_err(|e| give_up(mode, format!("{} pipeline, HDR {hdr} ({e})", mode.label()))).ok()
            })
            .as_ref()
    }

    fn make(&self, device: &ID3D12Device, mode: Mode, hdr: bool) -> windows::core::Result<ID3D12PipelineState> {
        use windows::core::s;
        let code = crate::host::compile(&source(mode, hdr), s!("main"), s!("cs_5_1"))?;
        let root = if mode == Mode::Nis { self.nis_root(device)? } else { &self.root };
        // SAFETY: the description points at the live code and root signature.
        unsafe {
            device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            })
        }
    }

    /// Our scratch UAV texture matching `desc`'s size and format.
    fn copy(&self, device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC, mode: Mode, hdr: bool) -> Option<ID3D12Resource> {
        let mut copy = self.copy.lock().unwrap_or_else(|e| e.into_inner());
        // Off may have asked to drop the texture since the strength was
        // read: make none again. A frame already redirected to it still
        // finishes in `record_from`.
        if ASKED.load(Acquire) == 0 {
            return None;
        }
        if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.DepthOrArraySize != 1 || desc.SampleDesc.Count != 1 {
            give_up(mode, format!("the output is no plain 2D texture ({desc:?})"));
            return None;
        }
        if let Some((c, checked)) = copy.as_mut() {
            // SAFETY: a live resource.
            let d = unsafe { c.GetDesc() };
            if (d.Width, d.Height, d.Format) == (desc.Width, desc.Height, desc.Format) {
                // A live filter change checks the format again (NIS samples
                // it) without making the texture again.
                if *checked != mode && !usable(device, desc.Format, mode) {
                    give_up(mode, format!("the output's format {} cannot be read and stored by its shader on this host", desc.Format.0));
                    return None;
                }
                *checked = mode;
                return Some(c.clone());
            }
        }
        if !usable(device, desc.Format, mode) {
            give_up(mode, format!("the output's format {} cannot be read and stored by its shader on this host", desc.Format.0));
            return None;
        }
        let made_desc = D3D12_RESOURCE_DESC {
            MipLevels: 1,
            Alignment: 0,
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..*desc
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a texture; starts in UAV layout so the
        // upscaler can write directly into it before we sharpen into the
        // title's output.
        let result = unsafe {
            device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &made_desc,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                None,
                &mut made,
            )
        };
        let made = match (result, made) {
            (Ok(()), Some(t)) => t,
            (result, _) => {
                give_up(mode, format!("a scratch target ({}x{}, format {}: {result:?})", desc.Width, desc.Height, desc.Format.0));
                return None;
            }
        };
        crate::hostmem::committed(crate::hostmem::Pool::Sharpen, &heap, &made);
        crate::residency_priority::set_resource(device, &made, crate::residency_priority::Priority::Critical);
        MADE.fetch_add(1, Relaxed);
        tracing::info!(
            size = format_args!("{}x{}", desc.Width, desc.Height),
            format = desc.Format.0,
            filter = mode.label(),
            space = if hdr { "linear HDR" } else { "SDR" },
            strength = strength(),
            "sharpening: {} on the upscaled picture; scratch target made",
            mode.label(),
        );
        *copy = Some((made.clone(), mode));
        Some(made)
    }
}

/// Whether shaders on the host can read `format` (load it for RCAS and
/// CAS, sample it for NIS) and store to it through a typed unordered access
/// view.
fn usable(device: &ID3D12Device, format: DXGI_FORMAT, mode: Mode) -> bool {
    let read = if mode == Mode::Nis { D3D12_FORMAT_SUPPORT1_SHADER_SAMPLE } else { D3D12_FORMAT_SUPPORT1_SHADER_LOAD };
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT { Format: format, ..Default::default() };
    // SAFETY: a plain query into a struct of its size.
    let asked = unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE_FORMAT_SUPPORT, (&raw mut support).cast(), size_of_val(&support) as u32)
    };
    asked.is_ok()
        && support.Support1.0 & read.0 != 0
        && support.Support1.0 & D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW.0 != 0
        && support.Support2.0 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE.0 != 0
}

/// [`prepare_target`] with the strength and filter asked for now (DLSS and
/// XeSS, which have no sharpening of their own).
pub(crate) fn prepare_dlss_target(output: *mut c_void, hdr: bool) -> Option<(ID3D12Resource, f32, Mode)> {
    prepare_target(output, hdr, strength(), mode())
}

/// Prepares our scratch UAV texture for the upscaler to write directly into
/// when sharpening is active, avoiding a full-frame CopyTextureRegion and
/// barriers on the title's output texture. The pass is checked before the
/// upscaler is sent away from its real output. Returns the scratch texture
/// paired with the strength and filter so `record_from` always runs with the
/// exact pipeline validated here.
pub(crate) fn prepare_target(
    output: *mut c_void,
    hdr: bool,
    strength: f32,
    mode: Mode,
) -> Option<(ID3D12Resource, f32, Mode)> {
    LAST_REQUEST.store(crate::frame::current().max(1), Relaxed);
    HDR.store(hdr, Relaxed);
    if strength <= 0.0 || GIVEN_UP[mode as usize].get().is_some() {
        return None;
    }
    // SAFETY: the host texture of the title's output, alive through this call.
    let output = unsafe { ID3D12Resource::from_raw_borrowed(&output) }?;
    let host = crate::host::host()?;
    let pass = pass(&host.device)?;
    let _pipeline = pass.pipeline(&host.device, mode, hdr)?;
    // SAFETY: a live resource.
    let desc = unsafe { output.GetDesc() };
    pass.copy(&host.device, &desc, mode, hdr).map(|src| (src, strength, mode))
}

/// Runs the chosen sharpening filter reading directly from `src` (which the
/// upscaler just wrote in `LAYOUT_UNORDERED_ACCESS`) and writing into the
/// title's `output` (already in `LAYOUT_UNORDERED_ACCESS`), with zero
/// full-frame copy.
pub(crate) fn record_from(
    list: &HostList,
    state: &mut crate::draw::State,
    src: &ID3D12Resource,
    output: *mut c_void,
    hdr: bool,
    strength: f32,
    mode: Mode,
) {
    // An already redirected frame is finished even if a filter was given up
    // since `prepare_target`: its picture is only in `src`.
    // SAFETY: the host texture of the title's output, alive through this call.
    let Some(output) = (unsafe { ID3D12Resource::from_raw_borrowed(&output) }) else { return };
    let Some(host) = crate::host::host() else { return };
    let Some(pass) = pass(&host.device) else { return };
    let Some(pipeline) = pass.pipeline(&host.device, mode, hdr) else { return };
    // SAFETY: a live resource.
    let desc = unsafe { output.GetDesc() };
    let (width, height) = (desc.Width as u32, desc.Height);
    let params = Params { width, height, strength, _pad: 0 };
    // Checked before recording barriers or touching the list's heaps.
    let config;
    let (root, constants, data, block) = if mode == Mode::Nis {
        let Ok(root) = pass.nis_root(&host.device) else {
            give_up(mode, "its root signature at dispatch".to_owned());
            return;
        };
        config = nis_config(strength, width, height, hdr);
        (root, NIS_CONSTANTS, (&raw const config).cast::<c_void>(), NIS_BLOCK)
    } else {
        (&pass.root, CONSTANTS, (&raw const params).cast::<c_void>(), GROUP_DIM)
    };
    let slot = pass.next.fetch_add(1, Relaxed) % (VIEWS / 2) * 2;
    let cpu = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + ((slot + at) * pass.step) as usize };
    let read = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: desc.Format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
        },
    };
    let write = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: desc.Format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
    };
    let [src_to_srv, src_to_uav] = crate::barriers::around(src, FIRST, LAYOUT_UNORDERED_ACCESS, ACCESS_SHADER_RESOURCE);
    let zone_name = match mode {
        Mode::Rcas => "layer: AMD RCAS sharpening of the upscaled picture",
        Mode::Cas => "layer: AMD CAS sharpening of the upscaled picture",
        Mode::Nis => "layer: NVIDIA NIS sharpening of the upscaled picture",
    };
    crate::cardzones::own(list, zone_name);
    #[cfg(feature = "diagnostics")]
    list.note_op(|| format!("{} sharpening (ours): zero-copy sharpen from the upscaler's scratch into output", mode.label()));
    let l = &list.list;
    // SAFETY: an open list; slots of our heap; `src` kept alive on the list and
    // `output` live; our heap, root signatures and pipeline live for the
    // process; the constants live through the call that copies them.
    unsafe {
        host.device.CreateShaderResourceView(src, Some(&read), cpu(0));
        crate::shows::wrote(cpu(0), Some(src), "as sharpener's view of the upscaler's direct scratch output");
        host.device.CreateUnorderedAccessView(output, None::<&ID3D12Resource>, Some(&write), cpu(1));
        crate::shows::wrote(cpu(1), Some(output), "as sharpener's view of the upscaled picture");
        crate::barriers::record_textures(l, &[src_to_srv]);
        l.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pipeline);
        l.SetComputeRoot32BitConstants(0, constants, data, 0);
        l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) });
        l.Dispatch(width.div_ceil(block), height.div_ceil(block), 1);
        crate::barriers::record_textures(l, &[src_to_uav]);
    }
    list.keep(src);
    state.after_foreign(list);
    PASSES.fetch_add(1, Relaxed);
}

/// For the settings menu: which sharpener runs, or why none.
pub fn status() -> String {
    let mode = mode();
    if strength() <= 0.0 {
        return format!("Off (filter: {}).", mode.label());
    }
    let backend = match crate::dlss::upscaler() {
        crate::dlss::DLSS => "DLSS",
        crate::dlss::XESS => "XeSS",
        crate::dlss::FSR if mode == Mode::Nis => "FSR",
        crate::dlss::FSR => return "FSR's own sharpening (RCAS).".to_owned(),
        _ => return "The title's own upscaler is not sharpened.".to_owned(),
    };
    if let Some(why) = GIVEN_UP[mode as usize].get() {
        let fallback = if backend == "FSR" { " FSR's own RCAS sharpens instead." } else { "" };
        return format!("{} failed: {why}.{fallback}", mode.label());
    }
    if LAST_REQUEST.load(Relaxed) != 0 {
        let space = if HDR.load(Relaxed) { "linear HDR" } else { "SDR" };
        format!("{} on {backend}'s picture ({space}).", mode.label())
    } else {
        format!("{} on {backend}'s picture.", mode.label())
    }
}

/// The report's line (diagnostics builds), once a filter was asked for.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    if LAST_REQUEST.load(Relaxed) == 0 {
        return;
    }
    tracing::debug!(
        "  sharpening ({} on the upscaled picture) per frame: {:.2} passes; strength {:.2}; since the start {} \
         scratch targets made{}",
        mode().label(),
        PASSES.swap(0, Relaxed) as f64 / frames,
        strength(),
        MADE.load(Relaxed),
        GIVEN_UP[mode() as usize].get().map_or(String::new(), |why| format!("; given up: {why}")),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_sharpening_shader_variants_compile_cleanly() {
        use windows::core::s;
        for filter in [Mode::Rcas, Mode::Cas, Mode::Nis] {
            for hdr in [false, true] {
                let hlsl = source(filter, hdr);
                let bytecode = crate::host::compile(&hlsl, s!("main"), s!("cs_5_1"))
                    .unwrap_or_else(|e| panic!("{} (hdr={hdr}) failed to compile: {e}", filter.label()));
                assert!(bytecode.len() > 64, "{} (hdr={hdr}) bytecode unexpectedly tiny", filter.label());
            }
        }
    }

    #[test]
    fn mode_and_strength_round_trip_and_clamp() {
        assert_eq!(Mode::from_u32(0), Mode::Rcas);
        assert_eq!(Mode::from_u32(1), Mode::Cas);
        assert_eq!(Mode::from_u32(2), Mode::Nis);
        assert_eq!(Mode::from_u32(99), Mode::Rcas);
        assert_eq!(Mode::Rcas.index(false), 0);
        assert_eq!(Mode::Rcas.index(true), 1);
        assert_eq!(Mode::Cas.index(false), 2);
        assert_eq!(Mode::Cas.index(true), 3);
        assert_eq!(Mode::Nis.index(false), 4);
        assert_eq!(Mode::Nis.index(true), 5);

        ask(0.35);
        assert!((strength() - 0.35).abs() < 1e-6);
        ask(2.0);
        assert_eq!(strength(), 1.0);
        for off in [0.0, -0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MIN_POSITIVE] {
            ask(0.35);
            ask(off);
            assert_eq!(strength().to_bits(), 0);
            assert!(TRIM_DISABLED.load(Acquire));
            trim_disabled();
            assert!(!TRIM_DISABLED.load(Relaxed));
            ask(off);
            assert!(!TRIM_DISABLED.load(Relaxed));
        }

        ask_mode(1);
        assert_eq!(mode(), Mode::Cas);
        ask_mode(2);
        assert_eq!(mode(), Mode::Nis);
        ask_mode(0);
        assert_eq!(mode(), Mode::Rcas);
    }

    #[test]
    fn disabling_drops_only_the_cached_scratch_owner() {
        use std::sync::Arc;

        let asked = AtomicU32::new(0.2f32.to_bits());
        let recorded = Arc::new(1);
        let weak = Arc::downgrade(&recorded);
        let cache = Mutex::new(Some((recorded.clone(), Mode::Nis)));
        assert!(take_disabled_copy(&asked, &cache).is_none());
        asked.store(0, Release);
        drop(take_disabled_copy(&asked, &cache));
        assert!(cache.lock().unwrap().is_none());
        // A recorded list's reference outlives the cache's.
        assert!(weak.upgrade().is_some());
        drop(recorded);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn rapid_off_on_keeps_the_validated_scratch_until_the_next_off() {
        let asked = AtomicU32::new(0.2f32.to_bits());
        let cache = Mutex::new(Some((42, Mode::Cas)));
        asked.store(0, Release);
        asked.store(0.7f32.to_bits(), Release);
        assert!(take_disabled_copy(&asked, &cache).is_none());
        asked.store(0, Release);
        assert_eq!(take_disabled_copy(&asked, &cache), Some((42, Mode::Cas)));
        assert!(take_disabled_copy(&asked, &cache).is_none());
    }

    #[test]
    fn nis_uses_full_viewports_and_sharpen_only_config() {
        for hdr in [false, true] {
            let cfg = nis_config(0.5, 1919, 1079, hdr);
            assert_eq!(cfg.input_viewport, [0, 0, 1919, 1079]);
            assert_eq!(cfg.input_viewport, cfg.output_viewport);
            assert_eq!(cfg.scale, [1.0, 1.0]);
            assert_eq!(cfg.src_norm, [1.0 / 1919.0, 1.0 / 1079.0]);
            assert_eq!(cfg.src_norm, cfg.dst_norm);
            assert_eq!(cfg.detect_thres, if hdr { 32.0 / 1024.0 } else { 64.0 / 1024.0 });
            assert_eq!(cfg.sharp_strength_min, 0.4);
            assert!(nis_config(1.0, 1, 1, hdr).sharp_strength_min > cfg.sharp_strength_min);
            let hlsl = source(Mode::Nis, hdr);
            assert!(hlsl.starts_with("#define NIS_SCALER 0\n#define NIS_VIEWPORT_SUPPORT 1\n"));
            assert!(hlsl.contains(&format!("#define NIS_HDR_MODE {}\n", u8::from(hdr))));
            assert!(hlsl.contains(&format!("#define NIS_CLAMP_OUTPUT {}\n", u8::from(!hdr))));
            assert!(!hlsl.contains("#include \"NIS_Scaler.h\""));
            assert!(hlsl.contains("const NVF safeY = isfinite(y) ? max(y, 0.0f) : 0.0f;"));
            assert!(hlsl.contains("return sqrt(safeY) * kHDRCompressionFactor;"));
            assert!(hlsl.contains("return safeY;"));
        }
    }

    #[test]
    fn rcas_cas_and_nis_root_layouts_differ_only_where_nis_needs() {
        for nis in [false, true] {
            let bytes = Pass::signature(nis).unwrap();
            let mut raw = std::ptr::null_mut();
            // SAFETY: deserialize our live blob. The deserializer owns all
            // pointers below and stays alive while its description is read.
            unsafe {
                D3D12CreateRootSignatureDeserializer(
                    bytes.as_ptr().cast(),
                    bytes.len(),
                    &ID3D12RootSignatureDeserializer::IID,
                    &mut raw,
                )
                .unwrap();
                let signature = ID3D12RootSignatureDeserializer::from_raw(raw);
                let desc = &*signature.GetRootSignatureDesc();
                assert_eq!(desc.NumParameters, 2);
                let constants = &*desc.pParameters;
                assert_eq!(constants.ParameterType, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS);
                assert_eq!(constants.Anonymous.Constants.ShaderRegister, 0);
                assert_eq!(constants.Anonymous.Constants.Num32BitValues, if nis { 28 } else { 4 });
                let table = &*desc.pParameters.add(1);
                assert_eq!(table.ParameterType, D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE);
                let bindings = table.Anonymous.DescriptorTable;
                assert_eq!(bindings.NumDescriptorRanges, 2);
                assert_eq!((*bindings.pDescriptorRanges).RangeType, D3D12_DESCRIPTOR_RANGE_TYPE_SRV);
                assert_eq!((*bindings.pDescriptorRanges.add(1)).RangeType, D3D12_DESCRIPTOR_RANGE_TYPE_UAV);
                assert_eq!(desc.NumStaticSamplers, u32::from(nis));
                if nis {
                    let sampler = &*desc.pStaticSamplers;
                    assert_eq!(sampler.ShaderRegister, 0);
                    assert_eq!(sampler.Filter, D3D12_FILTER_MIN_MAG_MIP_LINEAR);
                    assert_eq!(sampler.AddressU, D3D12_TEXTURE_ADDRESS_MODE_CLAMP);
                    assert_eq!(sampler.AddressV, D3D12_TEXTURE_ADDRESS_MODE_CLAMP);
                }
            }
        }
    }

    // The HDR work space of SHADER_BODY, in Rust, step for step.
    fn hlsl_sanitize(c: [f32; 3]) -> [f32; 3] {
        let f = |v: f32| if v > 0.0 { v.min(65504.0) } else { 0.0 };
        [f(c[0]), f(c[1]), f(c[2])]
    }

    fn hlsl_max3(v: [f32; 3]) -> f32 {
        v[0].max(v[1].max(v[2]))
    }

    fn hlsl_to_work_hdr(raw: [f32; 3]) -> [f32; 3] {
        let c = hlsl_sanitize(raw);
        let m = hlsl_max3(c);
        let tm = ((1.0 + m).log2() * (1.0 / 16.0)).sqrt();
        if m > 0.0 {
            let scale = tm / m;
            [c[0] * scale, c[1] * scale, c[2] * scale]
        } else {
            [0.0, 0.0, 0.0]
        }
    }

    fn hlsl_from_work_hdr(t: [f32; 3], max_linear: f32) -> [f32; 3] {
        let t = [t[0].max(0.0), t[1].max(0.0), t[2].max(0.0)];
        let tm = hlsl_max3(t);
        if tm <= 1e-7 {
            return [0.0, 0.0, 0.0];
        }
        let u = tm.min(1.0);
        let m = ((u * u * 16.0).exp2() - 1.0).min(max_linear * 1.25 + 0.25).min(65504.0);
        let scale = m / tm;
        [t[0] * scale, t[1] * scale, t[2] * scale]
    }

    #[test]
    fn hdr_work_space_preserves_shadow_and_midtone_response() {
        let shadow = hlsl_to_work_hdr([1e-5; 3])[0];
        assert!((9.4e-4..9.6e-4).contains(&shadow));
        assert_eq!(hlsl_to_work_hdr([1.0; 3])[0], 0.25);
        // The shader's text is what is checked here.
        assert!(SHADER_BODY.contains("float tm = sqrt(log2(1.0 + m) * (1.0 / 16.0));"));
        assert!(SHADER_BODY.contains("float m = exp2(u * u * 16.0) - 1.0;"));
        assert!(SHADER_BODY.contains("m = min(m, 65504.0);"));
    }

    #[test]
    fn hdr_roundtrip_preserves_shadows_midtones_and_fp16_highlights() {
        for peak in [0.0, 1e-5, 1e-4, 0.18, 1.0, 10.0, 5000.0, 65000.0, 65504.0] {
            for rgb in [[peak; 3], [peak, peak * 0.5, peak * 0.125]] {
                let max_linear = hlsl_max3(hlsl_sanitize(rgb));
                let [r, g, b] = hlsl_to_work_hdr(rgb);
                assert!((0.0..=1.0).contains(&r));
                let restored = hlsl_from_work_hdr([r, g, b], max_linear);
                for (actual, expected) in restored.into_iter().zip(rgb) {
                    assert!(actual.is_finite() && (0.0..=65504.0).contains(&actual));
                    // Near black, adding 1.0 before log2 rounds to the precision of 1.0.
                    let tolerance = f32::EPSILON.max(1e-5 * expected);
                    assert!((actual - expected).abs() <= tolerance, "{rgb:?} -> {restored:?}");
                }
                if peak == 65000.0 {
                    assert!(restored[0] >= 64900.0);
                } else if peak == 65504.0 {
                    assert!(restored[0] >= 65000.0);
                }
            }
        }
    }

    #[test]
    fn hdr_spikes_stay_within_local_and_fp16_bounds() {
        assert_eq!(hlsl_to_work_hdr([f32::NAN, -1.0, f32::NEG_INFINITY]), [0.0; 3]);
        assert_eq!(hlsl_from_work_hdr([2.0, -1.0, 1.0], 1.0), [1.5, 0.0, 0.75]);
        assert_eq!(hlsl_from_work_hdr([1.0; 3], 65504.0), [65504.0; 3]);
    }
}
