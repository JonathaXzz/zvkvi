//! The display planes of a present, drawn into the window's back buffer.
//!
//! The title hands the display one or two planes with each present
//! (`frame_end`): its back buffer, and, where its video settings ask for a
//! user interface of its own size (its Series S preset does), a second
//! back buffer that its HUD phase draws the whole interface into: start
//! screen, menus, map, HUD (`pass_rphase_hud_postfx_q`; with one plane it
//! draws the interface into a target of its own and lays that over its
//! back buffer itself). Each plane covers the whole screen (the placement
//! it passes is the constant 0, 0, 1, 1) whatever its size, and the
//! console's display lays them over each other.
//!
//! The window's back buffer has the first plane's resolution. Later planes
//! are sampled over the full buffer and blended in the order the title
//! gives them, so a 4K interface scales to a 1080p scene. The interface is
//! premultiplied by its alpha when drawn into its cleared target, so the
//! composition uses blend factors one and one minus source alpha.
//!
//! Not read in the title: the blend its own one-plane path uses for the
//! same picture, and the order under an HDR output mode, where `frame_end`
//! gives the interface first (the layer reports no such mode).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

const SOURCE: &str = r#"
Texture2D<float4> plane : register(t0);
SamplerState stretch : register(s0);
cbuffer Params : register(b0) {
    float paper_white_nits;
    uint flags;
};
struct Corner {
    float4 at : SV_Position;
    float2 uv : TEXCOORD0;
};
Corner corner(uint i : SV_VertexID) {
    Corner c;
    c.uv = float2(float(i & 1), float(i >> 1)) * 2.0;
    c.at = float4(c.uv.x * 2.0 - 1.0, 1.0 - c.uv.y * 2.0, 0.0, 1.0);
    return c;
}
float3 linear_to_pq(float3 nits) {
    float3 y = saturate(nits / 10000.0);
    float3 p = pow(y, 0.1593017578125);
    return pow((0.8359375 + 18.8515625 * p) / (1.0 + 18.6875 * p), 78.84375);
}
float4 texel(Corner c) : SV_Target {
    float4 col = plane.Sample(stretch, c.uv);
    // flags & 2: SDR UI plane over HDR10 PQ back buffer (un-premultiply before sRGB->PQ, then re-premultiply)
    if ((flags & 2u) != 0u) {
        float alpha = saturate(col.a);
        float3 straight = col.rgb / max(alpha, 1e-4);
        float3 lin709 = pow(saturate(straight), 2.2);
        float3 lin2020 = float3(
            0.6274039 * lin709.r + 0.3292830 * lin709.g + 0.0433131 * lin709.b,
            0.0690973 * lin709.r + 0.9195404 * lin709.g + 0.0113623 * lin709.b,
            0.0163914 * lin709.r + 0.0880133 * lin709.g + 0.8955953 * lin709.b
        );
        col.rgb = linear_to_pq(lin2020 * paper_white_nits) * alpha;
        col.a = alpha;
    }
    return col;
}
"#;

/// Views of planes, in a heap of ours used as a ring: a view lasts until
/// its list has run, and a present records one for each plane it draws.
const VIEWS: u32 = 64;

/// What the planes are drawn with: the heap of their views, the root
/// signature, and a pipeline for each back buffer format, blending or not
/// (`None`: the host refused).
struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    made: Mutex<Vec<(i32, bool, Option<ID3D12PipelineState>)>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| match Pass::new(device) {
        Ok(pass) => Some(pass),
        Err(e) => {
            tracing::warn!(error = %e, "present planes: nothing to draw them with, only the first is shown, if it has the window's size");
            None
        }
    })
    .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 1,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: D3D12_DESCRIPTOR_RANGE_OFFSET_APPEND,
        };
        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS {
                        ShaderRegister: 0,
                        RegisterSpace: 0,
                        Num32BitValues: 2,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
        ];
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderRegister: 0,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        // SAFETY: the description points at the live parameter, range and
        // sampler; the blob's bytes are used before it is dropped; plain
        // heap creation and queries.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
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
                made: Mutex::default(),
            })
        }
    }

    /// The pipeline that draws into a target of `format`, blending over it
    /// (`blend`) or not.
    fn pipeline(&self, device: &ID3D12Device, format: DXGI_FORMAT, blend: bool) -> Option<ID3D12PipelineState> {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, pipeline)) = made.iter().find(|m| (m.0, m.1) == (format.0, blend)) {
            return pipeline.clone();
        }
        let pipeline = match self.make(device, format, blend) {
            Ok(pipeline) => Some(pipeline),
            Err(e) => {
                tracing::warn!(error = %e, format = format.0, blend, "present planes: no pipeline to draw one, it is not shown");
                None
            }
        };
        made.push((format.0, blend, pipeline.clone()));
        pipeline
    }

    fn make(&self, device: &ID3D12Device, format: DXGI_FORMAT, blend: bool) -> windows::core::Result<ID3D12PipelineState> {
        use windows::core::s;
        let vs = crate::host::compile(SOURCE, s!("corner"), s!("vs_5_1"))?;
        let ps = crate::host::compile(SOURCE, s!("texel"), s!("ps_5_1"))?;
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() };
        let mut blending = D3D12_BLEND_DESC::default();
        blending.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: blend.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
            ..Default::default()
        };
        let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
        targets[0] = format;
        // SAFETY: the description points at live data through the call.
        unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(&vs[..]),
                PS: code(&ps[..]),
                BlendState: blending,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: targets,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            device.CreateGraphicsPipelineState(&desc)
        }
    }
}

/// Records into `list`, a list of the layer's own, the draw of `plane`
/// over all of `back`: `back` a render target of `size` and `format`,
/// `plane` readable by pixel shaders and viewed as `viewed`; blended over
/// what `back` holds (`blend`) or in place of it. The draw sets the list's
/// descriptor heap, root signature, pipeline, target, viewport, scissor
/// and topology and puts none of them back. False if nothing was drawn.
pub(crate) fn record(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    plane: &ID3D12Resource,
    viewed: DXGI_FORMAT,
    blend: bool,
) -> bool {
    record_in(host, list, back, size, format, plane, viewed, blend, None)
}

/// The part of a back buffer of `back` a picture of `picture` is drawn in:
/// all of it where their shapes agree (within 1%), else the largest part
/// of the picture's shape at its centre (bars at the sides or at the top
/// and bottom). None: all of it.
/// Adapted from larp-amd (`planes::aspect_viewport_for`, GPL-3.0).
pub(crate) fn fit_viewport(back: [u32; 2], picture: [u32; 2]) -> Option<D3D12_VIEWPORT> {
    if back.contains(&0) || picture.contains(&0) {
        return None;
    }
    let back_ar = back[0] as f32 / back[1] as f32;
    let picture_ar = picture[0] as f32 / picture[1] as f32;
    if (picture_ar - back_ar).abs() / back_ar < 0.01 {
        return None;
    }
    let (bw, bh) = (back[0] as f32, back[1] as f32);
    let (x, y, w, h) = if picture_ar > back_ar {
        let h = bw / picture_ar;
        (0.0, (bh - h) * 0.5, bw, h)
    } else {
        let w = bh * picture_ar;
        ((bw - w) * 0.5, 0.0, w, bh)
    };
    Some(D3D12_VIEWPORT { TopLeftX: x, TopLeftY: y, Width: w, Height: h, MinDepth: 0.0, MaxDepth: 1.0 })
}

/// As [`record`], drawn in `viewport` of `back` (None: all of it).
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_in(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    plane: &ID3D12Resource,
    viewed: DXGI_FORMAT,
    blend: bool,
    viewport: Option<D3D12_VIEWPORT>,
) -> bool {
    let target = host.rtv(0, Some(back), None);
    record_to(host, list, target, size, format, plane, viewed, blend, viewport)
}

/// As [`record_in`], with the caller's render target view and viewport. The AMD
/// present callback uses its own view and the viewport of the prepared frame.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_to(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    target: D3D12_CPU_DESCRIPTOR_HANDLE,
    size: [u32; 2],
    format: DXGI_FORMAT,
    plane: &ID3D12Resource,
    viewed: DXGI_FORMAT,
    blend: bool,
    viewport: Option<D3D12_VIEWPORT>,
) -> bool {
    let Some(pass) = pass(&host.device) else { return false };
    let Some(pipeline) = pass.pipeline(&host.device, format, blend) else { return false };
    let slot = pass.next.fetch_add(1, Ordering::Relaxed) % VIEWS;
    let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: viewed,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
        },
    };
    let cpu = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: pass.cpu + (slot * pass.step) as usize };
    let gpu = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: pass.gpu + u64::from(slot * pass.step) };
    // SAFETY: an open list; a slot of our heap; live resources and objects
    // (the pass's own live as long as the process).
    unsafe {
        host.device.CreateShaderResourceView(plane, Some(&view), cpu);
        crate::shows::wrote(cpu, Some(plane), "as a pass's view of a plane");
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        list.SetGraphicsRootSignature(&pass.root);
        list.SetPipelineState(&pipeline);
        list.SetGraphicsRootDescriptorTable(0, gpu);
        let hdr = crate::hdr::hdr_active();
        let flags: u32 = if hdr && blend { 2 } else if hdr { 1 } else { 0 };
        let constants = [crate::hdr::paper_white().to_bits(), flags];
        list.SetGraphicsRoot32BitConstants(1, constants.len() as u32, constants.as_ptr().cast(), 0);
        list.OMSetRenderTargets(1, Some(&target), false, None);
        list.RSSetViewports(&[viewport.unwrap_or(D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: size[0] as f32,
            Height: size[1] as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        })]);
        list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: size[0] as i32, bottom: size[1] as i32 }]);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(4));
        list.DrawInstanced(3, 1, 0, 0);
    }
    true
}

/// The state [`alone`]'s picture rests in between lists, for who is given it.
pub(crate) const ALONE_STATE: D3D12_RESOURCE_STATES = crate::dlssfg::XEFG_INPUT_STATE;

/// [`alone`]'s picture. Its last holder's drop throws the cached render target views away, as a title texture's does:
/// a texture made at its address later must not be drawn into through its view (`crate::host::invalidate_target_views`).
pub(crate) struct Alone {
    size: [u32; 2],
    format: i32,
    pub(crate) picture: ID3D12Resource,
}

impl Drop for Alone {
    fn drop(&mut self) {
        crate::host::invalidate_target_views();
    }
}

/// The picture in use: one is enough, for the lists that write and read it run in order on one queue.
static ALONE: Mutex<Option<Arc<Alone>>> = Mutex::new(None);

/// The planes `over` a present's picture by themselves, in the title's order, on a transparent picture of the back
/// buffer's `size` and `format`: what a frame generator is given as the interface alone, for it to lay over the
/// pictures it generates (`crate::xefg::HudPlane`). Premultiplied, as the planes are. `more` records what else lies
/// over the back buffer (the layer's own panels) into the same render target. Recorded into `list`; the picture is
/// left in [`ALONE_STATE`], and the caller holds it until the list has run.
///
/// None where the interface cannot be told by itself: no planes, an HDR10 back buffer (two bits of alpha are too few
/// for a translucent interface: the generator then tells it from the pictures, as without this), or nothing to draw
/// it with.
pub(crate) fn alone(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    over: &[(&ID3D12Resource, DXGI_FORMAT)],
    size: [u32; 2],
    format: DXGI_FORMAT,
    more: impl FnOnce(&ID3D12Resource),
) -> Option<Arc<Alone>> {
    if over.is_empty() || !matches!(format, DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM) {
        return None;
    }
    let alone = {
        let mut kept = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        match &*kept {
            Some(alone) if (alone.size, alone.format) == (size, format.0) => alone.clone(),
            _ => {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(size[0]),
                    Height: size[1],
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    ..Default::default()
                };
                let picture = crate::dlssfg::texture(&desc, ALONE_STATE)?;
                let alone = Arc::new(Alone { size, format: format.0, picture });
                *kept = Some(alone.clone());
                alone
            }
        }
    };
    let picture = &alone.picture;
    let drawing = D3D12_RESOURCE_STATE_RENDER_TARGET;
    // SAFETY: an open list of ours; the picture rests in ALONE_STATE between lists.
    unsafe { list.ResourceBarrier(&[crate::host::transition(picture, ALONE_STATE, drawing)]) };
    // The first covers the whole picture, in place of what the last frame left in it.
    let drawn = over.iter().enumerate().all(|(i, (plane, viewed))| {
        record(host, list, picture, size, format, plane, *viewed, i > 0)
    });
    if drawn {
        more(picture);
    }
    // SAFETY: as above.
    unsafe { list.ResourceBarrier(&[crate::host::transition(picture, drawing, ALONE_STATE)]) };
    drawn.then_some(alone)
}

/// The picture of [`alone`] goes: nothing generates with it now. A list still in flight holds its own reference.
pub(crate) fn forget_alone() {
    ALONE.lock().unwrap_or_else(|e| e.into_inner()).take();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A texture of one colour a render target can be cleared to, left readable by pixel shaders.
    unsafe fn filled(host: &crate::host::Host, list: &ID3D12GraphicsCommandList, size: [u32; 2], colour: [f32; 4]) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let target = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let texture = crate::dlssfg::texture(&desc, target).unwrap();
        // SAFETY: an open list and a live render target in that state.
        unsafe {
            list.ClearRenderTargetView(host.rtv(0, Some(&texture), None), &colour, None);
            list.ResourceBarrier(&[crate::host::transition(&texture, target, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE)]);
        }
        texture
    }

    /// The first pixel of what [`crate::capture::read_back`] copied.
    unsafe fn first(buffer: &ID3D12Resource) -> [u8; 4] {
        let mut at = std::ptr::null_mut();
        // SAFETY: a readback buffer the card is done with.
        unsafe {
            buffer.Map(0, None, Some(&mut at)).unwrap();
            at.cast::<[u8; 4]>().read()
        }
    }

    /// The interface alone laid over the scene gives the back buffer the planes are drawn into, as Intel's guide asks
    /// ("FinalColor.RGB = UIonly.RGB + (1 - UIonly.Alpha) * HUDlessColor.RGB"), and keeps nothing of the frame before.
    #[test]
    #[ignore = "requires a D3D12 device"]
    fn the_interface_alone_over_the_scene_is_the_picture_shown() {
        let host = crate::host::host().expect("a D3D12 device");
        let (size, format) = ([64, 36], DXGI_FORMAT_R8G8B8A8_UNORM);
        let list = host.new_list().unwrap();
        let l = &list.list;
        let (copy, read) = (D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
        // SAFETY: an open list; every resource lives until the card is through.
        unsafe {
            // The title's plane is of 4K over a smaller picture: two planes of twice the size.
            let map = filled(host, l, [128, 72], [0.1, 0.2, 0.3, 0.6]);
            let icon = filled(host, l, [128, 72], [0.25, 0.0, 0.1, 0.25]);
            let clear = filled(host, l, [128, 72], [0.0; 4]);
            let back = filled(host, l, size, [0.8, 0.4, 0.2, 1.0]);
            let mut read_of = |texture: &ID3D12Resource, state| {
                l.ResourceBarrier(&[crate::host::transition(texture, state, copy)]);
                let (buffer, _) = crate::capture::read_back(&host.device, l, texture).unwrap();
                l.ResourceBarrier(&[crate::host::transition(texture, copy, state)]);
                buffer
            };
            let over = [(&map, format), (&icon, format)];
            let alone_of = |over: &[(&ID3D12Resource, DXGI_FORMAT)], format| alone(host, l, over, size, format, |_| {});
            let own = alone_of(&over, format).expect("the interface alone");
            let both = read_of(&own.picture, ALONE_STATE);
            l.ResourceBarrier(&[crate::host::transition(&back, read, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
            for (plane, viewed) in over {
                assert!(record(host, l, &back, size, format, plane, viewed, true));
            }
            let shown = read_of(&back, D3D12_RESOURCE_STATE_RENDER_TARGET);
            let next = alone_of(&[(&clear, format)], format).expect("an empty interface");
            assert!(Arc::ptr_eq(&own, &next), "one picture for every frame");
            let empty = read_of(&next.picture, ALONE_STATE);
            assert!(alone_of(&[], format).is_none());
            assert!(alone_of(&over, DXGI_FORMAT_R10G10B10A2_UNORM).is_none());
            list.note_gpu_work();
            list.close();
            host.execute(&[&list]);
            crate::host::settle_for_fence();
            host.device.GetDeviceRemovedReason().expect("the card is still there");
            let (ui, shown) = (first(&both), first(&shown));
            let scene = [0.8f32, 0.4, 0.2];
            for i in 0..3 {
                let laid = f32::from(ui[i]) + (1.0 - f32::from(ui[3]) / 255.0) * scene[i] * 255.0;
                assert!((laid - f32::from(shown[i])).abs() <= 2.0, "{ui:?} over the scene is not {shown:?}");
            }
            assert!((f32::from(ui[3]) / 255.0 - (0.25 + 0.75 * 0.6)).abs() < 0.01, "{ui:?}");
            assert_eq!(first(&empty), [0; 4], "nothing is left of the frame before");
        }
    }

    #[test]
    fn a_picture_of_the_back_buffers_shape_fills_it_and_others_are_barred() {
        assert!(fit_viewport([3840, 2160], [2560, 1440]).is_none());
        assert!(fit_viewport([2560, 1440], [2560, 1440]).is_none());
        // 16:9 in 16:10: bars at the top and bottom.
        let vp = fit_viewport([1920, 1200], [2560, 1440]).unwrap();
        assert_eq!(vp.TopLeftX, 0.0);
        assert!((vp.Height - 1080.0).abs() < 0.5 && (vp.TopLeftY - 60.0).abs() < 0.5);
        // 16:9 in 21:9: bars at the sides.
        let vp = fit_viewport([3440, 1440], [2560, 1440]).unwrap();
        assert_eq!(vp.TopLeftY, 0.0);
        assert!((vp.Width - 2560.0).abs() < 0.5 && (vp.TopLeftX - 440.0).abs() < 0.5);
        assert!(fit_viewport([0, 1440], [2560, 1440]).is_none());
    }
}
