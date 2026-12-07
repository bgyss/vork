import vork;
import std.procedurals;

// Linear diffuse reflectance and microsurface roughness for a repeating
// sedimentary sequence. Homogeneous terrain uses the weathered sandstone.
float4 terrain_bed(uint index) {
    switch (index % 6u) {
        case 0: return float4(0.24, 0.115, 0.068, 0.83); // ferruginous sandstone
        case 1: return float4(0.34, 0.29, 0.218, 0.68);  // buff limestone
        case 2: return float4(0.11, 0.076, 0.063, 0.91); // shale
        case 3: return float4(0.165, 0.158, 0.145, 0.72);
        case 4: return float4(0.29, 0.174, 0.095, 0.82);
        default: return float4(0.105, 0.097, 0.089, 0.88);
    }
}

// Height and analytic planar derivatives of smooth, irregularly intersecting
// fractures. Fold only the coarse octave to leave angular breaks among grains.
float3 terrain_grain(float2 p, int seed) {
    int2 k = int2(floor(p));
    float2 f = frac(p);
    float2 t = f*f*(3.-2.*f);
    float2 dt = 6.*f*(1.-f);
    float a = tex_random(int3(k,seed));
    float b = tex_random(int3(k+int2(1,0),seed));
    float c = tex_random(int3(k+int2(0,1),seed));
    float d = tex_random(int3(k+int2(1,1),seed));
    return float3(lerp(lerp(a,b,t.x),lerp(c,d,t.x),t.y)-0.5,
                  dt.x*lerp(b-a,d-c,t.y), dt.y*lerp(c-a,d-b,t.x));
}

float3 terrain_fracture(float2 p, int seed, float2 resolved, float broad_weight) {
    float2 u = float2(0.89,0.46), v = float2(-u.y,u.x);
    float3 coarse = terrain_grain(float2(dot(p,u)*1.6,dot(p,v)*3.1),seed);
    float3 fine = terrain_grain(p*10.7,seed+1);
    float2 gradient = resolved.x*sign(coarse.x)*(1.6*u*coarse.y + 3.1*v*coarse.z);
    gradient *= broad_weight;
    return float3(lerp(0.18,abs(coarse.x),resolved.x) + 0.21*resolved.y*fine.x,
                  gradient + 2.247*resolved.y*fine.yz);
}

public float terrain_exposure(float soil, float wear, float slope) {
    float bare = 1.-smoothstep(0.06,0.85,soil);
    return bare*(0.30+0.70*max(smoothstep(0.25,0.95,slope),smoothstep(0.05,1.5,wear)));
}

public struct TerrainAttributes {
    public Attribute<float> slope;
    public Attribute<float> curvature;
    public Attribute<float> flow;
    public Attribute<float> soil;
    public Attribute<float> talus;
    public Attribute<float> deposition;
    public Attribute<float> wear;
};

// The material owns its buffer binding. Homogeneous terrain has zero beds.
public interface ITerrainBeds {
    uint count();
    float thickness(uint index);
}

public Closure terrain_surface<T : ITerrainBeds>(
    ShadingContext ctx, TerrainAttributes a, float bed_height, T beds,
    out float4 rock, out float exposure, float broad_weight = 1.)
{
    float3 p = world_to_object(ctx,ctx.POSITION);
    float3 n = normalize(world_normal_to_object(ctx,ctx.NORMAL));
    float slope = read_attribute(a.slope,ctx).value;
    float cover = max(0.,read_attribute(a.soil,ctx).value);
    // Total removed rock thickness already includes wear from hard beds.
    float wear = read_attribute(a.wear,ctx).value;
    float hollow = smoothstep(0.,0.12,-read_attribute(a.curvature,ctx).value);
    float settled = read_attribute(a.deposition,ctx).value;
    float flow = max(0.,read_attribute(a.flow,ctx).value);
    float sorted = flow/(flow+64.);
    float loose = max(0.,read_attribute(a.talus,ctx).value);
    float talus = smoothstep(0.025,0.48,loose)*saturate(2.*loose/max(0.05,cover));
    float exposed = terrain_exposure(cover,wear,slope);
    float fines = smoothstep(0.12,1.6,settled)*(0.25+0.75*max(hollow,sorted));
    float growth = smoothstep(0.18,1.3,cover)*(1.-smoothstep(0.27,0.78,slope));

    // Suppress detail once the projected pixel spans its wavelength. The
    // differentials live in world space, so include the instance scale.
    float3 dx = world_vector_to_object(ctx,ctx.position_dx);
    float3 dy = world_vector_to_object(ctx,ctx.position_dy);
    float footprint = max(length(dx),length(dy));
    float2 resolved = 1.-smoothstep(float2(0.08,0.025),float2(0.4,0.10),footprint);
    NoiseOptions broadOptions = NoiseOptions();
    broadOptions.scale = 0.021;
    broadOptions.detail = 0.;
    float broad = 2.*noise(p, broadOptions)-1.;
    NoiseOptions patchOptions = NoiseOptions();
    patchOptions.scale = 1.;
    patchOptions.detail = 0.;
    float patch = 2.*noise(p*0.29 + 1.6*broad, patchOptions)-1.;
    patch *= 1.-smoothstep(0.65,3.4,footprint);
    float4 bed = float4(0.22,0.172,0.13,0.80);
    uint bed_count = beds.count();
    float total = 0.;
    for (uint k=0; k<bed_count; ++k) total += beds.thickness(k);
    if (total > 0.) {
        float phase = bed_height-total*floor(bed_height/total);
        for (uint k=0; k<bed_count; ++k) {
            float thickness = beds.thickness(k);
            if (phase < thickness) {
                bed = terrain_bed(k);
                // A weathered contact grades into the adjacent bed. Bound the
                // transition by the thickness so thin seams retain their core.
                float edge = min(0.23*thickness,0.09+0.055*patch);
                uint previous = k == 0 ? bed_count-1 : k-1;
                uint next = (k+1) % bed_count;
                bed = lerp(bed,terrain_bed(previous),0.5*(1.-smoothstep(0.,edge,phase)));
                bed = lerp(bed,terrain_bed(next),0.5*(1.-smoothstep(0.,edge,thickness-phase)));
                break;
            }
            phase -= thickness;
        }
    }
    float3 w = n*n;
    float3 yz = terrain_fracture(p.yz,11,resolved,broad_weight), b = terrain_fracture(p.xz,29,resolved,broad_weight), c = terrain_fracture(p.xy,53,resolved,broad_weight);
    float grain = dot(w,float3(yz.x,b.x,c.x));
    float3 grad = w.x*float3(0,yz.yz) + w.y*float3(b.y,0,b.z) + w.z*float3(c.yz,0);
    float vegetation = saturate(0.48+0.95*broad+0.38*patch);
    float3 ground = lerp(float3(0.094,0.061,0.039),
                         lerp(float3(0.083,0.077,0.036),float3(0.038,0.057,0.021),vegetation),growth);
    float3 sediment = lerp(float3(0.212,0.155,0.103),float3(0.122,0.097,0.071),sorted);
    float3 debris = lerp(float3(0.127,0.108,0.094),float3(0.228,0.189,0.151),
                         saturate(0.34+0.71*patch+0.65*grain));
    float3 color = lerp(lerp(lerp(ground,sediment,fines),debris,talus),bed.rgb,exposed);
    float relief = lerp(lerp(0.018,0.10,talus),0.047,exposed);
    Closure m = {};
    float variation = 1.+0.28*broad+0.25*patch+0.24*(grain-0.18);
    m.base_color = color*variation;
    m.specular_roughness = saturate(lerp(lerp(lerp(0.94,0.87,fines),0.82,talus),bed.a,exposed)+0.05*patch);
    m.geometry_normal = object_normal_to_world(ctx,normalize(n-relief*(grad-n*dot(n,grad))));
    rock = float4(bed.rgb*variation,saturate(bed.a+0.05*patch));
    exposure = exposed;
    return m;
}
