@group(3) @binding(0) var<storage,read> materialWords: array<u32>;
@group(3) @binding(1) var<storage,read_write> paintError: array<atomic<u32>,2>;
fn vork_material_word(i: u32) -> u32 { return materialWords[i]; }

fn evaluatePathPaint(PAINT_ARG_local: vec2f, PAINT_ARG_bounds: vec4f, PAINT_ARG_strokeUV: vec2f, PAINT_ARG_crossesSeam: bool, PAINT_ARG_stroke: bool, PAINT_ARG_clock: u32, PAINT_ARG_inputs: u32) -> vec4f {
    let PAINT_ARG_extent = PAINT_ARG_bounds.zw;
    let PAINT_ARG_uv = select(vec2f(0.5), (PAINT_ARG_local - PAINT_ARG_bounds.xy) / select(vec2f(1), PAINT_ARG_extent, PAINT_ARG_extent != vec2f(0)), PAINT_ARG_extent != vec2f(0));
    let PAINT_ARG_along = decodeStrokeAlong(PAINT_ARG_strokeUV.x, PAINT_ARG_crossesSeam);
    return PAINT_ENTRY(PAINT_ARG_local, PAINT_ARG_uv, select(vec2f(0), vec2f(PAINT_ARG_along, PAINT_ARG_strokeUV.y), PAINT_ARG_stroke), bitcast<f32>(materialWords[PAINT_ARG_clock]), PAINT_ARG_inputs, vec4f(0), 0u, 0u, 0u, 0u, 0u, vec2f(0.5));
}
