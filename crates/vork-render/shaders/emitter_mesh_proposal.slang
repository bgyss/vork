import loop_bound;
// Current area/emission mesh proposal over conservative, immutable source support.
// Read current corners through the consumer's existing hit geometry; own no
// geometry buffers, random stream, footprint or surface/emission evaluator.
import hit_geometry;
import light_tree;
import frame;
import vork_constants;
import stream;

public struct EmitterTriangle { public uint instance; public uint object; public uint primitive; public float2 barycentrics; public float probability; };
public uint emitter_mesh_source<G:IHitGeometry>(G g,uint base, uint source) {
    return base+3u+(g.word(base+2u)&0x7fffffffu)+source*3u;
}
public uint emitter_mesh_leaves(uint count) {return count<=1u ? 1u : (1u<<(firstbithigh(count-1u)+1u));}
// Invert the immutable cumulative triangle counts, independently of weighting.
public EmitterTriangle emitter_mesh_triangle<G:IHitGeometry>(G g,uint base,uint triangle) {
    let count=g.word(base);
    var low=0u;var high=count;
    for(uint comparisons=0u;;comparisons++) {
        if(!(low<high)) break;
        if(loop_exhausted(comparisons,REG_U32_SEARCH_STEPS,REG_LOOP_SITE_EMITTER_TRIANGLE_SEARCH)) return (EmitterTriangle)0;
        let middle=low+(high-low)/2u;if (triangle<g.word(emitter_mesh_source<G>(g,base,middle)+2u)) {high=middle;} else {low=middle+1u;}}
    let record=emitter_mesh_source<G>(g,base,low);
    EmitterTriangle result={};result.instance=g.word(record);result.object=g.word(record+1u);
    result.primitive=triangle-(low==0u ? 0u : g.word(emitter_mesh_source<G>(g,base,low-1u)+2u));
    return result;
}
public struct MeshPlacement {
    public uint record;
    public uint triangleStart;
    public uint count;
    public uint topStart;
    public uint subtree;
    public bool point_row() {return subtree==0xffffffffu;}
    public bool point_disc() {return subtree==0xfffffffdu;}
    public bool point_source() {return subtree>=0xfffffffdu;}
    public bool shared_guide() {return subtree!=0u && !point_source();}
};
public uint mesh_directory<G:IHitGeometry>(G g, uint base) {
    return emitter_mesh_source<G>(g,base,g.word(base));
}
public bool mesh_shared<G:IHitGeometry>(G g,uint base) {return (g.word(base+2u)>>31u)!=0u;}
public uint mesh_top_count<G:IHitGeometry>(G g,uint base) {
    if(mesh_shared<G>(g,base)) return g.word(mesh_directory<G>(g,base));
    return g.word(base+1u);
}
public MeshPlacement mesh_placement<G:IHitGeometry>(G g,uint base,uint source) {
    let rec=emitter_mesh_source<G>(g,base,source);
    let begin=source>0u ? g.word(rec-1u) : 0u;
    MeshPlacement p={rec,begin,g.word(rec+2u)-begin,begin,0u};
    if(mesh_shared<G>(g,base)) {
        let entry=mesh_directory<G>(g,base)+1u+2u*source;
        p.topStart=source>0u ? g.word(entry-2u) : 0u;
        p.subtree=g.word(entry+1u);
    }
    return p;
}
public MeshPlacement mesh_top_placement<G:IHitGeometry>(G g,uint base,uint leaf) {
    uint low=0u, high=g.word(base);
    // At most 32 halvings for the u32 placement count, including a miss.
    for(uint comparisons=0u; comparisons<REG_U32_SEARCH_STEPS && low<high; comparisons++) {
        let mid=low+(high-low)/2u;
        uint end;
        if(mesh_shared<G>(g,base)) end=g.word(mesh_directory<G>(g,base)+1u+2u*mid);
        else end=g.word(emitter_mesh_source<G>(g,base,mid)+2u);
        if(leaf<end) high=mid; else low=mid+1u;
    }
    return mesh_placement<G>(g,base,low);
}
// Sibling means cover equal leaf counts. Form their ratio without adding
// potentially large finite masses; both sampling and PDF reconstruction use it.
float emitter_mesh_left_probability(float left,float right) {
    // Native division can form a reciprocal that flushes to zero for large
    // finite denominators. A shared power-of-two scale preserves the ratio
    // while keeping both reciprocals and products in the normal range.
    let exponent=int((asuint(max(left,right))>>23u)&255u)-127;
    let scale=asfloat(uint(127-exponent/2)<<23u);
    left*=scale;right*=scale;
    if(left>=right) {return left>0. ? 1./(1.+right/left) : 0.;}
    let ratio=left/right;return ratio/(1.+ratio);
}
// Caller supplies the current world-space triangle area, never rest-pose area.
public float emitter_mesh_pdf<G:IHitGeometry>(G g,uint base, uint instance, float area, float3 from, float3 point, float3 face) {
    if (g.word(base)==0u || g.word(base+3u+instance)==0xffffffffu) {return 0.;}
    let delta=point-from;let squared=dot(delta,delta);
    let cosine=abs(dot(face,normalize(delta)));
    return area>0. && cosine>0. ? squared/(area*cosine) : 0.;
}


float mesh_node_score(StructuredBuffer<float> distribution,uint offset,uint leaves,uint node,float3 world) {
    node+=offset;
    let stride=2u*leaves;
    let center=float3(distribution[stride+node],distribution[2u*stride+node],distribution[3u*stride+node]);
    let area=distribution[4u*stride+node];
    let r=center-world;
    return distribution[5u*stride+node]/max(max(dot(r,r),area/(2.*REG_PI)),1e-12);
}
// Convolve the reflected and refracted directions with the angular extent
// of the family. The diffuse component supplies a broad incidence guide.
public struct FamilyLobes {
    public float3 reflected;
    public float3 transmitted;
    public float roughness;
    public float3 weights;
    public float response(float3 axis,float extent_squared) {
        let width=clamp(roughness*roughness+extent_squared,.002,1.);
        let offset=1.-clamp(float2(dot(axis,reflected),dot(axis,transmitted)),-1.,1.);
        let tail=width+offset;
        return weights.x+dot(weights.yz,width/(tail*tail));
    }
    public float analytic_response(LightTreeNode root,float3 world) {
        if(light_tree_infinite(root)) return 1.;
        let center=.5*root.lower_power.xyz+.5*root.upper_infinite.xyz-world;
        let extent=.5*root.upper_infinite.xyz-.5*root.lower_power.xyz;
        let d2=max(dot(center,center),1e-12);
        return response(center*rsqrt(d2),dot(extent,extent)/d2);
    }
};
public float mesh_family_score<G:IHitGeometry>(G g,uint base,StructuredBuffer<float> weights,float3 world,float4 receiver,FamilyLobes lobes) {
    let leaves=emitter_mesh_leaves(mesh_top_count(g,base));
    let stride=2u*leaves;
    let delta=float3(weights[stride+1u],weights[2u*stride+1u],weights[3u*stride+1u])-world;
    let cosine=dot(receiver.xyz,delta)*rsqrt(max(dot(delta,delta),1e-12));
    let incidence=receiver.w>0. ? abs(cosine) : cosine;
    let d2=max(dot(delta,delta),1e-12);
    let response=lobes.response(delta*rsqrt(d2),weights[4u*stride+1u]/(REG_PI*d2));
    return float(leaves)*mesh_node_score(weights,0u,leaves,1u,world)*max(.1,incidence)*response;
}
float mesh_split(StructuredBuffer<float> distribution,uint offset,uint leaves,uint parent,float3 world) {
    let left=mesh_node_score(distribution,offset,leaves,2u*parent,world);
    let right=mesh_node_score(distribution,offset,leaves,2u*parent+1u,world);
    // A distant receiver can underflow both scores. Split by positive flux
    // in that case so the walk never enters a padded subtree.
    if(max(left,right)<=0. || !isfinite(left) || !isfinite(right)) {
        let flux=offset+10u*leaves;
        return emitter_mesh_left_probability(distribution[flux+2u*parent],distribution[flux+2u*parent+1u]);
    }
    return emitter_mesh_left_probability(left,right);
}

float mesh_branch(StructuredBuffer<float> weights,uint offset,uint leaves,uint node,bool guided,float3 receiver) {
    if(guided) return mesh_split(weights,offset,leaves,node,receiver);
    return emitter_mesh_left_probability(weights[offset+2u*node],weights[offset+2u*node+1u]);
}
uint mesh_descend(StructuredBuffer<float> weights,uint offset,uint leaves,bool guided,float3 receiver,inout float choice) {
    uint node=1u;
    let depth=uint(firstbithigh(leaves));
    for(uint level=0u;;level++) {
        if(node>=leaves) break;
        if(loop_exhausted(level,depth,REG_LOOP_SITE_MESH_TREE_DESCENT)) return 0u;
        let p=mesh_branch(weights,offset,leaves,node,guided,receiver);
        if(choice<p) {choice/=p;node*=2u;}
        else {choice=(choice-p)/(1.-p);node=2u*node+1u;}
        choice=min(choice,asfloat(0x3f7fffffu));
    }
    return node-leaves;
}
float mesh_replay(StructuredBuffer<float> weights,uint offset,uint leaves,uint leaf,bool guided,float3 receiver) {
    float probability=1.;
    for(uint node=leaves+leaf;node>1u;node/=2u) {
        let parent=node/2u;
        if(max(weights[offset+2u*parent],weights[offset+2u*parent+1u])<=0. && !guided) return 0.;
        let p=mesh_branch(weights,offset,leaves,parent,guided,receiver);
        probability*=((node&1u)!=0u ? 1.-p : p);
    }
    return probability;
}
public float mesh_probability<G:IHitGeometry>(G g,uint base,uint instance,uint primitive,StructuredBuffer<float> weights,bool guided,float3 receiver) {
    if(g.word(base)==0u || g.word(base+3u+instance)==0xffffffffu || weights[1]<=0.) return 0.;
    let p=mesh_placement<G>(g,base,g.word(base+3u+instance));
    let leaves=emitter_mesh_leaves(mesh_top_count<G>(g,base));
    let mixture=guided ? (weights[10u*leaves+1u]>0. ? .01 : 1.) : REG_MESH_SOURCE_UNIFORM_MIX;
    float weighted=mesh_replay(weights,0u,leaves,p.topStart+(p.subtree==0u ? primitive : 0u),guided,receiver);
    if(p.point_source()) {
        weighted/=float(p.count);
    } else if(p.shared_guide()) {
        let local=guided ? mul(object_normal(g.word(p.record+1u)),float4(receiver,1.)).xyz : float3(0.);
        weighted*=mesh_replay(weights,p.subtree,emitter_mesh_leaves(p.count),primitive,guided,local);
    }
    // The defensive component of a shared tree draws a placement and then
    // a primitive on independent coordinates. A single FP32 coordinate
    // cannot address the flattened triangle space of a dense instance set.
    let uniformPdf=mesh_shared<G>(g,base) ? (1./float(g.word(base)))/float(p.count) : 1./float(g.word(base+1u));
    return mixture*uniformPdf+(1.-mixture)*weighted;
}
public float emitter_mesh_probability<G:IHitGeometry>(G g,uint base,uint instance,uint primitive,StructuredBuffer<float> weights) {
    return mesh_probability<G>(g,base,instance,primitive,weights,false,float3(0.));
}
// High half of bits * count, using 16-bit limbs to keep shader arithmetic
// at 32 bits. The full-width draw can address triangles between lattice taps.
uint point_primitive(uint bits,uint count) {
    let low=bits&0xffffu;let high=bits>>16u;
    let countLow=count&0xffffu;let countHigh=count>>16u;
    let carry=high*countLow+((low*countLow)>>16u);
    let middle=low*countHigh+(carry&0xffffu);
    return high*countHigh+(carry>>16u)+(middle>>16u);
}
public EmitterTriangle mesh_select<G:IHitGeometry>(G g,uint base,float3 u,uint primitiveBits,StructuredBuffer<float> weights,bool guided,float3 receiver,out float2 square) {
    square=float2(0.);
    if(weights[1]<=0.) return emitter_mesh_triangle<G>(g,base,0u);
    let leaves=emitter_mesh_leaves(mesh_top_count<G>(g,base));
    let mixture=guided ? (weights[10u*leaves+1u]>0. ? .01 : 1.) : REG_MESH_SOURCE_UNIFORM_MIX;
    var choice=min(u.x,asfloat(0x3f7fffffu));
    let uniform=u.z<mixture;
    let point=(u.z-(uniform ? 0. : mixture))/(uniform ? mixture : 1.-mixture);
    EmitterTriangle result={};
    var radial=u.y;
    if(uniform && mesh_shared<G>(g,base)) {
        let sources=g.word(base);
        let coordinate=choice*float(sources);
        let source=min(uint(coordinate),sources-1u);
        let p=mesh_placement<G>(g,base,source);
        result.instance=g.word(p.record);result.object=g.word(p.record+1u);
        if(p.point_source()) {
            result.primitive=point_primitive(primitiveBits,p.count);
        } else {
            result.primitive=min(uint(u.y*float(p.count)),p.count-1u);
            radial=frac(frac(coordinate)+frac(u.y*float(p.count)));
        }
    } else if(uniform) {
        let count=g.word(base+1u);
        result=emitter_mesh_triangle<G>(g,base,min(uint(choice*float(count)),count-1u));
    } else {
        let leaf=mesh_descend(weights,0u,leaves,guided,receiver,choice);
        let p=mesh_top_placement<G>(g,base,leaf);
        result.instance=g.word(p.record); result.object=g.word(p.record+1u);
        result.primitive=leaf-p.topStart;
        if(p.point_source()) {
            result.primitive=point_primitive(primitiveBits,p.count);
        } else if(p.shared_guide()) {
            var primitiveChoice=min(u.y,asfloat(0x3f7fffffu));
            let local=guided ? mul(object_normal(result.object),float4(receiver,1.)).xyz : float3(0.);
            result.primitive=mesh_descend(weights,p.subtree,emitter_mesh_leaves(p.count),guided,local,primitiveChoice);
            radial=frac(choice+primitiveChoice);
        }
    }
    result.probability=mesh_probability<G>(g,base,result.instance,result.primitive,weights,guided,receiver);
    square=float2(radial,point);
    return result;
}
public float2 emitter_area_barycentrics(float2 square) {
    let radius=sqrt(square.x);
    let b=radius*(1.-square.y);
    return float2(b,radius-b);
}
public EmitterTriangle emitter_mesh_sample<G:IHitGeometry>(G g,uint base,float3 u,uint primitiveBits,StructuredBuffer<float> distribution) {
    float2 square;
    var result=mesh_select<G>(g,base,u,primitiveBits,distribution,false,float3(0.),square);
    result.barycentrics=emitter_area_barycentrics(square);
    return result;
}
