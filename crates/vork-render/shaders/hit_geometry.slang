// High-bit primitive keys name field crossings only in field-capable kernels.
public bool field_primitive(uint primitive) {
#if defined(VORK_NO_IMPLICIT)
    return false;
#else
    return (primitive&0x80000000u)!=0u;
#endif
}
// Shared current-pose hit geometry; no material or surface evaluation.
import vork_constants;
import frame;
import curve_raster;
import stream;
import point_disc;
#include "shadow_terminator_layout.slang"

// Metal binds a pass's hit buffer array through an argument buffer of this type.
public struct RayHitBuffersTable { public StructuredBuffer<uint> buffers[REG_RAY_HIT_BUFFERS]; };
#if defined(VORK_METAL) && defined(VORK_HIT_ATTRIBUTE_TABLE)
[[vk::binding(0,3)]] public ParameterBlock<RayHitBuffersTable> staged_hit_buffers : register(VORK_HIT_REGISTER);
#elif defined(VORK_PACKED_SECONDARY_HITS) || defined(VORK_CAMERA_ATTRIBUTE_TABLE)
[[vk::binding(0,3)]] public StructuredBuffer<uint> staged_hit_buffers[REG_RAY_HIT_BUFFERS];
#endif
// The consuming pass's ray table and hit buffer array (rt::hit_buffers_entry).
public interface IHitGeometry {
    uint word(uint index);
    uint load(uint buffer, uint index);
}
public uint hit_geometry_kind<G:IHitGeometry>(G g,uint record) {
    return g.word(record+REG_HIT_GEOMETRY_KIND)&REG_HIT_KIND_MASK;
}
// A triangle record's fields (registry HIT_TRIANGLE_*).
public bool hit_deformed<G:IHitGeometry>(G g,uint record) {
    return (g.word(record+REG_HIT_GEOMETRY_KIND)&REG_HIT_TRIANGLE_DEFORMED)!=0u;
}
public bool hit_point_row<G:IHitGeometry>(G g,uint record) {
    return (g.word(record+REG_HIT_GEOMETRY_KIND)&REG_HIT_TRIANGLE_POINT_ROW)!=0u;
}
// REG_HIT_TRIANGLE_POINTS_NONE, _COMPACT or _SHARED.
public uint hit_points<G:IHitGeometry>(G g,uint record) {
    return g.word(record+REG_HIT_GEOMETRY_KIND)&REG_HIT_TRIANGLE_POINTS_MASK;
}
// A whole pulled draw: one shape's connectivity serves every live row, and
// HIT_TRIANGLE_ADDRESS is that shape's index count.
public bool hit_shared_shape<G:IHitGeometry>(G g,uint record) {
    return hit_points<G>(g,record)==REG_HIT_TRIANGLE_POINTS_SHARED && !hit_point_row<G>(g,record);
}
// Mesh material callables reconstruct a tangent plane for native surfaces.
public uint callable_instance(uint instance,uint kind) {
    if(kind==REG_HIT_KIND_CURVE) return instance|0x40000000u;
    if(kind==REG_HIT_KIND_SPHERE || kind==REG_HIT_KIND_DISC || kind==REG_HIT_KIND_GAUSSIAN) return instance|0x80000000u;
    return instance;
}
public uint instance_hit_record<G:IHitGeometry>(G g,uint instance) {
    return g.word(instance*REG_RAY_SLOT_WORDS+2u);
}
// Entry-owned immutable geometry snapshot, forwarded through every reader.
public struct RayGeometry : IHitGeometry {
    public StructuredBuffer<uint> words;
#ifdef VORK_METAL
    public ParameterBlock<RayHitBuffersTable> buffers;
    public __init(StructuredBuffer<uint> words,ParameterBlock<RayHitBuffersTable> buffers) {this.words=words;this.buffers=buffers;}
#else
    public StructuredBuffer<uint> buffers[REG_RAY_HIT_BUFFERS];
    public __init(StructuredBuffer<uint> words,StructuredBuffer<uint> buffers[REG_RAY_HIT_BUFFERS]) {this.words=words;this.buffers=buffers;}
#endif
    public uint word(uint index) {return words[index];}
    public uint load(uint buffer,uint index) {
#ifdef VORK_METAL
        return buffers.buffers[buffer][index];
#else
        return buffers[NonUniformResourceIndex(buffer)][index];
#endif
    }
};
// Named geometry attributes (stream.slang); per-scene hit kernels define the count.
#ifndef VORK_ATTRIBUTES
#define VORK_ATTRIBUTES 0
#endif
// POSITION, NORMAL and TANGENT are the current pose; `rest` is the installed position.
public struct HitCorner {
    public float3 POSITION; public float3 rest; public float3 NORMAL; public float2 TEXCOORD_0; public float2 TEXCOORD_1; public float4 COLOR_0; public float4 TANGENT;
#if VORK_ATTRIBUTES > 0
    public float4 attributes[VORK_ATTRIBUTES];
#endif
};
// Object-space corners, the instancing object and its normal transform (the
// ray query's world-to-object rows).
public struct HitTriangle {
#ifdef VORK_HIT_ATTRIBUTE_TABLE
    public uint attribute_buffer, attribute_count;
    public uint3 attribute_corner;
#endif
#ifdef VORK_MESH_SURFACE_CALLS
    public uint instance;
#endif
    public HitCorner c[3]; public float3 face; public uint object; public uint primitive_offset; public float3x3 normal_matrix; };
float hit_float<G:IHitGeometry>(G g,uint buffer, uint i) {return asfloat(g.load(buffer,i));}
public float3 hit_vec3<G:IHitGeometry>(G g,uint buffer, uint i) {return float3(hit_float<G>(g,buffer,i),hit_float<G>(g,buffer,i+1u),hit_float<G>(g,buffer,i+2u));}
public float4 hit_vec4<G:IHitGeometry>(G g,uint buffer, uint i) {return float4(hit_vec3<G>(g,buffer,i),hit_float<G>(g,buffer,i+3u));}
// Current rows may be packed point attributes, gathered poses, or a displaced page.
public float4 point_pose<G:IHitGeometry>(G g,uint record,uint primitive) {
    let row=g.word(record+REG_HIT_POINT_BASE)+primitive*g.word(record+REG_HIT_POINT_STRIDE);
    return hit_vec4<G>(g,g.word(record+REG_HIT_POINT_POSE),row);
}
public float4 sphere_rest_pose<G:IHitGeometry>(G g,uint record,uint primitive) {
    return hit_vec4<G>(g,g.word(record+REG_HIT_POINT_REST),primitive*g.word(record+REG_HIT_POINT_ATTRIBUTE_STRIDE));
}
// A disc row's unit normal: authored, so every pose shares it.
public float3 point_disc_normal<G:IHitGeometry>(G g,uint record,uint primitive) {
    return hit_vec3<G>(g,g.word(record+REG_HIT_POINT_REST),primitive*g.word(record+REG_HIT_POINT_ATTRIBUTE_STRIDE)+4u);
}
// Spheres and discs: analytic surfaces with one row per primitive.
public bool point_surface_kind(uint kind) {return kind==REG_HIT_KIND_SPHERE || kind==REG_HIT_KIND_DISC;}
// An optional attribute: 0xff offsets read the raster default stream's value.
float2 hit_attribute2<G:IHitGeometry>(G g,uint buffer, uint vertex, uint offset) {
    return offset==0xffu ? float2(0.) : float2(hit_float<G>(g,buffer,vertex+offset),hit_float<G>(g,buffer,vertex+offset+1u));
}
float4 hit_attribute4<G:IHitGeometry>(G g,uint buffer, uint vertex, uint offset, float4 fallback) {
    return offset==0xffu ? fallback : hit_vec4<G>(g,buffer,vertex+offset);
}
// A pulled raster draw addresses one copy of the sphere connectivity. Its
// primitive ordinal also carries the point row. Ray records for an individual
// point already address its pose and the original sphere indices directly.
public uint hit_vertex_index<G:IHitGeometry>(G g,uint record,uint index) {
    let indices=g.word(record+3u);
    if (hit_shared_shape<G>(g,record)) {
        let shape_indices=g.word(record+REG_HIT_TRIANGLE_ADDRESS);
        let shape_vertices=g.load(g.word(record),g.word(record+1u)+1u);
        return index/shape_indices*shape_vertices+g.load(indices,index%shape_indices);
    }
    return g.load(indices,g.word(record+4u)+index);
}

// Let Metal callers discard unused triangle fields before returning the record.
#if defined(VORK_METAL) && defined(VORK_QUEUED_PATH)
[ForceInline]
#endif
HitTriangle decode_triangle<G:IHitGeometry, let points:bool>(G g,uint instance, uint primitive, uint object, float3x4 world_to_object) {
    let r=g.word(instance*REG_RAY_SLOT_WORDS+2u);
    let positions=g.word(r);let base=g.word(r+1u);let stride=g.word(r+REG_HIT_TRIANGLE_ADDRESS);
    let attributes=g.word(r+5u);let attribute_base=g.word(r+6u);let attribute_stride=g.word(r+7u);
    let fields=g.word(r+REG_HIT_GEOMETRY_KIND);let channels=g.word(r+9u);
    // Deformed draws read normals/tangents from the pose, static ones from attributes.
    let deformed=hit_deformed<G>(g,r);
    let surface=deformed ? positions : attributes;
    HitTriangle t;t.object=object;
#ifdef VORK_MESH_SURFACE_CALLS
    t.instance=instance;
#endif
#ifdef VORK_HIT_ATTRIBUTE_TABLE
    let table_start=channels>>24u;
    t.attribute_buffer=attributes;
    t.attribute_count=table_start==0xffu || attribute_stride<table_start ? 0u : (attribute_stride-table_start)/4u;
#endif
    t.primitive_offset=points ? g.word(r+10u) : 0u;
    // Disc corners already contain the point frame. Only the draw transform
    // remains. A sphere's placement adds uniform scale, which normalization removes.
    t.normal_matrix=(float3x3)world_to_object;
    if(points && (fields&REG_HIT_TRIANGLE_DISC_FRAME)!=0u) {
        t.normal_matrix=(float3x3)object_normal(object);
    }
    let compact=points && hit_points<G>(g,r)!=REG_HIT_TRIANGLE_POINTS_NONE;
    [ForceUnroll] for (uint corner=0u;corner<3u;corner++) {
        let index=hit_vertex_index<G>(g,r,primitive*3u+corner);
        var p=base+index*stride;var a=attribute_base+index*attribute_stride;
        var c:HitCorner;
        if(compact) {
            // The ray hit table already selects the point instance. Only a whole
            // raster draw has to recover the row from the repeated vertex index.
            // A row record's HIT_TRIANGLE_ADDRESS is its shape address.
            var shape=stride+index*5u;
            p=base;
            a=attribute_base;
#ifndef VORK_QUEUED_PATH
            if (!hit_point_row<G>(g,r)) {
                let count=g.load(positions,base);
                let vertices=g.load(positions,base+1u);
                let row=index/vertices;
                shape=base+2u+count*10u+(index%vertices)*5u;
                p=base+2u+row*10u;
                a=attribute_base+row*attribute_stride;
            }
#endif
            let unit=hit_vec3<G>(g,positions,shape);let row_normal=hit_vec3<G>(g,attributes,a+4u);
            let offset=point_shape_offset(row_normal,unit);
            c.NORMAL=point_shape_normal(row_normal,unit);c.TANGENT=float4(0.);
            c.POSITION=hit_vec3<G>(g,positions,p)+offset*hit_float<G>(g,positions,p+3u)*0.5;
            c.rest=hit_vec3<G>(g,attributes,a)+offset*hit_float<G>(g,attributes,a+3u)*0.5;
            c.TEXCOORD_0=hit_attribute2<G>(g,positions,shape,3u);c.TEXCOORD_1=float2(0.);
        } else {
            let s=deformed ? p : a;
            c.POSITION=hit_vec3<G>(g,positions,p);
            c.rest=deformed ? hit_vec3<G>(g,attributes,a+((fields>>16u)&0xffu)) : c.POSITION;
            c.NORMAL=hit_vec3<G>(g,surface,s+(fields&0xffu));
            c.TANGENT=hit_attribute4<G>(g,surface,s,(fields>>8u)&0xffu,float4(0.));
            c.TEXCOORD_0=hit_attribute2<G>(g,attributes,a,channels&0xffu);
            c.TEXCOORD_1=hit_attribute2<G>(g,attributes,a,(channels>>8u)&0xffu);
        }
        c.COLOR_0=hit_attribute4<G>(g,attributes,a,(channels>>16u)&0xffu,float4(1.));
#if VORK_ATTRIBUTES > 0
        // Named attributes follow colour, one float4 each (VertexLayout::pack).
        let custom=channels>>24u;
        [ForceUnroll] for (uint k=0u;k<VORK_ATTRIBUTES;k++) {
            c.attributes[k]=custom==0xffu || custom+4u*k+4u>attribute_stride ? float4(0.) : hit_vec4<G>(g,attributes,a+custom+4u*k);
        }
#endif
#ifdef VORK_HIT_ATTRIBUTE_TABLE
        t.attribute_corner[corner]=a+table_start;
#endif
        t.c[corner]=c;
    }
    // The BLAS winding: object-space corners in index order.
    let face=cross(t.c[1].POSITION-t.c[0].POSITION,t.c[2].POSITION-t.c[0].POSITION);
    t.face=finite_unit_normal(face,t.c[0].NORMAL);
    return t;
}
// A compact point has a different vertex address calculation. Keep it out of
// the ordinary triangle loop in the fixed engine, including on mixed scenes.
#if defined(VORK_QUEUED_PATH) && !defined(VORK_NO_POINTS)
[noinline]
HitTriangle decode_point_triangle<G:IHitGeometry>(G g,uint instance,uint primitive,uint object,float3x4 inverse) {
    return decode_triangle<G,true>(g,instance,primitive,object,inverse);
}
#endif
#if defined(VORK_METAL) && defined(VORK_QUEUED_PATH)
[ForceInline]
#endif
public HitTriangle hit_triangle<G:IHitGeometry>(G g,uint instance,uint primitive,uint object,float3x4 inverse) {
#if defined(VORK_QUEUED_PATH) && !defined(VORK_NO_POINTS)
    let record=g.word(instance*REG_RAY_SLOT_WORDS+2u);
    if (hit_point_row<G>(g,record) || hit_points<G>(g,record)!=REG_HIT_TRIANGLE_POINTS_NONE)
        return decode_point_triangle<G>(g,instance,primitive,object,inverse);
    return decode_triangle<G,false>(g,instance,primitive,object,inverse);
#elif defined(VORK_NO_POINTS)
    return decode_triangle<G,false>(g,instance,primitive,object,inverse);
#else
    return decode_triangle<G,true>(g,instance,primitive,object,inverse);
#endif
}
public float3x3 hit_positions<G:IHitGeometry>(G g,uint instance,uint primitive,uint object,float3x4 inverse) {
#ifdef VORK_NO_POINTS
    let t=decode_triangle<G,false>(g,instance,primitive,object,inverse);
#else
    let t=decode_triangle<G,true>(g,instance,primitive,object,inverse);
#endif
    return float3x3(t.c[0].POSITION,t.c[1].POSITION,t.c[2].POSITION);
}
// stream.slang varying() at barycentrics `b`: the same object transforms.
public float3 hit_point(HitTriangle t, float3 b) {
    let p=t.c[0].POSITION*b.x+t.c[1].POSITION*b.y+t.c[2].POSITION*b.z;
    return mul(float4(p,1.),object_model(t.object)).xyz;
}
public Varying hit_varying(HitTriangle t, float3 b) {
    let model=object_model(t.object);
    Varying o={};
    let tangent=t.c[0].TANGENT.xyz*b.x+t.c[1].TANGENT.xyz*b.y+t.c[2].TANGENT.xyz*b.z;
    let tag=t.c[0].TANGENT.w;
    o.rest=t.c[0].rest*b.x+t.c[1].rest*b.y+t.c[2].rest*b.z;o.world=hit_point(t,b);
    o.NORMAL=mul(t.c[0].NORMAL*b.x+t.c[1].NORMAL*b.y+t.c[2].NORMAL*b.z,t.normal_matrix);
    o.NORMAL=winding_normal(o.NORMAL,mul(t.face,t.normal_matrix));
    o.TEXCOORD_0=t.c[0].TEXCOORD_0*b.x+t.c[1].TEXCOORD_0*b.y+t.c[2].TEXCOORD_0*b.z;
    o.TEXCOORD_1=abs(tag)>=2. ? float2(0.) : t.c[0].TEXCOORD_1*b.x+t.c[1].TEXCOORD_1*b.y+t.c[2].TEXCOORD_1*b.z;
    o.COLOR_0=t.c[0].COLOR_0*b.x+t.c[1].COLOR_0*b.y+t.c[2].COLOR_0*b.z;
    o.TANGENT=mul(float4(tangent.xyz,0.),model).xyz;
    o.object=t.object;o.position=float4(0.,0.,0.,1.);o.previous_clip=float4(0.,0.,0.,1.);
    // stream.slang: curve strands carry their strand index in TEXCOORD_1 (tangent w flag).
    o.tangent_metadata=float2(tag*sign(dot(cross(model[0].xyz,model[1].xyz),model[2].xyz)),abs(tag)>=2. ? t.c[0].TEXCOORD_1.x : 0.);
#if VORK_ATTRIBUTES > 0
    o.attr0=t.c[0].attributes[0]*b.x+t.c[1].attributes[0]*b.y+t.c[2].attributes[0]*b.z;
#endif
#if VORK_ATTRIBUTES > 1
    o.attr1=t.c[0].attributes[1]*b.x+t.c[1].attributes[1]*b.y+t.c[2].attributes[1]*b.z;
#endif
#if VORK_ATTRIBUTES > 2
    o.attr2=t.c[0].attributes[2]*b.x+t.c[1].attributes[2]*b.y+t.c[2].attributes[2]*b.z;
#endif
#if VORK_ATTRIBUTES > 3
    o.attr3=t.c[0].attributes[3]*b.x+t.c[1].attributes[3]*b.y+t.c[2].attributes[3]*b.z;
#endif
#if VORK_ATTRIBUTES > 4
    o.attr4=t.c[0].attributes[4]*b.x+t.c[1].attributes[4]*b.y+t.c[2].attributes[4]*b.z;
#endif
#if VORK_ATTRIBUTES > 5
    o.attr5=t.c[0].attributes[5]*b.x+t.c[1].attributes[5]*b.y+t.c[2].attributes[5]*b.z;
#endif
#if VORK_ATTRIBUTES > 6
    o.attr6=t.c[0].attributes[6]*b.x+t.c[1].attributes[6]*b.y+t.c[2].attributes[6]*b.z;
#endif
#if VORK_ATTRIBUTES > 7
    o.attr7=t.c[0].attributes[7]*b.x+t.c[1].attributes[7]*b.y+t.c[2].attributes[7]*b.z;
#endif
#if VORK_ATTRIBUTES > 8
#ifdef VORK_STAGE_SCALARS
    [unroll] for(uint i=8u;i<VORK_ATTRIBUTES;i++) set_attribute_extra(o,i-8u,t.c[0].attributes[i]*b.x+t.c[1].attributes[i]*b.y+t.c[2].attributes[i]*b.z);
#else
    [unroll] for(uint i=8u;i<VORK_ATTRIBUTES;i++) o.attr_extra[i-8u]=t.c[0].attributes[i]*b.x+t.c[1].attributes[i]*b.y+t.c[2].attributes[i]*b.z;
#endif
#endif
    return o;
}
// A local smooth receiver envelope on each side of the triangle. The quadratic
// normal variation estimates curvature; the supporting planes also cover
// concave triangles. All positions are relative to one corner, so world
// translation does not enter the products. Both heights are along the unit
// interpolated normal. The far-side envelope uses the reversed normals.
public float4 shadow_terminator_geometry(float3 p[3],float3 n[3],float3 face,float3 b) {
    var smooth=n[0]*b.x+n[1]*b.y+n[2]*b.z;
    if(dot(smooth,face)<0.) {
        [unroll] for(uint i=0u;i<3u;i++) n[i]=-n[i];
        smooth=-smooth;
    }
    let point=p[0]*b.x+p[1]*b.y+p[2]*b.z;
    var front=0.;var back=0.;var quadratic=0.;var cone=0.;
    [unroll] for(uint i=0u;i<3u;i++) {
        var above=0.;var below=0.;
        [unroll] for(uint j=0u;j<3u;j++) {
            let height=dot(p[j]-point,n[i]);
            above=max(above,height);below=max(below,-height);
        }
        front=i==0u ? above : min(front,above);
        back=i==0u ? below : min(back,below);
        cone=max(cone,length(n[i]-face));
        [unroll] for(uint j=i+1u;j<3u;j++)
            quadratic+=b[i]*b[j]*dot(n[j]-n[i],p[j]-p[i]);
    }
    let scale=length(smooth);
    let face_height=scale*max(front,.5*quadratic);
    let far_height=scale*max(back,-.5*quadratic);
    return ShadowTerminatorLayout.pack(face_height,far_height,cone);
}
public float4 hit_shadow_offset(HitTriangle t,float3 b,bool front) {
    let model=object_model(t.object);let side=select(front,1.,-1.);
    let face=hit_face(t)*side;
    float3 p[3];float3 n[3];
    [unroll] for(uint i=0u;i<3u;i++) {
        p[i]=mul(float4(t.c[i].POSITION-t.c[0].POSITION,0.),model).xyz;
        let raw=mul(t.c[i].NORMAL,t.normal_matrix);
        n[i]=finite_unit_normal(raw*side,face);
    }
    return shadow_terminator_geometry(p,n,face,b);
}
public struct SolidExit { public float distance; public float3 normal; public bool found; };
// Normalize geometry before products so equivalent object/local scales do not
// overflow or underflow a boundary normal.
public float3 exit_unit(float3 v) {
    let scale=max(abs(v.x),max(abs(v.y),abs(v.z)));
    return scale>0. ? normalize(v/scale) : float3(0.);
}
public float3 exit_edge(float3 a,float3 b) {
    let edge=b-a;
    // Opposite finite endpoints overflow by at most a factor of two. Halving
    // both endpoints is exact here and preserves the edge direction.
    return all(isfinite(edge)) ? edge : b*.5-a*.5;
}
public float3 exit_face(float3 a,float3 b,float3 c,float3x3 model) {
    // Transform differences before normalization: a tiny local component can
    // become significant under nonuniform scale. Translation never enters it.
    let x=mul(exit_edge(a,b),model);let y=mul(exit_edge(a,c),model);
    let raw=cross(x,y);
    let face=all(isfinite(raw)) && any(raw!=float3(0.)) ? exit_unit(raw) : exit_unit(cross(exit_unit(x),exit_unit(y)));
    // Exit queries already establish an outward crossing. Transport orients
    // this unoriented world plane against its ray, including mirrored objects.
    return face;
}
// Both exit queries use smooth raster normals when their chosen transport
// event crosses the geometric boundary in the right direction. A tilted smooth
// normal must not reflect a TIR ray outside, or refract an escaped ray inside.
public float3 solid_exit_normal(float3 shading,float3 geometric,float3 direction,float eta) {
    let face=select(dot(geometric,direction)<0.,geometric,-geometric);
    let n=select(dot(shading,direction)<0.,shading,-shading);
    let transmitted=refract(direction,n,eta);
    let escapes=dot(transmitted,transmitted)>0.;
    let valid=escapes ? dot(transmitted,face)<0. : dot(reflect(direction,n),face)>0.;
    return valid ? n : face;
}
public float3 solid_exit_normal(float3 interpolated,float3 world_face,float3x3 matrix,float3 direction,float eta) {
    let geometric=exit_unit(world_face);
    let transformed=mul(interpolated,matrix);
    let normal=all(isfinite(transformed)) ? transformed : mul(exit_unit(interpolated),matrix);
    let shading=any(interpolated!=float3(0.)) ? exit_unit(normal) : geometric;
    return solid_exit_normal(shading,geometric,direction,eta);
}
// The world face normal on the object's front (winding) side.
public float3 hit_face(HitTriangle t) {return finite_unit_normal(mul(t.face,t.normal_matrix),float3(0.,0.,1.));}

// Current emitter geometry shares the same transformed/deformed corners as hits.
public struct HitEmitterGeometry { public float3 point; public float3 face; public float area; };
// Uniform object-space solid angle maps to world-space surface area with
// r² |det M| |M^-T n|. Both proposal generation and hit MIS use this Jacobian.
public float sphere_emitter_area(float radius,float3 normal,float3x3 model,float3x3 inverse) {
    return 4.*REG_PI*radius*radius*abs(determinant(model))*length(mul(normal,inverse));
}
// A disc's uniform object-space area maps by the same Jacobian.
public float disc_emitter_area(float radius,float3 normal,float3x3 model,float3x3 inverse) {
    return REG_PI*radius*radius*abs(determinant(model))*length(mul(normal,inverse));
}
public float triangle_emitter_area(HitTriangle t) {
    let model=object_model(t.object);
    let a=mul(float4(t.c[1].POSITION-t.c[0].POSITION,0.),model).xyz;
    let b=mul(float4(t.c[2].POSITION-t.c[0].POSITION,0.),model).xyz;
    return length(cross(a,b))*.5;
}
public HitEmitterGeometry hit_emitter<G:IHitGeometry>(G g,uint instance, uint primitive, uint object, float3x4 inverse, float2 barycentrics) {
    let record=instance_hit_record<G>(g,instance);
    let kind=hit_geometry_kind<G>(g,record);
    if(kind==REG_HIT_KIND_DISC) {
        // The shared triangle warp's radius and angle are already uniform over the disc.
        let sum=barycentrics.x+barycentrics.y;
        let azimuth=sum>0. ? REG_TAU*barycentrics.y/sum : 0.;
        let pose=point_pose<G>(g,record,primitive);
        let normal=point_disc_normal<G>(g,record,primitive);
        float3 u,v;
        point_disc_frame(normal,u,v);
        let model=object_model(object);
        let local=pose.xyz+pose.w*sum*(cos(azimuth)*u+sin(azimuth)*v);
        let world=mul(float4(local,1.),model).xyz;
        let face=finite_unit_normal(mul(normal,(float3x3)inverse),float3(0.,1.,0.));
        return HitEmitterGeometry(world,face,disc_emitter_area(pose.w,normal,(float3x3)model,(float3x3)inverse));
    }
    if(kind==REG_HIT_KIND_SPHERE) {
        // Invert the shared triangle warp to recover the two uniform variates.
        let sum=barycentrics.x+barycentrics.y;
        let y=1.-2.*sum*sum;
        let azimuth=sum>0. ? REG_TAU*barycentrics.y/sum : 0.;
        let radial=sqrt(max(0.,1.-y*y));
        let normal=float3(radial*cos(azimuth),y,radial*sin(azimuth));
        let pose=point_pose<G>(g,record,primitive);
        let model=object_model(object);
        let world=mul(float4(pose.xyz+pose.w*normal,1.),model).xyz;
        let face=finite_unit_normal(mul(normal,(float3x3)inverse),float3(0.,1.,0.));
        return HitEmitterGeometry(world,face,sphere_emitter_area(pose.w,normal,(float3x3)model,(float3x3)inverse));
    }
    let t=hit_triangle<G>(g,instance,primitive,object,inverse);
    let point=hit_point(t,float3(1.-barycentrics.x-barycentrics.y,barycentrics));
    return HitEmitterGeometry(point,hit_face(t),triangle_emitter_area(t));
}

void raster_curve_neighbours<G:IHitGeometry>(G g, uint buffer, uint stride, uint first,
        uint left, float inv, float3 start, float3 end, out float3 preceding, out float3 following) {
    preceding=start;
    following=end;
    if(left>0u) {
        preceding=hit_vec4<G>(g,buffer,first-stride).xyz;
        if(all(preceding==start)) preceding=hit_vec4<G>(g,buffer,first-3u*stride).xyz;
    }
    if(float(left+1u)*inv<0.99999994) {
        following=hit_vec4<G>(g,buffer,first+4u*stride).xyz;
        if(all(following==end)) following=hit_vec4<G>(g,buffer,first+6u*stride).xyz;
    }
}

public float3 raster_curve_pose<G:IHitGeometry>(G g, uint record, uint primitive, uint corner,
        uint buffer, uint stride, uint offset) {
    let map = g.word(record + 1u);
    let row = (primitive / 144u) * 5u;
    let first = g.load(map, row) * stride + offset;
    let left=g.load(map,row+3u);
    let inv=asfloat(g.load(map,row+4u));
    let a=hit_vec4<G>(g,buffer,first);
    let d=hit_vec4<G>(g,buffer,first+3u*stride);
    float3 preceding,following;
    raster_curve_neighbours<G>(g,buffer,stride,first,left,inv,a.xyz,d.xyz,preceding,following);
    let vertex = curve_raster_vertex(a, hit_vec4<G>(g, buffer, first + stride),
        hit_vec4<G>(g, buffer, first + 2u * stride), d,
        preceding, following, left, inv, primitive % 144u, corner);
    return vertex.position;
}

HitTriangle raster_curve_triangle<G:IHitGeometry>(G g,uint r,uint draw,uint primitive,uint object,float3x4 inverse) {
    let span=primitive/144u;
    let map=g.word(r+1u);
    let row=span*5u;
    let first=g.load(map,row)*4u;
    let key=g.load(map,row+1u);
    let strand=g.load(map,row+2u);
    let left=g.load(map,row+3u);
    let inverse_count=asfloat(g.load(map,row+4u));
    let controls=g.word(r);
    let a=hit_vec4<G>(g,controls,first);
    let b=hit_vec4<G>(g,controls,first+4u);
    let c=hit_vec4<G>(g,controls,first+8u);
    let d=hit_vec4<G>(g,controls,first+12u);
    let attrs=g.word(r+3u);let stride=g.word(r+4u);
    HitTriangle tri={};
    tri.object=object;tri.normal_matrix=(float3x3)inverse;
    tri.primitive_offset=strand-primitive;
#ifdef VORK_MESH_SURFACE_CALLS
    tri.instance=draw;
#endif
    float3 preceding,following;
    raster_curve_neighbours<G>(g,controls,4u,first,left,inverse_count,a.xyz,d.xyz,preceding,following);
    for(uint i=0u;i<3u;i++) {
        let v=curve_raster_vertex(a,b,c,d,preceding,following,left,inverse_count,primitive%144u,i);
        HitCorner h={};
        h.POSITION=v.position;
        h.rest=g.word(r+7u)!=0u ? raster_curve_pose<G>(g,r,primitive,i,g.word(r+6u),4u,0u) : v.position;
        h.NORMAL=v.normal;h.TANGENT=float4(v.tangent,2.);
        h.TEXCOORD_0=v.uv;h.TEXCOORD_1=float2(float(strand),0.);
        let off=key*stride;
        h.COLOR_0=lerp(hit_vec4<G>(g,attrs,off),hit_vec4<G>(g,attrs,off+stride),v.t);
#if VORK_ATTRIBUTES > 0
        for(uint k=0u;k<VORK_ATTRIBUTES;k++) {
            let start=off+4u+4u*k;
            h.attributes[k]=stride==0u ? float4(0.) : lerp(hit_vec4<G>(g,attrs,start),hit_vec4<G>(g,attrs,start+stride),v.t);
        }
#endif
        tri.c[i]=h;
    }
    tri.face=finite_unit_normal(cross(tri.c[1].POSITION-tri.c[0].POSITION,tri.c[2].POSITION-tri.c[0].POSITION),tri.c[0].NORMAL);
    return tri;
}

// A camera triangle and its world-space corners, shared by retained evaluation
// and the collector's zero-opacity proof.
public struct SurfaceTriangle { public HitTriangle t; public uint primitive; public float3 p0; public float3 p1; public float3 p2; };
public SurfaceTriangle surface_triangle<G:IHitGeometry>(G g,uint draw, uint primitive, uint object) {
    if(field_primitive(primitive)) {
        SurfaceTriangle st={};st.t.object=object;st.primitive=primitive;
        for(uint i=0u;i<3u;i++) st.t.c[i].COLOR_0=float4(1.);
        return st;
    }
    let normal=object_normal(object);
    let r=g.word(draw*REG_RAY_SLOT_WORDS+2u);
    let inverse=float3x4(normal[0],normal[1],normal[2]);
    HitTriangle t;
    // A scene without curves has no curve hit records: leave the ring rebuild out.
#ifndef VORK_NO_CURVES
    if(hit_geometry_kind<G>(g,r)==REG_HIT_KIND_CURVE) t=raster_curve_triangle<G>(g,r,draw,primitive,object,inverse);
    else
#endif
    t=hit_triangle<G>(g,draw,primitive,object,inverse);
    let model=object_model(object);
    return SurfaceTriangle(t,primitive,mul(float4(t.c[0].POSITION,1.),model).xyz,mul(float4(t.c[1].POSITION,1.),model).xyz,mul(float4(t.c[2].POSITION,1.),model).xyz);
}
