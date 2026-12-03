public float3 spectral_basis(float nm) {
    // Extrapolate the RGB basis outside visible wavelengths for authored wavelength mappings.
    // This is an explicit synthetic spectrum, not inferred UV/IR material data.
    if(nm<=0.) return float3(0.);
    // RGB primary partition, white is flat. Positive and bounded for reflectance.
    // Smooth transitions, not an emission-only RGB colour filter.
    let r=smoothstep(550.,620.,nm);let b=1.-smoothstep(450.,510.,nm);let g=1.-r-b;
    return float3(r,g,b);
}
public float3 spectral_reflectance(float3 rgb,float nm) {
    return nm>0. ? float3(dot(max(rgb,float3(0.)),spectral_basis(nm))) : rgb;
}
