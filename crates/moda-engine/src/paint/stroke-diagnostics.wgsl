@group(0) @binding(0) var errorsByPixel: texture_2d<f32>;
@group(2) @binding(0) var<storage, read_write> paintError: array<atomic<u32>, 2>;

struct DiagnosticVertex {
    @builtin(position) pixel: vec4f,
    @location(0) @interpolate(flat) instance: u32,
}

@vertex fn diagnosticVertex(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> DiagnosticVertex {
    let corners = array(vec2f(-1., -1.), vec2f(3., -1.), vec2f(-1., 3.));
    return DiagnosticVertex(vec4f(corners[vertex], 0., 1.), instance);
}

@fragment fn reportStrokeError(v: DiagnosticVertex) {
    // An MSAA resolve is positive if any winning sample returned a non-finite color.
    if textureLoad(errorsByPixel, vec2i(v.pixel.xy), 0).r > 0. {
        let path = paths[v.instance];
        recordPathPaintError(bitcast<u32>(path.opacity.z), true, path.inputs);
    }
}
