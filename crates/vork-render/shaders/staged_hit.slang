import loop_bound;
#ifdef VORK_PATH_CONTEXT
// The installed geometry capability removes the entire latent field graph,
// including auxiliary camera queries and emitter/containment consumers.
uint4 path_fields<V:IVariant>() {
    if (!V.has_implicit_geometry) {return uint4(0u);}
    return path_settings.implicit;
}

RayDesc path_ray(float3 origin,float3 direction,float distance) {
    RayDesc ray;ray.Origin=origin;ray.Direction=direction;ray.TMin=0.;ray.TMax=distance;
#ifdef VORK_PROPAGATION
    // Adjacent segments own their shared endpoint. Native triangle queries
    // may exclude TMax and reject a zero-distance hit in the following segment.
    ray.TMax=distance<REG_FP32_MAX ? asfloat(asuint(distance)+1u) : distance;
#endif
    return ray;
}

// Ray-query candidate handling shared by the closest, emission, blocker and
// shadow walks. Each walk keeps its own query flags, candidate filters and
// single material evaluation; these decode and commit candidates only.
#ifdef VORK_METAL_CURVES
typealias CandidateQuery<let flags:uint> = MetalCurveQuery;
#else
typealias CandidateQuery<let flags:uint> = RayQuery<flags>;
#endif
// Procedural crossings in flight: a sphere's pending exit, the software curve
// span cursor, and the curve span and parameter of the last procedural commit.
struct ProceduralCrossings { float pending; uint span; float far_parameter; uint accepted_span; float accepted_parameter; };
ProceduralCrossings procedural_crossings() {
    ProceduralCrossings crossings={-1.,0u,0.,0u,0.};
    return crossings;
}
// A point candidate's stochastic capture identity, read only for points.
// Conforming structs need constructors: -zero-initialize drops their
// memberwise initializer lists.
interface IPointSeed { uint seed(out uint2 source); }
struct FixedPointSeed : IPointSeed {
    uint value; uint2 source;
    __init(uint value,uint2 source) {this.value=value;this.source=source;}
    uint seed(out uint2 launch) {launch=source;return value;}
};
// A native curve span or a sphere or Gaussian point inside `clipped`. The
// caller fills instance, object and primitive; this sets t, the curve span,
// barycentrics (-2,parameter) or (-1,0) and gaussian_point. False skips it.
bool procedural_candidate<let flags:uint=0u,S:IPointSeed>(inout CandidateQuery<flags> query,PathGeometry g,RayDesc clipped,
    float3 origin,float3 direction,S seeds,inout ProceduralCrossings crossings,inout DielectricHit c) {
#ifdef VORK_NATIVE_CURVES
    uint record;
    if(curve_geometry_record<PathGeometry>(g,c.instance,record)) {
#ifdef VORK_METAL_CURVES
        let parameter=query.candidate_parameter();
        c.t=ribbon_distance(g,record,query,parameter,clipped);
#else
        let shape=next_curve_hit<PathGeometry>(g,record,c.primitive,query.CandidateObjectRayOrigin(),
            query.CandidateObjectRayDirection(),clipped.TMin,clipped.TMax,crossings.pending,crossings.far_parameter,crossings.span);
        let parameter=shape.parameter;
        c.t=shape.distance;
        c.primitive=crossings.span;
#endif
        if(c.t>=clipped.TMax) return false;
        c.barycentrics=float2(-2.,parameter);
    } else
#endif
    {
#ifdef VORK_NO_PROCEDURAL_HITS
        return false;
#else
        uint2 source;
        let seed=seeds.seed(source);
        if(!next_point_hit(g,c.instance,c.primitive,c.object,query.CandidateObjectRayOrigin(),query.CandidateObjectRayDirection(),
            clipped.TMin,clipped.TMax,origin,direction,seed,source,crossings.pending,c.t)) return false;
        c.barycentrics=float2(-1.,0.);
#endif
    }
#if !defined(VORK_NO_PROCEDURAL_HITS) || defined(VORK_NATIVE_CURVES)
    c.gaussian_point=origin+direction*c.t;
    return true;
#endif
}
// Commit the current candidate. A procedural commit consumes the pending
// crossing and keeps the curve span and parameter for committed_hit.
void commit_candidate<let flags:uint=0u>(inout CandidateQuery<flags> query,bool triangle,DielectricHit c,inout ProceduralCrossings crossings) {
    if(triangle) query.CommitNonOpaqueTriangleHit();
    else {
#ifdef VORK_METAL_CURVES
        if(query.candidate_curve()) query.commit_curve(); else
#endif
        query.CommitProceduralPrimitiveHit(c.t);
        crossings.pending=-1.;
        crossings.accepted_span=c.primitive;
        crossings.accepted_parameter=c.barycentrics.y;
    }
}
// Write the committed hit into `hit` after traversal ends; t is -1 when nothing
// was committed. In place: returning a fresh struct kept routing that the
// caller's facts about `hit` otherwise remove (closest-hit stage +2.5%).
void committed_hit<let flags:uint=0u>(inout CandidateQuery<flags> query,PathGeometry g,float3 origin,float3 direction,ProceduralCrossings crossings,inout DielectricHit hit) {
    hit.t=-1.;
    if(query.CommittedStatus()!=COMMITTED_NOTHING) {
        hit.t=query.CommittedRayT();
        hit.instance=query.CommittedInstanceIndex();
        hit.object=query.CommittedInstanceID();
        hit.primitive=query.CommittedPrimitiveIndex();
        hit.world_to_object=query.CommittedWorldToObject3x4();
        if(query.CommittedStatus()==COMMITTED_TRIANGLE_HIT) hit.barycentrics=query.CommittedTriangleBarycentrics();
        else {
            hit.barycentrics=float2(-1.,0.);
#if !defined(VORK_NO_PROCEDURAL_HITS) || defined(VORK_NATIVE_CURVES)
            hit.gaussian_point=origin+direction*hit.t;
#endif
#ifdef VORK_NATIVE_CURVES
            uint record;
            if(curve_geometry_record<PathGeometry>(g,hit.instance,record)) {
#ifdef VORK_METAL_CURVES
                hit.barycentrics=float2(-2.,query.parameter());
#else
                hit.primitive=crossings.accepted_span;
                hit.barycentrics=float2(-2.,crossings.accepted_parameter);
#endif
            }
#endif
        }
    }
}

// RGB straight-segment transmittance through the common candidate evaluator.
// Evaluated alpha zero transmits the connection.
// Path retains its incident IOR, mixed-closure sampling and transparent budget.
VORK_PATH_HELPER
float3 straight_shadow_transmittance<V:IVariant,P:IProgram>(float3 origin, float3 direction, float distance, uint groups, bool all_casters, uint transparent, DielectricSegment incident VORK_GAUSSIAN_SOURCE_PARAMETER VORK_WORK_PARAMETER) {
    let ray=path_ray(origin,direction,distance);
    // Thin sheets can carry a discrete null component even in opaque BLASes.
    // Visit their material before deciding whether the connection is blocked.
    var transmittance=float3(1.);
    CandidateQuery<RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH> query;
    query.TraceRayInline(path_scene,select(all_casters && !V.has_transmission && !catcher_enabled,RAY_FLAG_NONE,RAY_FLAG_FORCE_NON_OPAQUE),REG_RAY_SHADOW,ray);
    let g=PathGeometry(path_words,path_hit_buffers);
    let fields=path_fields<V>();
    uint field=0u;
    float minimum=0.;
    var crossings=procedural_crossings();
    bool querying=true;
    let visit_limit=REG_RAY_QUERY_CROSSING_ALLOWANCE+2u+field_visit_limit(g,fields.xy);
    for(uint trips=0u;;trips++) {
        if(loop_exhausted(trips,visit_limit,REG_LOOP_SITE_STRAIGHT_SHADOW)) return float3(0.);
        DielectricHit hit={};
        Lobe lobe=Lobe(0u,0.);
        float2 pixel=float2(0.);
        float opacity=1.;
        bool triangle=false,gaussian=false;
        if(querying) {
            if(crossings.pending<0. && !query.Proceed()) {
                if(query.CommittedStatus()!=COMMITTED_NOTHING) return float3(0.);
                querying=false;
                continue;
            }
#ifdef VORK_MEDIUM_WORK_LIMIT
            if(!medium_work_step(medium_work)) {querying=false;continue;}
#endif
            hit.object=query.CandidateInstanceID();
            if(!catcher_keeps(hit.object) || (!all_casters && !links_intersect(objects[hit.object].metadata.x,groups))) continue;
            hit.instance=query.CandidateInstanceIndex();
            hit.primitive=query.CandidatePrimitiveIndex();
            hit.world_to_object=query.CandidateWorldToObject3x4();
#ifndef VORK_NO_PROCEDURAL_HITS
            gaussian=query.CandidateType()==CANDIDATE_PROCEDURAL_PRIMITIVE;
            let seeds=FixedPointSeed(gaussian_sample_identity,launch_point);
            if(gaussian) {
                if(!procedural_candidate(query,g,ray,origin,direction,seeds,crossings,hit)) continue;
            } else
#endif
            {
                if(query.CandidateType()!=CANDIDATE_NON_OPAQUE_TRIANGLE) continue;
#ifdef VORK_PATH_MEDIA
                if((material_records[material_record(hit.object)].tag.z&REG_FLAG_MEDIUM_BOUNDARY)!=0u) continue;
#endif
                triangle=true;
                hit.barycentrics=query.CandidateTriangleBarycentrics();
                let candidate=RayIntersection(hit.instance,hit.object,hit.primitive,hit.barycentrics);
                if(!connection_owns_hit<PathGeometry>(g,candidate,hit.world_to_object,direction)) continue;
#ifdef VORK_MEDIUM_WORK_LIMIT
                if(!medium_work_step(medium_work)) return float3(0.);
#endif
                uint width,height;path_output.GetDimensions(width,height);
                pixel=2./float2(width,height);
                if(!prepare_connection_candidate<P,PathGeometry,V>(g,path_words,candidate,hit.world_to_object,direction,pixel,origin,uint(frame.temporal.x),opacity,lobe)) {
                    if(opacity>=1.) return float3(0.);
                    transmittance*=path_spectrum(float3(1.-opacity));
                    continue;
                }
            }
        } else {
            if(field>=fields.y) break;
            let at=fields.x+field*3u;
            hit.object=path_words[at+1u];
            if(!catcher_keeps(hit.object) || collapsed_endpoint(objects[hit.object].model) || (objects[hit.object].metadata.y&REG_RAY_SHADOW)==0u || (!all_casters && !links_intersect(objects[hit.object].metadata.x,groups))) {
                field++; minimum=0.; continue;
            }
            hit.field_hit=field_intersection<PathGeometry>(g,path_words[at+2u],hit.object,origin,direction,minimum,distance);
            if(!hit.field_hit.found) {field++; minimum=0.; continue;}
            hit.field=true;
            minimum=hit.field_hit.t+REG_FP32_GAMMA7*max(1.,abs(hit.field_hit.t));
            if(minimum>=distance) {field++;minimum=0.;}
        }
        // All three geometries reach one surface evaluation with their own
        // footprint and lobe. Traversal order and crossing budgets stay local.
        let h=dielectric_surface<V,P,PathGeometry>(g,hit,direction,pixel,lobe);
        if(!triangle && h.s.discarded) continue;
        if(!triangle) opacity=saturate(h.s.closure.geometry_opacity);
        let sheet=triangle && h.s.is_hair ? float3(0.) : transport_null_transmittance<V>(h.s.closure,-direction,incident,h.s.geometric,h.face,objects[h.v.object].material_index)*h.s.weight;
        let transmission=(1.-opacity)+opacity*sheet;
        if(triangle && !any(transmission>float3(0.))) return float3(0.);
        transmittance*=path_spectrum(transmission);
        if(!triangle && !any(transmittance>float3(0.))) return float3(0.);
        if(!gaussian && (!triangle || any(sheet>float3(0.))) && transparent++>=path_settings.limits.z) return float3(0.);
    }
    return transmittance;
}
float3 path_shadow_transmittance<V:IVariant,P:IProgram>(float3 origin,float3 direction,float distance,uint groups,bool all_casters,uint transparent,DielectricSegment incident,bool occlusion VORK_GAUSSIAN_SOURCE_PARAMETER VORK_WORK_PARAMETER) {
#ifndef VORK_PROPAGATION
    return straight_shadow_transmittance<V,P>(origin,direction,distance,groups,all_casters,transparent,incident VORK_GAUSSIAN_SOURCE_ARGUMENT(launch_point) VORK_WORK_ARGUMENT);
#else
    let launch_direction=direction;let endpoint=origin+direction*distance;var remaining=distance;var escaped=false;var previous_distance=0.;var result=float3(1.);
    PropagationCycle cycle={};
    for(uint steps=0u;;steps++) {
        if(loop_exhausted(steps,REG_FLIGHT_DISPATCH_STEPS,REG_LOOP_SITE_SHADOW_FLIGHT)) return float3(0.);
        if(!escaped && flight_repeats(cycle,origin,direction,previous_distance,remaining,result,0u)) return float3(0.);
        float limit;float3 transfer;
        if(!propagation_segment(origin,direction,escaped,previous_distance,limit,transfer)) return float3(0.);
        limit=min(limit,remaining);
        result*=transfer;
        if(occlusion) result*=straight_shadow_transmittance<V,P>(origin,direction,limit,groups,all_casters,transparent,incident VORK_GAUSSIAN_SOURCE_ARGUMENT(launch_point) VORK_WORK_ARGUMENT);
        if(!any(result>float3(0.))) return float3(0.);
        origin+=direction*limit;remaining-=limit;
        if(remaining<=0. || limit==REG_FP32_MAX) {
            return (distance==REG_FP32_MAX ? length(direction-launch_direction)<=REG_FP32_GAMMA7 : length(origin-endpoint)<=REG_FP32_GAMMA7*max(1.,distance)) ? result : float3(0.);
        }
    }
#endif
}
float3 origin_offset(uint object,float3 world,float3 normal,float3 direction) {
    return surface_ray_origin(world,surface_position_error(object,world),normal,direction);
}
// The hit's surface through the raster surface evaluation (hit.slang). A mixed
// surface picks one lobe by `u`. A material's lit stage replaces its closure with
// the one it returns (lit_surface), its shadow rays seeded by `seed`.
HitSurface evaluate_path_hit<V:IVariant,P:IProgram,let shared_material:bool=false,let separate_table:bool=false>(DielectricHit hit, float3 direction, float u, uint seed) {
    // One output pixel in clip units: the camera footprint hits are filtered with.
    uint width,height;path_output.GetDimensions(width,height);
    let pixel=float2(2./float(width),2./float(height));
    let lobe=Lobe(select(P.lobes,LOBE_PICK,0u),u);
    let geometry=PathGeometry(path_words,path_hit_buffers);
    HitSurface h;
    if(shared_material) {
        h=dielectric_point<P,PathGeometry>(geometry,hit,direction,pixel);
#if defined(VORK_QUEUED_PATH) && defined(VORK_MESH_SURFACE_CALLS)
        // Only table materials decode a material closure. An authored call
        // starts from defaults, including when it returns a hair response.
        if(separate_table) {
            if(material_records[material_record(h.v.object)].tag.x==0u)
                h.s=surface_at<V,NoPrograms>(h.v,h.entering,-direction,h.k,lobe);
            else
                h.s=surface_at<V,P,false>(h.v,h.entering,-direction,h.k,lobe);
        } else
#endif
            h.s=surface_at<V,P>(h.v,h.entering,-direction,h.k,lobe);
        if(!h.entering) h.face=-h.face;
    } else h=dielectric_surface<V,P,PathGeometry>(geometry,hit,direction,pixel,lobe);
    if (P.lit && P.lit_material(h.v)) {h.s=lit_surface<V,PathShadows<V,P>,P>(h.v,h.entering,h.k,h.s,hit_site(h.v,h.k,h.face,uint2(seed,pixel_hash(seed)),uint(frame.temporal.x),true));}
    return h;
}
void first_hit_guides<V:IVariant,P:IProgram>(HitSurface shading,float3 direction,float weight,out float4 guide_albedo,out float4 guide_normal) {
    // Guides describe the RGB material, not the sampled wavelength.
    let view=-direction;
    let c=shading.s.closure;
    let guide_layers=layers<V>(c,view);
    let guide_specular=specular_response<V>(guide_layers.base,view);
    float3 reflected_diffuse=0.;
    let color_view=base_color_lighting() || (frame.integrator.w&REG_INTEGRATOR_STUDIO_CLAY)!=0u;
    if(!color_view && !shading.s.is_hair) {
        let diffuse_albedo=diffuse_quadrature(guide_layers.base) ? guide_specular.directional_albedo : float3(-1.);
        let lighting_view=shading.s.view;
        let base_response=base_albedo<V>(c,guide_layers,lighting_view,guide_specular,diffuse_albedo,1.);
        let layer=material_layers<V>(c,guide_layers,lighting_view,true,frame.projection.z!=REG_REFLECTIONS_OFF);
        let uv=material_uv(shading.v,shading.k.uv_dx,shading.k.uv_dy,shading.k.uv1_dx,shading.k.uv1_dy,shading.k.material_filter);
        let visibility=material_occlusion<V>(shading.v,uv);
        let response=visible_albedo(layer.apply(base_response),visibility);
        reflected_diffuse=response.diffuse+response.reflected;
    }
    // Hair has no diffuse/reflected surface-response lobes. Its
    // first-hit albedo is the integral of the Chiang scattering
    // orders, already provided by the uniform-world evaluator.
    let base=guide_layers.base;
    // Dielectric albedo includes transmitted energy, which crosses
    // the coat once.
    var transmitted=float3(0.);
    if(base.transmission_weight>0. && base.base_metalness<1.) {
        let moments=brdf_moments(float2(max(dot(base.geometry_normal,-direction),DENOISE_GUIDE_COSINE_MIN),specular_roughness(base.specular_roughness)));
        let reflected=all(guide_specular.directional_albedo>=float3(0.)) ? guide_specular.directional_albedo : specular_reflectance(guide_specular,moments,internal_reflection_quadrature<V>(base));
        transmitted=guide_layers.throughput*guide_layers.crossing*(float3(1.)-reflected)*base.transmission_weight*(1.-base.base_metalness);
    }
    let albedo=shading.s.is_hair ? strand_world(shading.s.hair0,shading.s.hair1,shading.s.strand,shading.s.geometric,-direction,float3(1.)) : reflected_diffuse+transmitted;
    guide_albedo=float4(clamp(albedo*weight,float3(0.),float3(1.)),1.);
    guide_normal=float4(color_view ? shading.s.normal : c.geometry_normal,0.);
}

// Bound the optimization graph in the whole-path program.
VORK_PATH_HELPER
HitSurface path_hit<V:IVariant,P:IProgram>(DielectricHit hit, float3 direction, float u, uint seed) {
    return evaluate_path_hit<V,P>(hit,direction,u,seed);
}
// A final-output proof: never apply it to the surface that feeds a lit stage.
Closure final_path_closure<V:IVariant>(Closure c) {
    if (!V.has_scattering) {
        c.base_weight=0.;c.specular_weight=0.;c.coat_weight=0.;
        c.fuzz_weight=0.;c.transmission_weight=0.;c.subsurface_weight=0.;
    }
    return c;
}
// Material evaluation produces RGB. Only prepared closures cross into transport.
struct RgbClosure { Closure value; };
struct SampledClosure { Closure value; };
float reflectance_at(float3 color,float3 basis) { return dot(max(color,float3(0.)),basis); }
Closure sampled_reflectance(Closure c,float3 basis) {
    c.base_color=reflectance_at(c.base_color,basis);
    c.specular_color=reflectance_at(c.specular_color,basis);
    c.transmission_color=reflectance_at(c.transmission_color,basis);
    c.subsurface_color=reflectance_at(c.subsurface_color,basis);
    c.coat_color=reflectance_at(c.coat_color,basis);
    c.fuzz_color=reflectance_at(c.fuzz_color,basis);
    return c;
}
SampledClosure prepare_for_wavelength(RgbClosure rgb) {
    var c=rgb.value;
#ifdef VORK_LIGHT_PATHS
    if(vork_path_wavelength>0.) {
#ifdef VORK_STAGED_CAMERA
        c=sampled_reflectance(c,spectral_factors(0u));
#else
        c=sampled_reflectance(c,spectral_basis(vork_path_wavelength));
#endif
        c.emission_color=path_spectrum(c.emission_color,true);
    }
#endif
    SampledClosure sampled={c};
    return sampled;
}
struct RgbFibre { float4 absorption_roughness; float4 parameters; };
struct SampledFibre { float4 absorption_roughness; float4 parameters; };
SampledFibre prepare_for_wavelength(RgbFibre rgb) {
    SampledFibre sampled={float4(path_spectrum(rgb.absorption_roughness.xyz),
        rgb.absorption_roughness.w),rgb.parameters};
    return sampled;
}
// The scattering vertex's closure; `weight` scales its radiance (Cycles' closure
// pick). path_hit is a compile boundary, so the installed proofs are stated here,
// on the transport side of it: every lobe, fibre and boundary branch below
// folds for a scene that installs none. Alpha-masked candidates were already
// rejected during traversal.
RgbClosure path_closure<V:IVariant,P:IProgram,let separate_table:bool=false>(DielectricHit hit, float3 direction, float u, uint seed, out float3 geometric, out bool entering, out float weight, out HitSurface shading) {
    // Surface can discard unused HitSurface fields before the helper returns.
    var h=evaluate_path_hit<V,P,true,separate_table>(hit,direction,u,seed);
    h.s=installed_surface<V>(h.s);
    h.s.closure=final_path_closure<V>(h.s.closure);
    shading=h;geometric=h.face;entering=h.entering;weight=h.s.weight;
    RgbClosure rgb={h.s.closure};
    return rgb;
}

// Straight pass-throughs use pass_through_origin instead.
float3 receiver_offset(HitSurface h,float3 direction) {
    return receiver_offset(h.k.shadow_offset,h.face,h.s.geometric,direction,h.s.closure.geometry_thin_walled);
}
float3 path_surface_origin(HitSurface h,float3 world,float3 error,float3 direction) {
    let reflection=dot(h.s.geometric,direction)>0.;
    return surface_ray_origin(world+receiver_offset(h,direction),error,
        select(reflection,h.s.geometric,h.face),direction);
}

// Whether path_origin leaves world along direction only within the position's
// rounding box: then a connection from that origin to a point on the ray from
// world, and the ray launched from it, test one visibility segment. A smooth-
// surface offset or a strand exit moves it further.
bool path_origin_on_ray(HitSurface h,float3 direction) {
    return !h.s.is_hair && all(receiver_offset(h,direction)==float3(0.));
}

// A fiber scatter is one event across its cross-section. Start the outgoing
// ray beyond this strand, preserving blockers from all other strands.
float3 path_origin(HitSurface h,float3 world,float3 error,float3 direction) {
    if (!h.s.is_hair) {
        return path_surface_origin(h,world,error,direction);
    }
    let outward=h.face*select(h.entering,1.,-1.);
#ifdef VORK_NATIVE_CURVES
    if(objects[h.v.object].padding.x==~0u)
        return curve_strand_origin(path_scene,PathGeometry(path_words,path_hit_buffers),h.v.object,uint(h.v.tangent_metadata.y),world,error,outward,direction);
#endif
    return surface_ray_origin(world,error,outward,direction);
}

// A pass-through keeps the incident ray: a null or submerged crossing, a
// matched interior or a cutout continues along the direction it arrived with,
// from the actual facet by rounding alone. Moving it to a reconstructed surface
// would shift whatever is seen through it. A strand crossing still leaves
// beyond the strand when `strand_exit` (path_origin).
float3 pass_through_origin(HitSurface h,float3 world,float3 error,float3 direction,bool strand_exit) {
    return strand_exit && h.s.is_hair ? path_origin(h,world,error,direction) : surface_ray_origin(world,error,h.face,direction);
}

#endif
