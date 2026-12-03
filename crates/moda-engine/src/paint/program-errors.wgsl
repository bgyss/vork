fn nonFinitePathPaint(paint: vec4f) -> bool {
    return any((bitcast<vec4u>(paint) & vec4u(0x7f800000u)) == vec4u(0x7f800000u));
}

fn recordPathPaintError(site: u32, stroke: bool, inputs: u32) {
    // Elect one failing fragment. Only its material accompanies its node and band.
    let code = 1u + 2u * site + u32(stroke);
    loop {
        let elected = atomicCompareExchangeWeak(&paintError[0], 0u, code);
        if elected.exchanged { atomicStore(&paintError[1], inputs); break; }
        if elected.old_value != 0u { break; }
    }
}

fn checkedPathPaint(paint: vec4f, site: u32, stroke: bool, inputs: u32) -> vec4f {
    if nonFinitePathPaint(paint) {
        recordPathPaintError(site, stroke, inputs);
        return vec4f(0);
    }
    return paint;
}
