import loop_bound;
import curve_candidate;
#ifdef VORK_NATIVE_CURVES
import curve_geometry;
#ifdef VORK_METAL_CURVES
import curve_query;
#endif
#endif
import vork_visibility;
import hit_geometry;
import vork_constants;
import vork_prelude;
import vork_sampling;
import vork_ray_sampling;
import vork_ray_alpha;
import emitter;
import variant;
#if defined(VORK_FIBRE) && defined(VORK_PROGRAM_COVERAGE)
import vork_fibre_ray;
#endif
internal extern uint shadow_ray_groups(uint index);
internal extern uint shadow_ray_material(uint index);
#ifdef VORK_PROGRAM_COVERAGE
internal extern RasterShadowVisibility shadow_ray_fields(RaytracingAccelerationStructure scene,RayGeometry geometry,RayDesc ray,uint groups,bool all_casters,uint sample_index);
internal extern float3 shadow_ray_contained(RaytracingAccelerationStructure scene,RayGeometry geometry,RayDesc ray,bool all_casters,uint groups,uint sample_index);
internal extern RasterShadowVisibility shadow_ray_candidate(RaytracingAccelerationStructure scene,RayGeometry geometry,RayIntersection hit,float3x4 world_to_object,RayDesc ray,float distance,uint sample_index,uint sample_count);
#endif
import vork_ray_visibility;
// Triangle representation consumes the connection without resampling its source.
public RasterShadowVisibility ray_connection_transmittance(RaytracingAccelerationStructure scene,RayGeometry geometry,Receiver receiver,LightConnection connection,ConnectionPolicy policy,out float blocker,bool fibre=false) {
    blocker=-1.;
    let world=receiver.world;let normal=receiver.normal;let position_error=receiver.position_error;
    let direction=connection.direction;let distance=connection.distance;let sample_index=receiver.sample_index;
    let origin=ray_origin(world,normal,direction,position_error);
    let all_casters=policy.all_casters;
    // Visit every eligible crossing, including null sheets in otherwise opaque
    // geometry. Only zero RGB throughput ends the connection early.
    let ray_flags=RAY_FLAG_FORCE_NON_OPAQUE;
    RayDesc ray;ray.Origin=origin;ray.TMin=0.;ray.Direction=direction;ray.TMax=max(distance-length(origin-world),0.);
    // Candidate coverage decisions index the exposure's samples: its scene-time
    // strata times the visibility samples each integrates in decoupled colour
    // (sampling.w, 0 elsewhere), as sample_index does.
    let budget=receiver.sample_count;
#if defined(VORK_FIBRE) && defined(VORK_PROGRAM_COVERAGE)
    if (fibre) {
        var visibility=fibre_ray_visibility(scene,geometry,ray,all_casters,policy.groups,sample_index,budget);
        visibility.attenuate(RasterShadowVisibility(shadow_ray_contained(scene,geometry,ray,all_casters,policy.groups,sample_index)));
        return visibility;
    }
#endif
    var result=RasterShadowVisibility(float3(1.));
#ifdef VORK_PROGRAM_COVERAGE
    result=shadow_ray_fields(scene,geometry,ray,policy.groups,all_casters,sample_index);
#endif
    if(!any(result.diffuse>float3(0.))) return RasterShadowVisibility(float3(0.));
    if (policy.proven_opaque) {
        blocker=opaque_shadow_distance(scene,origin,direction,ray.TMax,REG_RAY_SHADOW);
        return blocker>=0. ? RasterShadowVisibility(float3(0.)) : result;
    }
#ifdef VORK_METAL_CURVES
    MetalCurveQuery query;
#else
    RayQuery<RAY_FLAG_NONE> query;
#endif
    query.TraceRayInline(scene,ray_flags,policy.ray_mask,ray);
    let g = geometry;
    float2 pending=float2(ray.TMax,0.);
    RayIntersection candidate;
    for(uint trips=0u;pending.x<ray.TMax || query.Proceed();trips++) {
        if(loop_exhausted(trips,REG_RAY_QUERY_CROSSING_ALLOWANCE,REG_LOOP_SITE_SURFACE_SHADOW)) return RasterShadowVisibility(float3(0.));
        float candidate_distance;
        if (!next_surface_crossing(g,scene,query,policy.ray_mask,ray,pending,candidate,candidate_distance)) continue;
        if (!all_casters && !links_intersect(shadow_ray_groups(candidate.instance_custom_data),policy.groups)) {continue;}
#ifdef VORK_PROGRAM_COVERAGE
        let transmission=shadow_ray_candidate(scene,geometry,candidate,query.CandidateWorldToObject3x4(),ray,candidate_distance,sample_index,budget);
#else
        let transmission=RasterShadowVisibility(float3(1.-ray_candidate_opacity<RayGeometry>(geometry,geometry.words,candidate,shadow_ray_material(candidate.instance_custom_data))));
#endif
        if(any(transmission.glossy<float3(1.))) {
            let t=candidate_distance;
            blocker=blocker<0. ? t : min(blocker,t);
        }
        result.attenuate(transmission);
        if (!any(result.diffuse>float3(0.))) {return RasterShadowVisibility(float3(0.));}
    }
#ifdef VORK_PROGRAM_COVERAGE
    result.attenuate(RasterShadowVisibility(shadow_ray_contained(scene,geometry,ray,all_casters,policy.groups,sample_index)));
#endif
    return result;
}
