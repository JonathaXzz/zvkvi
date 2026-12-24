//! The "empty" top level on a card: it is walked to the end, and no ray of the title's lengths hits it.

use super::*;

/// 256 groups of 64 rays from all over a map of 16 km, in every direction, each traced in the three ways the title's
/// programs do. Counts what was hit and what was walked to its end.
const HLSL: &str = r#"
RaytracingAccelerationStructure scene : register(t0);
RWByteAddressBuffer counts : register(u0);
uint next(inout uint s) { s ^= s << 13; s ^= s >> 17; s ^= s << 5; return s; }
float unit(inout uint s) { return (next(s) & 0xffffff) / 16777216.0; }
void count(uint status) {
    uint was;
    counts.InterlockedAdd(status == COMMITTED_NOTHING ? 4u : 0u, 1u, was);
}
template<uint FLAGS> void shoot(RayDesc ray) {
    RayQuery<FLAGS> q;
    q.TraceRayInline(scene, 0, 0xff, ray);
    while (q.Proceed()) {}
    count(q.CommittedStatus());
}
[RootSignature("SRV(t0), UAV(u0)")] [numthreads(64, 1, 1)] void main(uint i : SV_DispatchThreadID) {
    uint s = i * 747796405 + 2891336453;
    RayDesc ray;
    ray.Origin = (float3(unit(s), unit(s), unit(s)) - 0.5) * float3(16000, 16000, 2000);
    float z = unit(s) * 2 - 1, a = unit(s) * 6.2831853;
    ray.Direction = float3(sqrt(1 - z * z) * float2(cos(a), sin(a)), z);
    ray.TMin = 0.01;
    ray.TMax = 10000;
    shoot<RAY_FLAG_NONE>(ray);
    shoot<RAY_FLAG_FORCE_OPAQUE | RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH>(ray);
    shoot<RAY_FLAG_CULL_BACK_FACING_TRIANGLES | RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES>(ray);
}
"#;

#[test]
#[ignore = "requires a D3D12 adapter with ray tracing, and DXC naming a dxc.exe"]
fn no_ray_hits_the_empty_top_level() {
    let host = host().expect("a D3D12 device");
    let device = host.device.cast::<ID3D12Device5>().unwrap();
    let (top, bottom) = make_empty(host, &device).expect("the empty top level");
    assert!(bottom.is_some());
    let dxc = std::env::var_os("DXC").expect("DXC names a dxc.exe with its dxil.dll");
    let file = |what: &str| std::env::temp_dir().join(format!("larp-empty-top-{}.{what}", std::process::id()));
    std::fs::write(file("hlsl"), HLSL).unwrap();
    let run = std::process::Command::new(dxc)
        .args(["-nologo", "-HV", "2021", "-T", "cs_6_5", "-E", "main", "-Fo"])
        .arg(file("dxil"))
        .arg(file("hlsl"))
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let code = std::fs::read(file("dxil")).unwrap();
    for what in ["hlsl", "dxil"] {
        std::fs::remove_file(file(what)).unwrap();
    }
    let (counts, data) = host.shared_buffer(crate::hostmem::Pool::RayTracing, 256).unwrap();
    let list = host.new_list().unwrap();
    // SAFETY: plain creation, the code alive through it; an open list, whose objects live until the card is through.
    unsafe {
        let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &code).unwrap();
        let pipeline: ID3D12PipelineState = host
            .device
            .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            })
            .unwrap();
        list.list.SetPipelineState(&pipeline);
        list.list.SetComputeRootSignature(&root);
        list.list.SetComputeRootShaderResourceView(0, top.GetGPUVirtualAddress());
        list.list.SetComputeRootUnorderedAccessView(1, counts.GetGPUVirtualAddress());
        list.list.Dispatch(256, 1, 1);
        list.note_gpu_work();
        list.close();
        host.execute(&[&list]);
        crate::host::settle_for_fence();
        host.device.GetDeviceRemovedReason().expect("the card is still there");
        let [hit, missed] = data.cast::<[u32; 2]>().read_volatile();
        assert_eq!((hit, missed), (0, 256 * 64 * 3));
    }
}
