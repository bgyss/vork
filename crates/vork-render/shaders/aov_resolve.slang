import vork_prelude;

struct AovResolve {
    uint2 size;
    uint2 inner;
    uint count;
    uint plane;
    uint2 reserved;
};

[[vk::binding(0,0)]] ConstantBuffer<Frame> frame : register(b0);
[[vk::binding(1,0)]] RWStructuredBuffer<uint> pixels : register(u1);
[[vk::binding(2,0)]] StructuredBuffer<float4> aovs : register(t2);
[[vk::binding(3,0)]] ConstantBuffer<AovResolve> resolve : register(b3);

[shader("compute")]
[numthreads(8,8,1)]
void aov_accumulate(uint3 id : SV_DispatchThreadID) {
    let size = resolve.size;
    if (id.x >= size.x || id.y >= size.y) return;
    let pixel = id.y * size.x + id.x;
    let weight = 1. / frame.temporal.y;
    let p = min(uint2((float2(id.xy) + .5) * float2(resolve.inner) / float2(size)), resolve.inner - 1u);
    for (uint i = 0u; i < resolve.count; i++) {
        let v = aovs[(p.y * resolve.inner.x + p.x) * resolve.count + i];
        for (uint c = 0u; c < 4u; c++) {
            let at = (resolve.plane + i * 4u + c) * (size.x * size.y) + pixel;
            let old = frame.temporal.x == 0. ? 0. : asfloat(pixels[at]);
            pixels[at] = asuint(old + v[c] * weight);
        }
    }
}
