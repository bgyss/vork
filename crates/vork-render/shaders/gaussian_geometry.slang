// Point attributes and analytic Gaussian intersections; no traversal state.
import hit_geometry;
import point_sphere;
import hit;
import variant;
import surface;
import vork_constants;
import std.gaussian_math;
import vork_sampling;
#ifndef VORK_ATTRIBUTES
#define VORK_ATTRIBUTES 0
#endif
public bool gaussian_geometry<G:IHitGeometry>(G g,uint instance) {
#ifdef VORK_NO_PROCEDURAL_HITS
    return false;
#else
    let kind=hit_geometry_kind<G>(g,instance_hit_record<G>(g,instance));
    return kind==REG_HIT_KIND_GAUSSIAN || kind==REG_HIT_KIND_SPHERE;
#endif
}
GaussianHit gaussian_intersection<G:IHitGeometry>(G g,uint record,uint primitive,float3 origin,float3 direction,float minimum,float maximum) {
    let buffer=g.word(record+REG_HIT_POINT_POSE);
    let at=g.word(record+REG_HIT_POINT_BASE)+primitive*g.word(record+REG_HIT_POINT_STRIDE);
    return gaussian_hit(hit_vec3<G>(g,buffer,at),hit_vec3<G>(g,buffer,at+4u),hit_vec4<G>(g,buffer,at+8u),asfloat(g.load(buffer,at+3u)),origin,direction,minimum,maximum,3.);
}
public uint2 gaussian_launch_source<G:IHitGeometry>(G g,uint instance,uint primitive,uint object) {
    let record=instance_hit_record<G>(g,instance);
    if(hit_geometry_kind<G>(g,record)!=REG_HIT_KIND_GAUSSIAN) return uint2(~0u);
    return uint2(object,primitive+g.word(record+REG_HIT_PRIMITIVE_START));
}
// Preserve per-(pixel,sample) identity and make each decision independent of
// native BVH traversal order. Ray coordinates distinguish continuation rays.
bool gaussian_accept<G:IHitGeometry>(G g,uint record,uint primitive,uint object,GaussianHit h,float3 origin,float3 direction,uint seed,uint2 launch_point) {
    if(object==launch_point.x && primitive+g.word(record+REG_HIT_PRIMITIVE_START)==launch_point.y) return false;
    // Fold the tuple in order: a commutative XOR would give swapped object /
    // point indices the same coin and bias overlapping captures.
    var hash=pixel_hash(seed);
    hash=pixel_hash(hash^object);
    hash=pixel_hash(hash^(primitive+g.word(record+REG_HIT_PRIMITIVE_START)));
    [unroll] for(uint i=0u;i<3u;i++) {hash=pixel_hash(hash^asuint(origin[i]));hash=pixel_hash(hash^asuint(direction[i]));}
    return h.found && float(hash>>8u)*(1./16777216.)<h.opacity;
}
// Return both boundaries of a sphere and the single stochastic capture of a splat.
// A pending exit is consumed before the caller advances its hardware candidate.
public bool next_point_hit<G:IHitGeometry>(G g,uint instance,uint primitive,uint object,float3 origin,float3 direction,
    float minimum,float maximum,float3 hash_origin,float3 hash_direction,uint seed,uint2 source,inout float pending,out float t) {
    if(pending>=0.) {t=pending;pending=-1.;return t<=maximum;}
    let record=instance_hit_record<G>(g,instance);
    let kind=hit_geometry_kind<G>(g,record);
    if(kind==REG_HIT_KIND_SPHERE) {
        let pose=point_pose<G>(g,record,primitive);
        return point_sphere_crossings(pose.xyz,pose.w,origin,direction,minimum,maximum,t,pending);
    }
    t=-1.;
    if(kind!=REG_HIT_KIND_GAUSSIAN) return false;
    let hit=gaussian_intersection(g,record,primitive,origin,direction,minimum,maximum);
    t=hit.t;
    return gaussian_accept(g,record,primitive,object,hit,hash_origin,hash_direction,seed,source);
}
public HitTriangle gaussian_local_triangle<G:IHitGeometry>(G g,uint instance,uint primitive,uint object,float3x4 world_to_object,float3 local) {
    let record=g.word(instance*REG_RAY_SLOT_WORDS+2u);let buffer=g.word(record+REG_HIT_POINT_POSE);
    let at=g.word(record+REG_HIT_POINT_BASE)+primitive*g.word(record+REG_HIT_POINT_STRIDE);
    HitTriangle t={};t.object=object;t.primitive_offset=g.word(record+REG_HIT_PRIMITIVE_START);t.normal_matrix=(float3x3)world_to_object;
    let sphere=hit_geometry_kind<G>(g,record)==REG_HIT_KIND_SPHERE;
    let attribute_buffer=g.word(record+REG_HIT_POINT_ATTRIBUTES);
    let attribute_at=g.word(record+REG_HIT_POINT_ATTRIBUTE_BASE)+primitive*g.word(record+REG_HIT_POINT_ATTRIBUTE_STRIDE);
    t.face=sphere ? normalize(local-hit_vec3<G>(g,buffer,at)) : gaussian_normal(hit_vec3<G>(g,buffer,at+4u),hit_vec4<G>(g,buffer,at+8u));
    HitCorner c={};c.POSITION=local;c.rest=c.POSITION;c.NORMAL=t.face;c.COLOR_0=sphere ? hit_vec4<G>(g,attribute_buffer,attribute_at+7u) : float4(1.);
    float4 rest_pose=0.;
    if(sphere) {
        rest_pose=sphere_rest_pose<G>(g,record,primitive);
        c.rest=rest_pose.xyz+rest_pose.w*t.face;
        c.TEXCOORD_0=point_sphere_uv(t.face);
    }
#if VORK_ATTRIBUTES > 0
    let offsets=g.word(record+REG_HIT_POINT_OFFSETS);
    [unroll] for(uint k=0u;k<VORK_ATTRIBUTES;k++) {
        let descriptor=g.load(offsets,k);var value=float4(0.);
        if(descriptor!=0xffffffffu) {
            let offset=descriptor&0xffffffu;let width=descriptor>>24u;
            [unroll] for(uint channel=0u;channel<4u;channel++) {if(channel<width) value[channel]=asfloat(g.load(attribute_buffer,attribute_at+offset+channel));}
        }
        c.attributes[k]=value;
    }
#endif
#ifdef VORK_MESH_SURFACE_CALLS
    // Vulkan instance indices use at most 24 bits. Carry geometry kind to the callable.
    t.instance=callable_instance(instance,sphere ? REG_HIT_KIND_SPHERE : REG_HIT_KIND_GAUSSIAN);
#endif
#ifdef VORK_HIT_ATTRIBUTE_TABLE
    // The high bit identifies packed point channels with per-slot width and offset.
    t.attribute_count=g.word(record+REG_HIT_POINT_CHANNELS);
    t.attribute_buffer=attribute_buffer|0x80000000u;
    t.attribute_corner=uint3(attribute_at,g.word(record+REG_HIT_POINT_OFFSETS),0u);
#endif
    t.c[0]=c;t.c[1]=c;t.c[2]=c;
    if(sphere) {
        // A tangent plane with its origin at the hit lets hit_coordinates
        // project the camera differentials exactly as for other surfaces.
        let radius=point_pose<G>(g,record,primitive).w;
        let n=t.face;
        let latitude_radius=length(n.xz);
        let longitude=latitude_radius>0. ? float3(-n.z,0.,n.x)/latitude_radius : float3(0.,0.,1.);
        let latitude=cross(n,longitude);
        t.c[1].POSITION+=radius*longitude;
        t.c[2].POSITION+=radius*latitude;
        t.c[1].rest+=rest_pose.w*longitude;
        t.c[2].rest+=rest_pose.w*latitude;
        // Longitude is continuous across the wrap and undefined at a pole.
        t.c[1].TEXCOORD_0.x+=latitude_radius>0. ? 1./(REG_TAU*latitude_radius) : 0.;
        t.c[2].TEXCOORD_0.y+=2./REG_TAU;
    }
    return t;
}

public HitTriangle gaussian_triangle<G:IHitGeometry>(G g,uint instance,uint primitive,uint object,float3x4 inverse,float3 world) {
    return gaussian_local_triangle<G>(g,instance,primitive,object,inverse,mul(inverse,float4(world,1.)));
}

public HitSurface gaussian_surface<V:IVariant,P:IProgram,G:IHitGeometry>(G g,uint instance,uint primitive,uint object,float3x4 inverse,float3 world,float3 direction,float2 pixel,Lobe lobe) {
    return triangle_surface<V,P>(gaussian_triangle<G>(g,instance,primitive,object,inverse,world),primitive,float2(0.),direction,pixel,lobe);
}
