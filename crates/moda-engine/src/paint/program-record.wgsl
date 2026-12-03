// Same byte layout as SolidPathInstance; both kinds use the placement column.
struct PaintRecord {
    bounds: vec4f,
    opacity: vec4f,
    slot: u32, inputs: u32, clock: u32, depth: f32,
    clip: vec4f,
}
@group(1) @binding(0) var<storage,read> paths: array<PaintRecord>;
@group(1) @binding(1) var<storage,read> models: array<mat4x4f>;
