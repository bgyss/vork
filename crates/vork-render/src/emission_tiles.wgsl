// One workgroup reduces the trilinear support of one tile. The source is
// the staged dense material table after every retained span has been copied.
struct Field { dims: vec3<u32>, width: u32, first: u32, channels: u32, padding: vec2<u32> }
@group(0) @binding(0) var<storage, read> words: array<u32>;
@group(0) @binding(1) var<storage, read_write> ranges: array<vec2<f32>>;
@group(0) @binding(2) var<uniform> field: Field;
var<workgroup> minima: array<f32, 64>;
var<workgroup> maxima: array<f32, 64>;
@compute @workgroup_size(64)
fn reduce(@builtin(local_invocation_index) lane: u32, @builtin(workgroup_id) tile: vec3<u32>,
          @builtin(num_workgroups) groups: vec3<u32>) {
    let origin = tile * field.width;
    let lo = max(origin, vec3<u32>(1u)) - 1u;
    let hi = min(origin + field.width + 1u, field.dims);
    let size = hi - lo;
    let count = size.x * size.y * size.z * field.channels;
    var lower = bitcast<f32>(0x7f800000u);
    var upper = -lower;
    for (var i = lane; i < count; i += 64u) {
        let cell = i / field.channels;
        let p = lo + vec3<u32>(cell % size.x, cell / size.x % size.y, cell / size.x / size.y);
        let index = p.x + field.dims.x * (p.y + field.dims.y * p.z);
        let value = bitcast<f32>(words[field.first + index * field.channels + i % field.channels]);
        lower = min(lower, value);
        upper = max(upper, value);
    }
    minima[lane] = lower;
    maxima[lane] = upper;
    for (var step = 32u; step > 0u; step /= 2u) {
        workgroupBarrier();
        if (lane < step) {
            minima[lane] = min(minima[lane], minima[lane + step]);
            maxima[lane] = max(maxima[lane], maxima[lane + step]);
        }
    }
    if (lane == 0u) {
        ranges[tile.x + groups.x * (tile.y + groups.y * tile.z)] = vec2<f32>(minima[0], maxima[0]);
    }
}
