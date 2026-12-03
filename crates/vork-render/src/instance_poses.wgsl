
struct Placement { local: mat4x4<f32>, indices: vec4<u32> }
struct Pose { worlds: array<mat4x4<f32>, 3>, flags: vec4<u32> }
@group(0) @binding(0) var<storage, read> placements: array<Placement>;
@group(0) @binding(1) var<storage, read> poses: array<Pose>;
@group(0) @binding(2) var<storage, read_write> objects: array<GpuObject>;

fn model(parent: mat4x4<f32>, local: mat4x4<f32>, hidden: u32) -> mat4x4<f32> {
    var m = parent * local;
    if hidden != 0u {
        m[0] = vec4<f32>(0.0);
        m[1] = vec4<f32>(0.0);
        m[2] = vec4<f32>(0.0);
    }
    return m;
}

fn affine(m: mat4x4<f32>) -> mat3x4<f32> {
    let t = transpose(m);
    return mat3x4<f32>(t[0], t[1], t[2]);
}

@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(num_workgroups) grid: vec3<u32>,
        @builtin(local_invocation_index) lane: u32) {
    let i = 64u * (group.y * grid.x + group.x) + lane;
    if i >= arrayLength(&placements) { return; }
    let row = placements[i];
    let pose = poses[row.indices.y];
    let id = row.indices.x;
    let current = model(pose.worlds[0], row.local, pose.flags.y);
    objects[id].model = affine(current);
    objects[id].previous_model = affine(model(pose.worlds[1], row.local, pose.flags.z));
    objects[id].next_model = affine(model(pose.worlds[2], row.local, pose.flags.w));
    var flags = pose.flags.x;
    if flags != 0u { flags |= row.indices.z; }
    objects[id].metadata.y = select(flags, 0u, determinant(current) == 0.0);
}
