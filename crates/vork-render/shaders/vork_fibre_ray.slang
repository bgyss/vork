import curve_candidate;
#ifdef VORK_NATIVE_CURVES
import curve_geometry;
#ifdef VORK_METAL_CURVES
import curve_query;
#endif
#endif
import vork_visibility;
import hit_geometry;
// Physical-fibre receiver visibility. Resolve the closest linked boundary before
// evaluating its closure, then resume after a transmitting boundary. Material
// evaluation does not run inside a live candidate traversal. No crossing budget.
import vork_constants;
import vork_prelude;
import vork_ray_alpha;
internal extern uint shadow_ray_groups(uint index);
internal extern float3 shadow_ray_fibre_candidate(RaytracingAccelerationStructure scene,RayGeometry geometry,RayIntersection hit,float3x4 inverse,RayDesc ray,float distance,uint sample_index,uint sample_count);
public float3 fibre_ray_visibility(RaytracingAccelerationStructure scene,RayGeometry geometry,RayDesc ray,bool all_casters,uint groups,uint sample_index,uint sample_count) {
    var transmission=float3(1.);
    for (;;) {
        RayIntersection hit;
        float3x4 inverse;
        float distance;
        {
#ifdef VORK_METAL_CURVES
            MetalCurveQuery query;
#else
            RayQuery<RAY_FLAG_NONE> query;
#endif
            query.TraceRayInline(scene,RAY_FLAG_FORCE_NON_OPAQUE,REG_RAY_SHADOW,ray);
            let g=geometry;
            var best=ray.TMax;
            var curve_hit=RayIntersection(0u,0u,0u,float2(0.));
            while (query.Proceed()) {
                if (!all_casters && !links_intersect(shadow_ray_groups(query.CandidateInstanceID()),groups)) continue;
                if (query.CandidateType()==CANDIDATE_NON_OPAQUE_TRIANGLE) {
                    query.CommitNonOpaqueTriangleHit();
                    continue;
                }
#ifdef VORK_NATIVE_CURVES
                RayIntersection candidate;
                float candidate_distance;
        if (!decode_surface_candidate(g,scene,query,REG_RAY_SHADOW,ray,candidate,candidate_distance)) continue;
                if (candidate_distance < best) {
                    curve_hit=candidate;
                    best=candidate_distance;
#ifdef VORK_METAL_CURVES
                    query.commit_curve();
#else
                    query.CommitProceduralPrimitiveHit(candidate_distance);
#endif
                }
#endif
            }
            if (query.CommittedStatus()==COMMITTED_NOTHING) return transmission;
            if (query.CommittedStatus()==COMMITTED_TRIANGLE_HIT)
                hit=RayIntersection(query.CommittedInstanceIndex(),query.CommittedInstanceID(),query.CommittedPrimitiveIndex(),query.CommittedTriangleBarycentrics());
            else hit=curve_hit;
            inverse=query.CommittedWorldToObject3x4();
            distance=query.CommittedRayT();
        }
        transmission*=shadow_ray_fibre_candidate(scene,geometry,hit,inverse,ray,distance,sample_index,sample_count);
        if (all(transmission==float3(0.))) {return transmission;}
        // Ray t is nonnegative. The next representable value makes strict
        // progress without a world-space epsilon or skipping another boundary.
        ray.TMin=asfloat(asuint(distance)+1u);
        if (ray.TMin>=ray.TMax) {return transmission;}
    }
}
