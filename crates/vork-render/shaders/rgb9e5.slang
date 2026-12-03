// RGB9E5 packs the auxiliary ambient irradiance; primary light retains FP32.
uint pack_rgb9e5(float3 value) {
    let c=clamp(value,float3(0.),float3(65408.));
    let peak=max(c.r,max(c.g,c.b));
    if (peak<exp2(-24.)) {return 0u;}
    var e=uint(clamp(floor(log2(peak))+16.,0.,31.));
    var scale=exp2(float(e)-24.);
    if (round(peak/scale)>=512. && e<31u) {e++;scale*=2.;}
    let m=uint3(round(c/scale));
    return min(m.r,511u)|(min(m.g,511u)<<9u)|(min(m.b,511u)<<18u)|(e<<27u);
}
float3 unpack_rgb9e5(uint p) {
    return float3(float(p&511u),float((p>>9u)&511u),float((p>>18u)&511u))*exp2(float(p>>27u)-24.);
}
