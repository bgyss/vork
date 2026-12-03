// Blender 5.2.1 Principled Hair, Chiang sockets.
// Defaults audited from Blender 5.2.1 9e2066aef7ef; the Inputs initializers below own the socket contract.
import vork;
import std.hair_bsdf;
import vork_sampling;
enum HairParametrization { Color, Melanin, Absorption };
struct Inputs {
    HairParametrization parametrization = HairParametrization::Color;
#ifdef STD_ATTRIBUTE_color
    Attribute<float3> color;
#else
    float3 color = float3(0.017513,0.005763,0.002059);
#endif
    // Renderer-owned fields for the image component of the color binding.
    Image bound_color_image;
    uint bound_color_channel = 5;
    float melanin = 0.8;
    float melanin_redness = 1.0;
    float3 tint = float3(1.0);
    float3 absorption_coefficient = float3(0.245531,0.52,1.365);
    float roughness = 0.3;
    float radial_roughness = 0.3;
    float coat = 0.0;
    float ior = 1.55;
    float offset = 0.034906585;
    float random_roughness = 0.0;
    float random_color = 0.0;
    // The out-of-range initializer denotes the unbound Hair Info Random socket.
    [InputRange(0., 1., true, true)] float random = -1.0; // Unbound: An unbound input supplies a stable per-strand random value.
};
Hair chiang(ShadingContext ctx, Inputs i, float3 color) {
    // primitive_id is the source curve ordinal, unchanged by tube tessellation,
    // camera/sample identity, instance transforms, or cache reloads.
    let random=(i.random_color==0. && i.random_roughness==0.)
        ? 0.
        : (i.random<0. ? float(pixel_hash(ctx.primitive_id+1u)>>8u)*(1./16777216.) : i.random);
    if (int(i.parametrization) == int(HairParametrization::Melanin))
        return principled_hair_melanin(i.melanin,i.melanin_redness,i.tint,
            i.roughness,i.radial_roughness,i.coat,i.ior,i.offset,
            i.random_color,i.random_roughness,random);
    let factor=1.+(2.*clamp(random,0.,1.)-1.)*clamp(i.random_roughness,0.,1.);
    if (int(i.parametrization) == int(HairParametrization::Absorption))
        return principled_hair_absorption(i.absorption_coefficient,
            clamp(i.roughness*factor,0.,1.),clamp(i.radial_roughness*factor,0.,1.),
            i.coat,i.ior,i.offset);
    return principled_hair(color,clamp(i.roughness*factor,0.,1.),
                          clamp(i.radial_roughness*factor,0.,1.),i.coat,i.ior,i.offset);
}

Hair surface(ShadingContext ctx, Inputs i) {
#ifdef STD_ATTRIBUTE_color
    let color=read_attribute(i.color,ctx).value;
#else
    let color=i.color;
#endif
    var product=color;
    if (i.bound_color_channel<=4u) {
        let texel=sample(i.bound_color_image,ctx.TEXCOORD_0,ctx);
        product*=select(i.bound_color_channel==4u,texel.rgb,float3(texel[min(i.bound_color_channel,3u)]));
    }
    var h=chiang(ctx,i,product);
    // Retain Color for custom diffuse consumers; physical scattering uses absorption.
    h.color=max(product,float3(0.));
    h.scattering = true;
    return h;
}
