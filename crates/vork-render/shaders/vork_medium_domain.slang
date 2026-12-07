import loop_bound;
#ifndef VORK_MEDIUM_WORLD_ONLY
#define VORK_MEDIUM_WORLD_ONLY 0
#endif
// Physical boundary domains for sampled camera transport. World distances survive
// the inverse object transform. Nonzero signed forward winding means occupied;
// reversing all faces preserves membership, disconnected shells remain additive.
import vork_constants;
import point_sphere;
import vork_prelude;
import vork_medium_point;
import frame;
internal extern Frame medium_frame();
#ifdef VORK_MEDIUM_WORK_LIMIT
internal extern bool medium_boundary_step();
#endif
#if defined(VORK_PATH_MEDIA) && !defined(VORK_MEDIUM_CONVEX) && !VORK_MEDIUM_WORLD_ONLY
internal extern bool path_carrier_crossings(uint object,uint root,float3 origin,float3 direction,float after,float limit,out float2 boundary);
#endif
// The ray parameter remains metres in world space, including under nonuniform scale.
public float3 volume_vec3(uint at) {return float3(asfloat(medium_word(at)),asfloat(medium_word(at+1u)),asfloat(medium_word(at+2u)));}
// Slabs handle parallel axes explicitly: 0*infinity must not discard a ray
// lying on a node face. Traverse to infinity because winding includes all future
// crossings, even those beyond the integration endpoint.
bool volume_node_hit(float3 lo,float3 hi,float3 o,float3 d,float after,float far) {
    var near=after;
    for(uint axis=0u;axis<3u;axis++) {
        if(d[axis]==0.) {if(o[axis]<lo[axis] || o[axis]>hi[axis]) {return false;}}
        else {
            let a=(lo[axis]-o[axis])/d[axis];let b=(hi[axis]-o[axis])/d[axis];
            // Enlarge the far slab for subtraction/division rounding. Extra
            // candidates are safe; losing a grazing face changes winding.
            near=max(near,min(a,b));far=min(far,max(a,b)*(1.+6.*REG_FP32_EPSILON));
        }
    }
    return far>=near;
}
// Canonical endpoint order preserves antisymmetry even when products contract.
// At an exact zero use one symbolic sheared origin e=(epsilon^2,epsilon)
// for every face: cross(p-e,q-e)=area+epsilon*(q.x-p.x)+epsilon^2*(p.y-q.y).
// In canonical order the first coefficient is positive for unequal x; otherwise
// the second is negative for unequal y. Coincident projected endpoints stay zero.
float volume_edge(float2 p,float2 q) {
    let forward=p.x<q.x || (p.x==q.x && p.y<q.y);
    let lo=forward ? p : q;let hi=forward ? q : p;
    let area=lo.x*hi.y-lo.y*hi.x;
    let tie=p.x!=q.x ? 1. : (p.y!=q.y ? -1. : 0.);
    let canonical=area!=0. ? area : tie;
    return forward ? canonical : -canonical;
}
// Watertight crossing test (Woop, Benthin and Wald 2013): a ray through an edge
// shared by two consistently wound triangles crosses exactly one of them, so
// winding never loses or doubles a crossing. Vertices are sheared into the ray
// frame, where the ray is the origin; the test is in that 2D projection.
public bool volume_crosses(float3 a,float3 b,float3 c,float3 o,float3 d) {
    let z=abs(d.x)>abs(d.y) ? (abs(d.x)>abs(d.z) ? 0u : 2u) : (abs(d.y)>abs(d.z) ? 1u : 2u);
    var x=(z+1u)%3u;var y=(x+1u)%3u;
    if(d[z]<0.) {let swap=x;x=y;y=swap;}
    let shear=float2(d[x],d[y])/d[z];
    float3 vertices[3]={a-o,b-o,c-o};float2 projected[3];
    for(uint i=0u;i<3u;i++) {let v=vertices[i];projected[i]=float2(v[x],v[y])-shear*v[z];}
    let u=volume_edge(projected[1],projected[2]);
    let v=volume_edge(projected[2],projected[0]);
    let w=volume_edge(projected[0],projected[1]);
    return (u>0. && v>0. && w>0.) || (u<0. && v<0. && w<0.);
}
float2 volume_convex_boundary(uint planes,float3 origin,float3 direction,float after,float limit) {
    // Internal Decision D admission guarantees a single convex interval, at most
    // 32 supporting faces. Local directions retain world-distance parameters.
    let count=medium_word(planes+7u);
    var enter=0.;var exit=REG_FP32_MAX;
    for(uint face=0u;face<count;face++) {
#ifdef VORK_MEDIUM_WORK_LIMIT
        if(!medium_boundary_step()) {return float2(limit,0.);}
#endif
        let plane=planes+8u+face*6u;
        let normal=volume_vec3(plane);let anchor=volume_vec3(plane+3u);
        let numerator=dot(normal,anchor-origin);let denominator=dot(normal,direction);
        if(denominator==0.) {if(numerator<0.) {return float2(limit,0.);}}
        else {
            let crossing=numerator/denominator;
            if(denominator<0.) {enter=max(enter,crossing);} else {exit=min(exit,crossing);}
            if(enter>=exit) {return float2(limit,0.);}
        }
    }
    if(after>=exit) {return float2(limit,0.);}
    if(after>=enter) {return float2(min(limit,exit),1.);}
    return float2(min(limit,enter),0.);
}
public float2 volume_boundary(uint at,float3 o,float3 d,float after,float limit,bool camera_ray=true) {
    let base=medium_frame().medium.x;
    let id=medium_word(at);
    let object=objects[id];
    if ((camera_ray && (object.metadata.y&REG_RAY_CAMERA)==0u) || (object.metadata.y&REG_RAY_VOLUME)==0u) {return float2(limit,0.);}
    let root=base+medium_word(at+1u);
    let inverse=transpose(object_normal(id));
    let origin=mul(float4(o,1.),inverse).xyz;let direction=mul(float4(d,0.),inverse).xyz;
#ifndef VORK_MEDIUM_CONVEX
    let end_offset=medium_word(at+2u);
    let spheres=end_offset==REG_MEDIUM_SPHERE_CARRIER;
#if defined(VORK_PATH_MEDIA) && !VORK_MEDIUM_WORLD_ONLY
    float2 boundary;
    if(!spheres && end_offset!=0u && path_carrier_crossings(id,root,o,d,after,limit,boundary)) {return boundary;}
#endif
#endif
#ifdef VORK_MEDIUM_CONVEX
    return volume_convex_boundary(root,origin,direction,after,limit);
#else
    if(end_offset==0u) {return volume_convex_boundary(root,origin,direction,after,limit);}
    var nearest=REG_FP32_MAX;var winding=0.;
    var node=root;let end=base+(spheres ? medium_word(root+3u) : end_offset);
    let max_nodes=(end-root)/REG_MEDIUM_BVH_WORDS;
    for(uint trips=0u;;trips++) {
        if(node>=end) break;
        if(loop_exhausted(trips,max_nodes,REG_LOOP_SITE_MEDIUM_BVH)) return float2(limit,0.);
#ifdef VORK_MEDIUM_WORK_LIMIT
        if(!medium_boundary_step()) {return float2(limit,0.);}
#endif
        let escape=base+medium_word(node+3u);
        if(!volume_node_hit(volume_vec3(node),volume_vec3(node+4u),origin,direction,after,
            spheres ? min(nearest,limit) : REG_FP32_MAX)) {node=escape;continue;}
        let count=medium_word(node+7u);
        if(count==0u) {node+=REG_MEDIUM_BVH_WORDS;continue;}
        for(var i=0u;i<count;i++) {
#ifdef VORK_MEDIUM_WORK_LIMIT
        if(!medium_boundary_step()) {return float2(limit,0.);}
#endif
            if(spheres) {
                let row=node+REG_MEDIUM_BVH_WORDS+i*4u;
                float2 roots;
                if(point_sphere_roots(volume_vec3(row),asfloat(medium_word(row+3u)),origin,direction,roots) && roots.x<roots.y) {
                    // A sphere wholly ahead contributes zero net winding, so nodes
                    // beyond the nearest crossing can be skipped even for overlapping shells.
                    if(roots.x<=after && roots.y>after) winding+=1.;
                    let t=roots.x>after ? roots.x : roots.y;
                    if(t>after) nearest=min(nearest,t);
                }
                continue;
            }
            let triangle=node+REG_MEDIUM_BVH_WORDS+i*REG_MEDIUM_TRIANGLE_WORDS;
            let a=volume_vec3(triangle);let b=volume_vec3(triangle+3u);let c=volume_vec3(triangle+6u);
            let edge1=b-a;let edge2=c-a;
            let cross_direction=cross(direction,edge2);let determinant=dot(edge1,cross_direction);
            if (abs(determinant)<=REG_POSITIVE_EPSILON) {continue;}
            if (!volume_crosses(a,b,c,origin,direction)) {continue;}
            let delta=origin-a;let q=cross(delta,edge1);
            let t=dot(edge2,q)/determinant;
            if (t>after) {nearest=min(nearest,t);winding+=sign(determinant);}
        }
        node=escape;
    }
    return float2(min(limit,nearest),winding);
#endif
}
// Refraction has already found the next exit from its current solid. This
// interval is inside that boundary; only overlapping boundaries need tracing.
public float2 volume_interval_boundary(uint at,float3 o,float3 d,float after,float limit,uint inside_object,bool camera_ray) {
    if(camera_ray && medium_word(at)==inside_object) {
        let object=objects[inside_object];
        if((object.metadata.y&REG_RAY_CAMERA)==0u || (object.metadata.y&REG_RAY_VOLUME)==0u) {return float2(limit,0.);}
        return float2(limit,1.);
    }
    return volume_boundary(at,o,d,after,limit,camera_ray);
}

// A world is the final, identity-space instance in the same packed table.
// Boundary descriptors contain geometry and a program binding, never transport.

public uint volume_descriptor(uint index) {
    let base=medium_frame().medium.x;
    return base+medium_word(base)+index*REG_MEDIUM_BOUND_WORDS;
}
public bool volume_is_surface_owned(uint at) {return (medium_word(at+3u)&0x80000000u)!=0u;}
public bool volume_matches_owner(uint at,uint solid) {
    return solid!=~0u && volume_is_surface_owned(at) && medium_word(at+5u)==solid;
}
public MediumInstance volume_instance_binding(uint index,bool occupied) {
    let base=medium_frame().medium.x;let count=volume_domain_count();
    MediumInstance instance={};instance.program=0xffffffffu;instance.object=0xffffffffu;
    instance.context.inverse=float4x4(float4(1.,0.,0.,0.),float4(0.,1.,0.,0.),float4(0.,0.,1.,0.),float4(0.,0.,0.,1.));
    if(index==count) {
        if((medium_frame().medium.w&1u)!=0u) {
            instance.program=medium_word(base+2u);instance.context.input_base=base+medium_word(base+3u);
        }
    }
#if !VORK_MEDIUM_WORLD_ONLY
    else {
        let at=volume_descriptor(index);
        if(occupied) {
            instance.program=medium_word(at+3u)&0x7fffffffu;instance.object=medium_word(at);
            instance.context.input_base=base+medium_word(at+4u);
            instance.context.inverse=transpose(object_normal(instance.object));
        }
    }
#endif
    return instance;
}
public MediumInstance volume_instance(uint index,float3 o,float3 d,float after,float limit,uint inside_object,bool camera_ray,inout float interval_end) {
    var occupied=true;
#if !VORK_MEDIUM_WORLD_ONLY
    if(index<volume_domain_count()) {
        let at=volume_descriptor(index);
        // A surface-owned medium follows the priority-selected dielectric for this leg.
        if(volume_is_surface_owned(at)) return volume_instance_binding(index,volume_matches_owner(at,inside_object));
        let boundary=volume_interval_boundary(at,o,d,after,limit,~0u,camera_ray);
        interval_end=min(interval_end,boundary.x);
        occupied=boundary.y!=0.;
    }
#endif
    return volume_instance_binding(index,occupied);
}
// An empty boundary table is a structural proof, not another transport model.
// Specialization keeps world-only shaders free of unreachable BVH traversal.
public uint volume_domain_count() {
#if VORK_MEDIUM_WORLD_ONLY
    return 0u;
#else
    return medium_word(medium_frame().medium.x+1u);
#endif
}
