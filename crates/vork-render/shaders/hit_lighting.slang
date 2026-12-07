import loop_bound;
import curve_candidate;
#ifdef VORK_NATIVE_CURVES
import curve_geometry;
#ifdef VORK_METAL_CURVES
import curve_query;
#endif
#endif
import material;
// Outgoing radiance at ray hits the camera cannot see (ray GI, ray reflections,
// probe rays) uses the same analytic surface radiance as forward shading.
import vork_constants;
import frame;
import closure;
import variant;
import openpbr_core;
import bsdf;
import vork_ray_alpha;
import vork_ray_visibility;
import vork_ray_sampling;
import surface;
import surface_lighting;
import vork_sampling;
import hit;
import ray_coverage;
import shadow_coverage;
import emitter_mesh;
import light_connection;
import emitter;
import vork_prelude;
import vork_visibility;

RasterShadowVisibility hit_shadow_direction<P:IProgram,G:IHitGeometry,V:IVariant=Unspecialized>(G g,RaytracingAccelerationStructure scene,StructuredBuffer<uint> words,uint i,float3 world,float3 normal,float3 position_error,float3 direction,float distance,uint index,uint count,bool retained=false) {
    let ray_flags=lights[i].shadow_offsets[REG_LIGHT_RAY_WORD];
    if ((ray_flags&REG_LIGHT_RAY_SHADOWED)==0u) {return RasterShadowVisibility(float3(1.));}
    let origin=ray_origin(world,normal,direction,position_error);
    let all_casters=(ray_flags&REG_LIGHT_RAY_SHADOWED_BY_ALL)!=0u;
    let groups=lights[i].shadow_offsets[REG_LIGHT_RAY_LINK_WORD];
    RayDesc ray;ray.Origin=origin;ray.Direction=direction;ray.TMin=0.;ray.TMax=max(distance-length(origin-world),0.);
    var result=field_shadow_transmittance<P,G,V>(g,words,ray,groups,all_casters,index);
    // Use the same installed opacity/link proof as primary connections. No
    // candidate closure or containment evaluation is needed for opaque casters.
    if((ray_flags&REG_LIGHT_RAY_OPAQUE)!=0u) {
        return opaque_shadow_hit(scene,origin,direction,ray.TMax,REG_RAY_SHADOW) ? RasterShadowVisibility(float3(0.)) : result;
    }
#ifdef VORK_METAL_CURVES
    MetalCurveQuery query;
#else
    RayQuery<RAY_FLAG_NONE> query;
#endif
    query.TraceRayInline(scene,RAY_FLAG_FORCE_NON_OPAQUE,REG_RAY_SHADOW,ray);
    float2 pending=float2(ray.TMax,0.);
    RayIntersection candidate;
    for(uint trips=0u;pending.x<ray.TMax || query.Proceed();trips++) {
        if(loop_exhausted(trips,REG_RAY_QUERY_CROSSING_ALLOWANCE,REG_LOOP_SITE_HIT_SHADOW)) return RasterShadowVisibility(float3(0.));
        float candidate_distance;
        if (!next_surface_crossing(g,scene,query,REG_RAY_SHADOW,ray,pending,candidate,candidate_distance)) continue;
        if (!all_casters && !links_intersect(objects[candidate.instance_custom_data].metadata.x,groups)) {continue;}
#ifdef VORK_NO_CONNECTION_TRANSMISSION
        // Scalar coverage is sufficient once installed closure proofs exclude
        // transmission. Keep half-open ownership for fractional shared edges.
        let inverse=query.CandidateWorldToObject3x4();
#ifdef VORK_NATIVE_CURVES
        if (candidate.barycentrics.x == -2.) {
            result.attenuate(shadow_candidate_transmittance<P,G,false,true,V>(g,scene,words,candidate,inverse,ray,candidate_distance,select(retained,float2(0.),frame.lens.zw),index));
        } else {
#endif
        if(!connection_owns_hit<G>(g,candidate,inverse,ray.Direction)) {continue;}
        result.attenuate(RasterShadowVisibility(float3(1.-candidate_coverage<P,G>(g,words,candidate,inverse,ray.Direction,select(retained,float2(0.),frame.lens.zw)))));
#ifdef VORK_NATIVE_CURVES
        }
#endif
#else
        result.attenuate(shadow_candidate_transmittance<P,G,false,true,V>(g,scene,words,candidate,query.CandidateWorldToObject3x4(),ray,candidate_distance,select(retained,float2(0.),frame.lens.zw),index));
#endif
        if (!any(result.diffuse>float3(0.))) {return RasterShadowVisibility(float3(0.));}
    }
    result.attenuate(RasterShadowVisibility(shadow_contained_transmittance<P,G,V>(g,scene,words,ray,all_casters,groups,select(retained,float2(0.),frame.lens.zw),index)));
    return result;
}
// World radiance along a ray that escapes the scene, before exposure (diffuse rays).
float3 world_radiance(float3 direction) {
    if ((frame.environment_links.x&REG_RAY_DIFFUSE)==0u) {return float3(0.);}
    var radiance=frame.radiance.xyz;
    if (frame.environment.x>0.) {
        radiance+=frame.environment.x*frame.environment.y*frame.environment_color.rgb*env_specular.SampleLevel(env_sampler,environment_uv(direction,frame.environment_rotation),0.).rgb;
    }
    return radiance;
}
// The prefiltered World assumes an open hemisphere. At an unseen hit, one
// cosine direction from the shading closure tests whether the World is
// actually reached. Its radiance replaces the open-hemisphere diffuse baseline.
// Probe kernels keep their captured irradiance, which is already occluded.
float4 hit_visible_world<P:IProgram,G:IHitGeometry>(G g,RaytracingAccelerationStructure scene,StructuredBuffer<uint> words,HitSurface h,float2 u,float2 footprint) {
#ifndef VORK_PROBES
    if((frame.environment_links.x&REG_RAY_DIFFUSE)!=0u &&
       light_receives(frame.environment_links.x,frame.environment_links.y,objects[h.v.object].metadata.x) &&
       (frame.environment.x>0. || any(frame.radiance.xyz!=float3(0.))) && !h.s.is_hair) {
        let disk=ray_concentric_disk(u);
        let direction=mul(float3(disk,sqrt(max(0.,1.-dot(disk,disk)))),ray_basis(h.s.closure.geometry_normal));
        RayDesc ray;
        ray.Origin=ray_origin(h.v.world,h.face,direction,surface_position_error(h.v.object,h.v.world));
        ray.Direction=direction;ray.TMin=0.;ray.TMax=REG_FP32_MAX;
        if(dot(h.face,direction)<=0. || diffuse_ray_occluded<P,G>(g,scene,words,ray,REG_RAY_DIFFUSE,footprint))
            return float4(0.,0.,0.,1.);
        return float4(world_radiance(direction),1.);
    }
#endif
    return float4(0.);
}
float hit_glossy_visibility<P:IProgram,G:IHitGeometry>(G g,RaytracingAccelerationStructure scene,StructuredBuffer<uint> words,float3 world,float3 face,float3 error,float3 direction,float2 footprint) {
    RayDesc ray;
    ray.Origin=ray_origin(world,face,direction,error);
    ray.Direction=direction;ray.TMin=0.;ray.TMax=REG_FP32_MAX;
    return dot(face,direction)>0. && !diffuse_ray_occluded<P,G>(g,scene,words,ray,REG_RAY_SPECULAR,footprint) ? 1. : 0.;
}
interface IHitWorld {
    float2 glossy_footprint();
    float3 color(HitSurface hit,Response response,float exposure);
}
struct BaselineHitWorld : IHitWorld {
    float2 glossy_footprint() {return float2(-1.);}
    float3 color(HitSurface hit,Response response,float exposure) {return response.color;}
};
float3 traced_hit_world_color<P:IProgram,G:IHitGeometry>(G geometry,RaytracingAccelerationStructure scene,StructuredBuffer<uint> words,HitSurface hit,Response response,float exposure,float2 sample,float2 footprint) {
    let visible=hit_visible_world<P,G>(geometry,scene,words,hit,sample,footprint);
    var result=response.color;
    if(visible.w>0.) result+=response.diffuse*visible.xyz*exposure-response.baseline.diffuse;
    // A diffuse continuation can still evaluate glossy World in its pre-hook response.
    // Locally captured glossy radiance already accounts for visibility.
    if(!hit.s.is_hair) {
        let base=response.baseline.glossy_world_base;
        let coat=response.baseline.glossy_world_coat;
        let has_base=any(base!=float3(0.));
        let has_coat=any(coat!=float3(0.));
        let base_mirror=reflect(-hit.s.view,hit.s.closure.geometry_normal);
        let coat_mirror=reflect(-hit.s.view,hit.s.closure.geometry_coat_normal);
        float base_visibility=1.;
        if(has_base) {
            base_visibility=hit_glossy_visibility<P,G>(geometry,scene,words,hit.v.world,hit.face,surface_position_error(hit.v.object,hit.v.world),base_mirror,footprint);
            result-=base*(1.-base_visibility);
        }
        if(has_coat) {
            var coat_visibility=base_visibility;
            if(!has_base || any(base_mirror!=coat_mirror)) {
                coat_visibility=hit_glossy_visibility<P,G>(geometry,scene,words,hit.v.world,hit.face,surface_position_error(hit.v.object,hit.v.world),coat_mirror,footprint);
            }
            result-=coat*(1.-coat_visibility);
        }
    }
    return result;
}
// Final material semantics shared by GI, reflection and probe hits. Consumers
// supply the shadow policy and apply exposure after this scene-linear result.
#if defined(VORK_SURFACE_SLANG_OUTLINE)
[noinline]
#endif
float3 finalized_hit_radiance<V:IVariant,S:IShadows,P:IProgram>(HitSurface h,uint2 pixel,uint index,uint lobes) {
    float3 emission;
    return finalized_hit_radiance<V,S,P>(h,pixel,index,lobes,emission);
}
float3 finalized_hit_radiance<V:IVariant,S:IShadows,P:IProgram>(HitSurface h,uint2 pixel,uint index,uint lobes,out float3 emission,bool indirect_only=false,bool capture_endpoint=false,float2 analytic_source=float2(-1.,1.)) {
    return finalized_hit_radiance<V,S,P,BaselineHitWorld>(h,pixel,index,lobes,emission,indirect_only,capture_endpoint,analytic_source,BaselineHitWorld());
}
#if defined(VORK_SURFACE_SLANG_OUTLINE)
[noinline]
#endif
float3 finalized_hit_radiance<V:IVariant,S:IShadows,P:IProgram,W:IHitWorld>(HitSurface h,uint2 pixel,uint index,uint lobes,out float3 emission,bool indirect_only,bool capture_endpoint,float2 analytic_source,W world) {
    emission=float3(0.);
    if(!indirect_only && !h.s.discarded) {emission=emitter_mesh_radiance<V,P>(h);}
    return light_hit_radiance<V,S,P,W>(h,pixel,index,lobes,emission,indirect_only,capture_endpoint,analytic_source,world);
}
float3 light_hit_radiance<V:IVariant,S:IShadows,P:IProgram,W:IHitWorld>(HitSurface h,uint2 pixel,uint index,uint lobes,float3 emission,bool indirect_only,bool capture_endpoint,float2 analytic_source,W world) {
    // Lit may encode reflected response; keep physical source radiance separate.
    h.s.closure.emission_luminance=0.;
    let lit=P.lit && P.lit_material(h.v);
    var first=h.s;
    if (lit && P.lobes) {first=surface_at<V,P>(h.v,h.entering,h.s.view,h.k,Lobe(0u,0.));}
    first.closure.emission_luminance=0.;
    let pre_count=select(lit,max(first.lobes,1u),0u);
    var lighting=float3(0.);var direct=float3(0.);
#ifdef VORK_LIT_DIRECTION
    DominantLight best_light={};
    let choose_direction=lit && lit_direction_material<P>(h.v);
#endif
    var site=hit_site(h.v,h.k,h.face,pixel,index,true);
    // Shader-to-RGB first receives all original lobes, then its returned
    // closure is shaded. A retained loop shares the full lighting graph across
    // both phases without specializing away dynamic material dispatch.
    [loop] for(uint i=0u;i<=pre_count;i++) {
        let final=i==pre_count;
        var surface=first;
        if(final) {
#ifdef VORK_LIT_DIRECTION
            if(lit) {h.s=surface_response<V>(P.apply_lit(h.v,first,h.k,SurfaceLighting(lighting,first.closure.geometry_opacity,direct,P.lit_reads_direction ? dominant_light_direction(best_light,h.v.world) : float3(0.))));}
#else
            if(lit) {h.s=surface_response<V>(P.apply_lit(h.v,first,h.k,SurfaceLighting(lighting,first.closure.geometry_opacity,direct)));}
#endif
            surface=h.s;
        } else {
            if(i>0u) {surface=surface_at<V,P>(h.v,h.entering,h.s.view,h.k,Lobe(i,0.));}
            surface.closure.emission_luminance=0.;
        }
        float3 scattering;float3 indirect_scattering;
        let mask=select(final,select(surface.is_hair,REG_RAY_SPECULAR,lobes),REG_RAY_DIFFUSE|REG_RAY_SPECULAR);
        var policy=AnalyticRadiance(mask,!final,indirect_only && final,capture_endpoint);
        policy.glossy_footprint=world.glossy_footprint();policy.hit_face=h.face;
        policy.exact_sources=lit && !final;
        policy.selected_source=int(analytic_source.x);policy.source_probability=analytic_source.y;
#ifdef VORK_LIT_DIRECTION
        let response=analytic_radiance_at<V,S,P.lit_reads_direction>(h.v,surface,site,policy,scattering,indirect_scattering,false,true,best_light,choose_direction && !final && i==0u);
#else
        let response=analytic_radiance_at<V,S>(h.v,surface,site,policy,scattering,indirect_scattering);
#endif
        var shading_hit=h;
        shading_hit.s=surface;
        let color=world.color(shading_hit,response,select(policy.exposed,frame.radiance.w,1.));
        if(final) return color*(P.lobes ? surface.weight : 1.)+emission;
        let weighted=color*surface.weight;let source=response.direct*surface.weight;
        if(i==0u) {lighting=weighted;direct=source;}
        else {lighting+=weighted;direct+=source;}
    }
    return emission;

}
// Consumers without an installed capability union retain the full evaluator.
float3 finalized_hit_radiance<S:IShadows,P:IProgram>(HitSurface h,uint2 pixel,uint index,uint lobes,out float3 emission,bool indirect_only=false,bool capture_endpoint=false) {
    return finalized_hit_radiance<Unspecialized,S,P>(h,pixel,index,lobes,emission,indirect_only,capture_endpoint);
}
