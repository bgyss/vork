//! Typed, install-resolved vertex attribute handles. Packing remains kernel-private.
pub(crate) fn module(native: bool) -> String {
    let mut source = String::from(
        r#"public struct Attribute<T> {
    internal uint address;
    internal T type_witness;
    public __init() { address=0xffffffffu; }
};
public Attribute<T> vork_attribute_handle<T>(uint address) {
    Attribute<T> a;
    a.address=address;
    return a;
}
public uint vork_slot<T>(Attribute<T> a) { return a.address; }
public struct AttributeSample<T> { public T value; public T dx; public T dy; };
public struct DisplacementContext { public float3 POSITION; public float3 NORMAL; public float time; };

struct AttributeBinding {
    uint slot;
    uint channel;
    float4 scale;
};

AttributeBinding attribute_binding(uint address) {
    let descriptor=vork_input_word(address);
    let scale=asfloat(uint4(vork_input_word(address+1u),vork_input_word(address+2u),
                            vork_input_word(address+3u),vork_input_word(address+4u)));
    return {descriptor&255u,descriptor>>8u,scale};
}

float4 attribute_project(AttributeBinding binding,float4 raw) {
    if(binding.channel<4u) raw=float4(raw[binding.channel]);
    return raw*binding.scale;
}
"#,
    );
    let sample = if native {
        "let raw=material_attribute_sample(binding.slot);\n    \
         let value=raw.value;let dx=raw.dx;let dy=raw.dy;"
    } else {
        source.push_str(
            "float4 attribute_probe(uint slot,uint differential) { \
             __target_switch { case wgsl: __intrinsic_asm \"vork_attribute($0, $1)\"; } }\n",
        );
        "let value=attribute_probe(binding.slot,0u);\n    \
         let dx=attribute_probe(binding.slot,1u);\n    \
         let dy=attribute_probe(binding.slot,2u);"
    };
    let value_reader = if native {
        "material_attribute"
    } else {
        "attribute_probe"
    };
    for (ty, swizzle) in [
        ("float", ".x"),
        ("float2", ".xy"),
        ("float3", ".xyz"),
        ("float4", ""),
    ] {
        source.push_str(&format!(
            "public AttributeSample<{ty}> read_attribute(Attribute<{ty}> a, ShadingContext ctx) {{\n    \
             let binding=attribute_binding(a.address);\n    {sample}\n    \
             AttributeSample<{ty}> s;\n    \
             s.value=attribute_project(binding,value){swizzle};\n    \
             s.dx=attribute_project(binding,dx){swizzle};\n    \
             s.dy=attribute_project(binding,dy){swizzle};\n    \
             return s;\n}}\n"
        ));
        source.push_str(&format!(
            "public {ty} read_attribute(Attribute<{ty}> a, DisplacementContext ctx) {{\n    \
             let binding=attribute_binding(a.address);\n    \
             return attribute_project(binding,{value_reader}(binding.slot,0u)){swizzle};\n}}\n"
        ));
    }
    let words = if native { "material_instance_words(binding.slot)" } else { "asuint(attribute_probe(binding.slot,0u))" };
    for scalar in ["int","uint"] {
        for (width,swizzle) in [(1,".x"),(2,".xy"),(3,".xyz"),(4,"")] {
            let ty = if width==1 {scalar.to_owned()} else {format!("{scalar}{width}")};
            let decode = if scalar=="int" {"asint(raw)"} else {"raw"};
            source.push_str(&format!("
                {ty} integer_value(Attribute<{ty}> a) {{
                    let binding=attribute_binding(a.address);
                    uint4 raw={words};
                    if(binding.channel<4u) raw=uint4(raw[binding.channel]);
                    let value={decode};
                    let integral=value*{scalar}4(binding.scale);
                    let scaled=select(trunc(binding.scale)==binding.scale,integral,{scalar}4(float4(value)*binding.scale));
                    return scaled{swizzle};
                }}
                public AttributeSample<{ty}> read_attribute(Attribute<{ty}> a, ShadingContext ctx) {{
                    AttributeSample<{ty}> result={{}};result.value=integer_value(a);return result;
                }}
                public {ty} read_attribute(Attribute<{ty}> a, DisplacementContext ctx) {{return integer_value(a);}}
            "));
        }
    }
    source
}
