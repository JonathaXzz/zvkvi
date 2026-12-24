//! A title list whose host list ends before every draw and dispatch (`crate::shortsends`) does what it does in one
//! piece: the same calls are recorded both ways, run on the card, and what they leave is compared.

use std::sync::Arc;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32_TYPELESS, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::wait_tests::{DIRECT, GuestWords, check_runs_once, list, queue, submit};
use super::{List, This, UAV_BARRIER, set_pipeline, state};
use crate::host::wait_test_support::finish_constant_copies;
use crate::host::{Host, StepFrom, host};
use crate::hostmem::Pool;
use crate::pipeline::host::{HostPipeline, RectMode};

const WORDS: usize = 256;
/// The place of the view of [`WORDS`] in the title's heap.
const SLOT: usize = 7;

const HLSL: &str = r#"
#define ROOT "RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED)"
RWByteAddressBuffer words() { return ResourceDescriptorHeap[7]; }

[RootSignature(ROOT)] [numthreads(1, 1, 1)] void clear() {
    words().Store(0, 1);
    for (uint i = 1; i < 256; i++) words().Store(4 * i, 0);
}
[RootSignature(ROOT)] [numthreads(1, 1, 1)] void one() { words().Store(0, words().Load(0) * 31 + 7); }
[RootSignature(ROOT)] [numthreads(1, 1, 1)] void two() { words().Store(0, words().Load(0) * 17 + 3); }

[RootSignature(ROOT)] float4 vertex(uint i : SV_VertexID) : SV_Position {
    return float4(i == 1 ? 3 : -1, i == 2 ? -3 : 1, 0.5, 1);
}
// What each pixel adds depends on the word every command before it changed.
void pixel(float4 at : SV_Position) {
    uint x = at.x, y = at.y, was;
    words().InterlockedAdd(4 + 4 * ((y * 16 + x) % 255), (words().Load(0) & 0xffff) + x * 3 + y, was);
}
"#;

fn compiled(entry: &str, target: &str) -> Vec<u8> {
    let dxc = std::env::var_os("DXC").expect("DXC names a dxc.exe with its dxil.dll");
    let file = |what: &str| std::env::temp_dir().join(format!("larp-short-{}-{entry}.{what}", std::process::id()));
    std::fs::write(file("hlsl"), HLSL).unwrap();
    let mut dxc = std::process::Command::new(dxc);
    let run = dxc.args(["-nologo", "-T", target, "-E", entry, "-Fo"]).arg(file("dxil")).arg(file("hlsl")).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let code = std::fs::read(file("dxil")).unwrap();
    for what in ["hlsl", "dxil"] {
        std::fs::remove_file(file(what)).unwrap();
    }
    code
}

fn bytecode(code: &[u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() }
}

fn title_pipeline(compute: bool, pso: ID3D12PipelineState, root: ID3D12RootSignature) -> This {
    crate::pipeline::of_host(HostPipeline {
        compute,
        mesh: false,
        pso_unk: pso.cast().ok(),
        root_unk: root.cast().ok(),
        pso,
        root,
        stages: Vec::new(),
        slots: 0,
        inputs: Arc::from([]),
        input_ranges: [(0, 0); 32],
        rects: RectMode::None,
        name: "test".into(),
        state: String::new(),
        samples: 1,
        sample_mask: u32::MAX,
        quad_stage: false,
        card_name: Default::default(),
        group_base: None,
    })
}

fn dispatched(host: &Host, entry: &str) -> This {
    let code = compiled(entry, "cs_6_6");
    // SAFETY: plain creation; the code lives through the calls.
    unsafe {
        let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &code).unwrap();
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: bytecode(&code),
            ..Default::default()
        };
        title_pipeline(true, host.device.CreateComputePipelineState(&desc).unwrap(), root)
    }
}

fn drawn(host: &Host) -> This {
    let (vertex, pixel) = (compiled("vertex", "vs_6_6"), compiled("pixel", "ps_6_6"));
    let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        VS: bytecode(&vertex),
        PS: bytecode(&pixel),
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, ..Default::default() },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    desc.BlendState.RenderTarget[0].RenderTargetWriteMask = 0xf;
    // SAFETY: as above.
    unsafe {
        let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &vertex).unwrap();
        desc.pRootSignature = std::mem::transmute_copy(&root);
        title_pipeline(false, host.device.CreateGraphicsPipelineState(&desc).unwrap(), root)
    }
}

/// The words of `buffer` once the card has run what it was given.
fn read(host: &Host, buffer: &ID3D12Resource) -> Vec<u32> {
    let bytes = 4 * WORDS as u64;
    let list = host.new_list().unwrap();
    // SAFETY: an open list; the buffers live until the fence is reached.
    unsafe {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..buffer.GetDesc() };
        let mut back: Option<ID3D12Resource> = None;
        host.device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)
            .unwrap();
        let back = back.unwrap();
        list.list.CopyBufferRegion(&back, 0, buffer, 0, bytes);
        finish_constant_copies(host, &list, crate::queues::GRAPHICS);
        let mut at = std::ptr::null_mut();
        back.Map(0, None, Some(&mut at)).unwrap();
        std::slice::from_raw_parts(at.cast::<u32>(), WORDS).to_vec()
    }
}

#[test]
#[ignore = "requires a D3D12 adapter with enhanced barriers, and DXC naming a dxc.exe"]
fn a_list_ended_before_every_command_does_what_it_does_whole() {
    let host = host().expect("a D3D12 device with enhanced barriers");
    let (clear, one, two) = (dispatched(host, "clear"), dispatched(host, "one"), dispatched(host, "two"));
    let draw = drawn(host);
    let heap = crate::descriptor::test_view_heap();
    let heap_at: This = std::ptr::from_ref(heap.as_ref()).cast();
    let queue = queue(DIRECT);
    static RAN: [GuestWords; 6] = [const { GuestWords::new(0) }; 6];
    let mut left = Vec::new();
    for (i, ran) in RAN.iter().enumerate() {
        let (newer, cut) = (i / 2 == 1, i % 2 == 1);
        let buffer = host.uav_buffer(Pool::Diagnostics, 4 * WORDS as u64).unwrap();
        // SAFETY: a slot of the title's heap, whose host side is made here.
        unsafe {
            let shown = &heap.host().unwrap().heap;
            let step = host.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: shown.GetCPUDescriptorHandleForHeapStart().ptr + SLOT * step };
            let view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV { NumElements: WORDS as u32, Flags: D3D12_BUFFER_UAV_FLAG_RAW, ..Default::default() },
                },
            };
            host.device.CreateUnorderedAccessView(&buffer, None, Some(&view), at);
        }
        crate::shortsends::every(cut);
        let list = list(DIRECT, newer);
        let at = list.0;
        state::heaps(at, 1, &heap_at);
        // What the calls should leave of the word that each command changes.
        let mut word = 1u32;
        let commands = std::cell::Cell::new(0);
        let dispatch = |pipeline: This| {
            set_pipeline(at, pipeline);
            state::dispatch(at, 1, 1, 1);
            super::barrier(at, 1, &UAV_BARRIER);
            commands.set(commands.get() + 1);
        };
        dispatch(clear);
        let view = |k: u32| D3D12_VIEWPORT { Width: (4 + k % 9) as f32, Height: (3 + k % 5) as f32, MaxDepth: 1.0, ..Default::default() };
        let rect = |k: u32| RECT { left: (k % 3) as i32, top: (k % 2) as i32, right: (5 + k % 7) as i32, bottom: 8 };
        state::topology(at, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST.0 as u32);
        state::viewports(at, 1, &view(0));
        state::scissors(at, 1, &rect(0));
        for k in 1..60u32 {
            // Now one of the two is set, now the other, now neither: what was set before holds.
            match k % 4 {
                1 => state::viewports(at, 1, &view(k)),
                2 => state::scissors(at, 1, &rect(k)),
                _ => {}
            }
            if k % 3 == 0 {
                dispatch(two);
                word = word.wrapping_mul(17).wrapping_add(3);
            } else {
                dispatch(one);
                word = word.wrapping_mul(31).wrapping_add(7);
            }
            if k % 5 != 0 {
                set_pipeline(at, draw);
                state::draw(at, 3, 1, 0, 0);
                super::barrier(at, 1, &UAV_BARRIER);
                commands.set(commands.get() + 1);
            }
        }
        let commands = commands.get();
        // SAFETY: the test's list, recorded on this thread.
        let parts = 1 + unsafe { (*at.cast::<List>()).earlier.len() };
        crate::shortsends::every(false);
        assert_eq!(parts, if cut { commands } else { 1 }, "the host lists of {commands} commands");
        ran.increment_after(&list);
        submit(&queue, &list);
        check_runs_once(host, ran, if cut { "a list for each command" } else { "one list" });
        let words = read(host, &buffer);
        assert_eq!(words[0], word, "every dispatch ran, in order");
        assert!(words[1..].iter().filter(|w| **w != 0).count() > 60, "the draws ran");
        left.push(words);
        println!("{commands} commands in {parts} host lists: the word is {word:#x}");
    }
    assert!(left.windows(2).all(|two| two[0] == two[1]), "the same calls leave the same words");
}

/// A fill that the list's close makes is not made where the list only ends for another to go on.
#[test]
#[ignore = "requires a D3D12 adapter with enhanced barriers"]
fn fills_held_for_the_close_go_on_with_the_list() {
    let host = host().expect("a D3D12 device with enhanced barriers");
    const PAGE: usize = 0x10000;
    let source = Box::leak(vec![1u8; 2 * PAGE].into_boxed_slice());
    let at = (source.as_ptr() as usize).next_multiple_of(PAGE);
    crate::regions::reserved(at, PAGE, 0x2000, 0, 0x8404, false);
    assert!(crate::regions::in_execute_read(at, 256));
    let write = |value: u8| {
        // SAFETY: the test's own bytes.
        unsafe { (at as *mut u8).write_bytes(value, 256) };
    };
    let (first, next) = (host.new_list().unwrap(), host.new_list().unwrap());
    let to = {
        let (_, _, _, to) = first.scratch_view(256).unwrap();
        first.defer_fill(to, at as *const u8, 256, StepFrom::FillTable);
        to
    };
    // SAFETY: mapped memory of `first`, which lives past the reads.
    let filled = || unsafe { std::slice::from_raw_parts(to, 256) };
    write(2);
    first.fills_go_on(&next);
    first.close();
    write(3);
    assert!(filled().iter().all(|b| *b != 2 && *b != 3));
    next.close();
    assert!(filled().iter().all(|b| *b == 3));
}
