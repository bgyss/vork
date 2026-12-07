import loop_bound;
import implicit_scene;
import vork_constants;
// Use radiance and receiver guides from the same completed camera exposure.
import frame;
import hit_geometry;
import dielectric_scene;
import reflection_environment;
import material_layout;
#ifdef VORK_PROBES
import probes;
import probe_visibility_policy;
#endif
import vork_material_table;
import vork_shadow_coverage;

// Density fields have no mesh UVs or vertex color; use their table coverage
// at the same default coordinates as the primary field varying.
public DielectricHit screen_field_hits<G:IHitGeometry>(G geometry,DielectricHit closest,uint2 fields,float3 origin,float3 direction,float distance,uint mask) {
    FieldRootCursor cursor={};
    DielectricHit candidate;
    let limit=field_visit_limit(geometry,fields);
    for(uint trips=0u;next_field_root<G>(geometry,closest,fields,origin,direction,distance,mask,0xffffffffu,cursor,candidate);trips++) {
        if(loop_exhausted(trips,limit,REG_LOOP_SITE_SCREEN_FIELD)) return closest;
        let material=objects[candidate.object].material_index;
        MaterialUv uv={};
        let accepted=candidate_scalar_opacity(material,material_alpha(material,uv,1.))>0.;
        finish_field_root(cursor,candidate.t,closest.t>=0. ? closest.t : distance,accepted);
        if(accepted) closest=candidate;
    }
    return closest;
}

public float3 screen_endpoint<G:IHitGeometry>(G geometry,DielectricHit hit,float3 world,float3 from,float3 normal,float3 direction,float roughness,bool diffuse,bool world_allowed,Texture2D<float4> color,Texture2D<float4> receivers,Texture2D<float4> normals) {
    let clip=mul(float4(world,1.),frame.vp);
    if(clip.w>0. && clip.z>=0. && clip.z<clip.w) {
        let uv=clip.xy/clip.w*float2(.5,-.5)+.5;
        if(all(uv>=0.) && all(uv<1.)) {
            uint width,height;receivers.GetDimensions(width,height);
            let size=float2(width,height);
            let pixel=int3(int2(uv*size),0);
            let point=receivers.Load(pixel);
            let guide=normals.Load(pixel);
            if(point.w<1. && asuint(guide.w)==hit.object) {
                var face=hit.field_hit.normal;
                if(!hit.field && hit.barycentrics.x>=0.) face=hit_emitter<G>(geometry,hit.instance,hit.primitive,hit.object,hit.world_to_object,hit.barycentrics).face;
                if(dot(face,-direction)<0.) face=-face;
                let ndc=clip.xyz/clip.w;
                let neighbor=mul(float4(ndc.xy+2./size,ndc.z,1.),frame.inverse_vp);
                let footprint=length(neighbor.xyz/neighbor.w-world);
                if(dot(guide.xyz,face)>.8 && length(point.xyz-world)<=footprint) return color.Load(pixel).rgb;
            }
        }
    }
#ifdef VORK_PROBES
    let view=camera_view(from,frame);
    if(world_allowed && diffuse) {
        // Reconstruct diffuse-event light from the visible probe vertices.
        // The single directional capture stores glossy-event light.
        let field=probe_field_sample<ProbeMomentVisibility>(from,normal,view,direction,.75,normal,float3(0.));
        if(field.valid) return field.radiance*frame.radiance.w;
    }
    if(world_allowed) {
        let sample=probe_directional_field(from,normal,view,direction,roughness,float3(0.));
        if(sample.owned && sample.valid) return sample.radiance*frame.radiance.w;
    }
#endif
    // A confirmed surface blocks World. Retain its table emission when no local capture exists.
    let material=objects[hit.object].material_index;
    return material_constant_color(material,MATERIAL_EMISSION_COLOR_WORD)
        *material_value(material,MATERIAL_EMISSION_LUMINANCE_WORD)*frame.radiance.w;
}
