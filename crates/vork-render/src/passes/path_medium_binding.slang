import medium_call;
import vork;
import vork_medium_point;
import material;
[noinline]
public MediumSample path_medium_coefficients(uint id,float3 p,MediumTransportContext context) {
    MediumCall data={};
    data.position=p;
    data.local_position=mul(float4(p,1.),context.inverse).xyz;
    data.base=context.input_base;
    data.wavelength=vork_path_wavelength;

#ifdef VORK_DIRECT_MEDIUM
    VORK_DIRECT_MEDIUM(material_words[frame.medium.x+14u]+id,data);
#elif defined(VORK_METAL)
    data=metal_path_call(material_words[frame.medium.x+14u]+id,data,vork_table_args);
#else
    CallShader(material_words[frame.medium.x+14u]+id,data);
#endif
    return data.sample;
}
public bool path_medium_homogeneous(uint id) { let base=frame.medium.x; return (material_words[base+material_words[base+16u]+id]&1u)!=0u; }
