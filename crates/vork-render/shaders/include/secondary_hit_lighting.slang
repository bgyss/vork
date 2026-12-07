import light_connection;

struct SecondaryHitWorld<P:IProgram> : IHitWorld {
    float2 sample;
    float2 footprint;
    __init(float2 sample,float2 footprint) {
        this.sample=sample;
        this.footprint=footprint;
    }
    float2 glossy_footprint() {return footprint;}
    float3 color(HitSurface hit,Response response,float exposure) {
        return traced_hit_world_color<P,RayGeometry>(RayGeometry(ray_alpha,ray_hit_buffers),ray_scene,ray_alpha,hit,response,exposure,sample,footprint);
    }
};
struct SecondaryShadows<V:IVariant,P:IProgram> : IShadows {
#ifdef VORK_NATIVE_CURVES
    static float3 curve_origin(uint object,uint strand,float3 world,float3 error,float3 outward,float3 direction) {
        return curve_strand_origin(ray_scene,RayGeometry(ray_alpha,ray_hit_buffers),object,strand,world,error,outward,direction);
    }
#endif
    override static float glossy_visibility(float3 world,float3 face,float3 error,float3 direction,float2 footprint) {return hit_glossy_visibility<P,RayGeometry>(RayGeometry(ray_alpha,ray_hit_buffers),ray_scene,ray_alpha,world,face,error,direction,footprint);}
    static const bool probe_rays=true;
    static bool probe_visible(float3 world,float3 normal,float3 position_error,float3 probe) {return probe_connection_visible<P,RayGeometry>(RayGeometry(ray_alpha,ray_hit_buffers),ray_scene,ray_alpha,world,normal,position_error,probe);}
    static uint integration_count(uint index,out float3 normalization) {let count=index==0xffffffffu ? sample_count() : 1u;normalization=float3(float(count));return count;}
    static float3 integration_sample(uint tap,inout uint index,inout float3 world) {if(index==0xffffffffu) {index=tap;}return float3(1.);}
    static uint sample_count() {return secondary_sample_count();}
    static float3 visibility_direction(float3 world,float3 normal,LightValues record,uint light,float3 direction,float distance,float3 position_error,uint index,uint count,bool fibre=false) {
        return visibility_by_lobe(world,normal,record,light,direction,distance,position_error,index,count,fibre).diffuse;
    }
    override static RasterShadowVisibility visibility_by_lobe(float3 world,float3 normal,LightValues record,uint light,float3 direction,float distance,float3 position_error,uint index,uint count,bool fibre=false) {return hit_shadow_direction<P,RayGeometry,V>(RayGeometry(ray_alpha,ray_hit_buffers),ray_scene,ray_alpha,light,world,normal,position_error,direction,distance,index,count,false);}
    override static bool rough_sheet_direct() {return true;}
    static const bool subsurface=true;
    static float thickness(uint object,float3 world,float3 direction) {return subsurface_exit(ray_scene,object,world,direction);}
};
