import vork;
import std.hair_bsdf;
Hair unpack_hair(float4 a,float4 b) {Hair h;h.absorption_coefficient=a.xyz;h.roughness=a.w;h.radial_roughness=b.x;h.coat=b.y;h.ior=b.z;h.offset=b.w;return h;}
public float strand_tt_density(float4 a,float4 b,float3 t,float3 n,float3 wo,float3 wi) {return hair_tt_density(unpack_hair(a,b),t,n,wo,wi);}
public float3 strand_direct(float4 a,float4 b,float3 t,float3 n,float3 wo,float3 wi,out float pdf) {return hair_evaluate(unpack_hair(a,b),t,n,wo,wi,pdf);}
public float3 strand_direct(float4 a,float4 b,float3 t,float3 n,float3 wo,float3 wi,out float pdf,out float reflection_pdf) {return hair_evaluate_with_order_pdf(unpack_hair(a,b),t,n,wo,wi,pdf,reflection_pdf);}
public float3 strand_world(float4 a,float4 b,float3 t,float3 n,float3 wo,float3 world) {return world*hair_uniform_world(unpack_hair(a,b),t,n,wo);}

public float3 strand_sample(float4 a,float4 b,float3 t,float3 n,float3 wo,float3 u,out float3 direction,out bool reflected,out float pdf) {
    let sample=hair_sample(unpack_hair(a,b),t,n,wo,u);
    direction=sample.direction;reflected=sample.order==0u;pdf=sample.pdf;
    return sample.response/max(sample.pdf,1e-20);
}

public float3 strand_neighbours(float4 a,float4 b,float3 t,float3 wo,float3 wi,float behind) {
    if (behind<=0.) {return float3(0.);}
    t=normalize(t);let so=clamp(dot(wo,t),-1.,1.);let si=clamp(dot(wi,t),-1.,1.);
    let vo=(wo-t*so)/sqrt(max(1.-so*so,1e-8));let vi=(wi-t*si)/sqrt(max(1.-si*si,1e-8));
    let phi=atan2(dot(t,cross(vo,vi)),dot(vo,vi));
    if (cos(phi)<=0.) {return float3(0.);}
    let m=hair_transport_moments(unpack_hair(a,b),sin(.5*(asin(so)-asin(si))));
    return hair_bundle_backscatter(m,behind,si,so,phi,float3(0.),float3(0.),false);
}
// Hemisphere-integrated forward energy of the same Chiang material. The retained
// field is a low-frequency beam approximation, independent of receiver colour.
public float3 strand_forward(float4 a,float4 b,float3 tangent,float3 incident) {
    return hair_transport_moments(unpack_hair(a,b),dot(normalize(tangent),incident)).forward;
}

public float3 strand_forward_at(float4 a,float4 b,float3 tangent,float3 normal,float3 outgoing) {
    return hair_forward_at(unpack_hair(a,b),tangent,normal,outgoing);
}
