//! Fixed camera kernel ABI shared by build-time Slang and runtime dispatch.
// One field list owns the upload struct and its Slang declaration.
// Explicit padding aligns the trailing uint4 in both constant-buffer layouts.
macro_rules! camera_config_fields {
    ($consumer:ident) => { $consumer! { materials:u32=>uint, material:u32=>uint, samples:u32=>uint, direct:u32=>uint, diffusion:u32=>uint, aovs:u32=>uint, capacity:u32=>uint, words:u32=>uint, ray_shadows:u32=>uint, lit:u32=>uint, screen:u32=>uint, flags:u32=>uint, transparent:u32=>uint, transmittance_offset:u32=>uint, fibre_light_count:u32=>uint, band:u32=>uint, receiver_record_offset:u32=>uint, seed:u32=>uint, transport_parts:u32=>uint, transport_part:u32=>uint, packet_pixels:u32=>uint, packet_first_pixel:u32=>uint, evaluation_first:u32=>uint, evaluation_group_stride:u32=>uint, spatial_lights:u32=>uint, indirect_words:u32=>uint, band_end:u32=>uint, local_lights:u32=>uint, boundaries:[u32;4]=>uint4, packet_core_rows:[u32;4]=>uint4 } };
}
#[allow(unused_imports)] // Build-time generator expands the macro locally.
pub(crate) use camera_config_fields;

use std::fmt::Write;
/// Prebuilt visibility variants are an install-time cache, never an admission limit.
// Camera samples and retained-map intervals use ordered arithmetic in shipped
// and runtime variants. Metal carries this contract into its native compiler.
pub const COMPILER_FLAGS: &[&str] = &["-fp-mode", "precise"];
#[allow(dead_code)] // Used by build_slang.rs.
pub fn binning_entry(stage: &str) -> bool {
    matches!(stage, "index" | "classify" | "classify_opaque" | "prefix" | "scatter" | "scatter_opaque")
}
pub const COMPOSITION_ENTRIES: &[&str] = &[
    "combine", "combine_diffusion", "combine_unfiltered", "combine_centroid",
    "combine_opaque", "combine_opaque_unfiltered", "combine_opaque_color",
    "combine_environment", "combine_environment_unfiltered",
];

pub fn composition_entry(entry: &str) -> bool {
    COMPOSITION_ENTRIES.contains(&entry)
}

// Triangle ray candidates use table scalars and texture/vertex alpha. The
// fixed interface has no authored casters, refraction, or fibre transport.
pub const SCALAR_COVERAGE_ENTRY: &str = "evaluate_opaque_scalar_coverage";
pub const CONFIG_BINDING:u32=10;
/// Metal argument buffer for group 3, binding 0, for both camera hit layouts.
pub const HIT_REGISTER_DEFINE: &str = "VORK_HIT_REGISTER=b19";
/// Shared camera cache covers triangle-only scenes; fields compile at install.
#[allow(dead_code)] // Used by build_slang.rs.
pub fn defines(rays:bool, stage:&str)->Vec<String> {
    let mut defines=vec!["VORK_NO_IMPLICIT".to_owned(),"VORK_CAMERA_SPLIT".to_owned(),"VORK_ATTRIBUTES=8".into(),
        HIT_REGISTER_DEFINE.into(),"VORK_PROBES".into(),"VORK_PROBE_BINDING=9".into(),"VORK_PROBE_IRRADIANCE_REGISTER=t16".into(),
        "VORK_PROBE_VISIBILITY_REGISTER=t17".into(),"VORK_PROBE_GRID_REGISTER=u18".into()];
    if stage != SCALAR_COVERAGE_ENTRY { defines.push("VORK_FIBRE".into()); }
    defines.push("VORK_FIBRE_BINDING=4".into());
    if rays { defines.push("VORK_RAY_BINDINGS".into()); }
    if rays && stage != SCALAR_COVERAGE_ENTRY {
        defines.push("VORK_RAY_REFRACTION".into());
    }
    if matches!(stage, "evaluate_opaque" | SCALAR_COVERAGE_ENTRY) {
        defines.push("VORK_CAMERA_OPAQUE".into());
    }
    if stage == SCALAR_COVERAGE_ENTRY {
        defines.extend(["VORK_NO_CONNECTION_TRANSMISSION".into(), "VORK_NO_SHADOW_CONTAINMENT".into()]);
    }
    defines
}
#[allow(dead_code)] // Used by build_slang.rs.
pub fn config_source()->String {
    let binding=CONFIG_BINDING;
    macro_rules! declare {
        ($($field:ident:$rust:ty=>$slang:ident),*) => {concat!("public struct CameraConfig {", $("public ",stringify!($slang)," ",stringify!($field),";",)* "};\n")};
    }
    format!("{}[[vk::binding({binding},4)]] public ConstantBuffer<CameraConfig> camera_config : register(b27);\n",camera_config_fields!(declare))
}
pub struct BufferTable {
    pub name:&'static str,
    pub element:&'static str,
    pub read_only:bool,
    pub binding:u32,
    pub resources:&'static [&'static str],
}
pub const TABLES:[BufferTable;3]=[
    BufferTable {name:"camera_read_words",element:"uint",read_only:true,binding:2,resources:&["slots","draw_table","object_draws","environment_images"]},
    BufferTable {name:"camera_write_words",element:"uint",read_only:false,binding:3,resources:&["reflection_guides","subsurface_records","evaluation_metadata","evaluation_bins","evaluation_allocator","composition_order","composition_weights"]},
    BufferTable {name:"camera_write_vectors",element:"float4",read_only:false,binding:4,resources:&["aov_values","refraction_receivers"]},
];
/// Each evaluation vector: its xyz field and its w component, in record order.
const EVALUATION_FIELDS:[(&str,&str);14]=[("response.color","e.response.roughness"),("response.baseline.diffuse","e.ray_distance"),("response.reflected","e.response.reflection.data[11].x"),("response.diffuse","0."),("response.normal","V.has_reflections ? e.response.reflection.data[11].y : 0."),("world","e.barycentrics.x"),("geometric","e.barycentrics.y"),("alpha.xyz","e.alpha.w"),("diffusion.light","0."),("diffusion.ambient","0."),("diffusion.radius","0."),("diffusion.albedo","0."),("diffusion.light_albedo","0."),("diffusion.ambient_albedo","0.")];
fn evaluation_field(w:&str)->usize {EVALUATION_FIELDS.iter().position(|(_,field)|*field==w).expect("evaluation field")}
#[allow(dead_code)] // Used by build_slang.rs.
pub fn evaluation_source(source:&str)->String {
    let mut source=source.to_owned();
    let mut declarations=String::new();
    for table in &TABLES {
        let (name,binding,names)=(table.name,table.binding,table.resources);
        let ty=format!("{}StructuredBuffer<{}>",if table.read_only {""} else {"RW"},table.element);
        let count=names.len();
        let register=19+binding;
        writeln!(declarations,"#ifdef VORK_METAL\nstruct {name}Table {{{ty} buffers[{count}];}};\n[[vk::binding({binding},3)]] ParameterBlock<{name}Table> {name} : register(b{register});\n#else\n[[vk::binding({binding},3)]] {ty} {name}[{count}];\n#endif").unwrap();
        for (index,resource) in names.iter().enumerate() {
            writeln!(declarations,"#ifdef VORK_METAL\n#define {resource} {name}.buffers[{index}]\n#else\n#define {resource} {name}[{index}]\n#endif").unwrap();
        }
    }
    declarations.push_str(r#"
#ifdef VORK_METAL
struct CameraReflectionFields {RWStructuredBuffer<uint> buffers[REG_VISIBILITY_REFLECTION_WORDS];};
[[vk::binding(5,3)]] ParameterBlock<CameraReflectionFields> camera_reflections : register(b24);
#define reflection_records camera_reflections.buffers
#else
[[vk::binding(5,3)]] RWStructuredBuffer<uint> camera_reflections[REG_VISIBILITY_REFLECTION_WORDS];
#define reflection_records camera_reflections
#endif
"#);
    source=format!("{declarations}\n{source}");
    let mut code=String::new();
    writeln!(code,"#ifdef VORK_METAL\nstruct CameraEvaluationPages {{RWStructuredBuffer<float4> buffers[];}};\n[[vk::binding(1,3)]] ParameterBlock<CameraEvaluationPages> evaluation_pages : register(b20);\n#else\n[[vk::binding(1,3)]] RWStructuredBuffer<float4> evaluation_pages[] : register(u12);\n#endif").unwrap();
    code.push_str(r#"
float4 evaluation_load(uint page,uint at) {
#ifdef VORK_METAL
    return evaluation_pages.buffers[page][at];
#else
    return evaluation_pages[NonUniformResourceIndex(page)][at];
#endif
}
void evaluation_store(uint page,uint at,float4 value) {
#ifdef VORK_METAL
    evaluation_pages.buffers[page][at]=value;
#else
    evaluation_pages[NonUniformResourceIndex(page)][at]=value;
#endif
}
"#);
    // Composition orders layers by these two fields alone.
    code.push_str(r#"
uint2 evaluation_place(uint index) {return uint2(index/camera_config.capacity,(index%camera_config.capacity)*camera_config.words);}
float evaluation_alpha(uint index) {let p=evaluation_place(index);return evaluation_load(p.x,p.y+ALPHA_FIELDu).w;}
float evaluation_ray_distance(uint index) {let p=evaluation_place(index);return evaluation_load(p.x,p.y+DISTANCE_FIELDu).w;}
"#.replace("ALPHA_FIELD",&evaluation_field("e.alpha.w").to_string()).replace("DISTANCE_FIELD",&evaluation_field("e.ray_distance").to_string()).as_str());
    for write in [false,true] {
        let (result,name,arg)=if write {("void","write",",EvaluatedSlot e")} else {("EvaluatedSlot","read","")};
        writeln!(code,"{result} evaluation_{name}<V:IVariant>(uint index{arg}) {{uint page=index/camera_config.capacity;uint at=(index%camera_config.capacity)*camera_config.words;\n").unwrap();
        if !write {code.push_str("EvaluatedSlot e=(EvaluatedSlot)0;\n");}

            let fields=EVALUATION_FIELDS;
            for (i,(field,w)) in fields.iter().enumerate() {
                if i==8 {code.push_str("if(VORK_CAMERA_DIFFUSION!=0u) {\n");}
                let gate=match i {2=>Some("V.has_reflections"),3=>Some("V.has_indirect_controls"),4=>Some("V.has_camera_receivers || V.has_reflections"),5|6=>Some("V.has_camera_receivers || V.subsurface || camera_config.diffusion!=0u"),7=>Some("VORK_CAMERA_TRANSPARENT!=0"),_=>None};
                if let Some(gate)=gate {writeln!(code,"if({gate}) {{").unwrap();}
                if write {writeln!(code,"evaluation_store(page,at+{i}u,float4(e.{field},{w}));").unwrap();}
                else {
                    writeln!(code,"let v{i}=evaluation_load(page,at+{i}u);e.{field}=v{i}.xyz;").unwrap();
                    match i {0=>writeln!(code,"e.response.roughness=v{i}.w;"),1=>writeln!(code,"e.ray_distance=v{i}.w;"),2=>writeln!(code,"e.response.reflection.data[11].x=v{i}.w;"),4=>writeln!(code,"if(V.has_reflections) {{e.response.reflection.data[11].y=v{i}.w;}}"),5=>writeln!(code,"e.barycentrics.x=v{i}.w;"),6=>writeln!(code,"e.barycentrics.y=v{i}.w;"),7=>writeln!(code,"e.alpha.w=v{i}.w;"),_=>Ok(())}.unwrap();
                }
                if gate.is_some() {code.push_str("}\n");}
            }
            code.push_str("}\n");
            code.push_str("if(V.has_reflections) {for(uint i=0u;i<REG_REFLECTION_EVALUATION_VECTORS;i++) {let offset=8u+VORK_CAMERA_DIFFUSION*6u+VORK_CAMERA_AOVS+i;\n");
            if write {code.push_str("var value=e.response.reflection.data[i];if(i==9u) {value.w=e.response.reflection.data[11].z;}if(i==10u) {value.w=e.response.reflection.data[11].w;}evaluation_store(page,at+offset,value);\n");} else {code.push_str("e.response.reflection.data[i]=evaluation_load(page,at+offset);\n");}
            code.push_str("}\n");
            if !write {code.push_str("e.response.reflection.data[11].zw=float2(e.response.reflection.data[9].w,e.response.reflection.data[10].w);e.response.reflection.data[9].w=0.;e.response.reflection.data[10].w=0.;\n");}
            code.push_str("}\n");
            writeln!(code,"if(VORK_AOV_CHANNELS!=0u) for(uint a=0u;a<VORK_CAMERA_AOVS;a++) {{let offset=8u+VORK_CAMERA_DIFFUSION*6u+a;").unwrap();
            if write {writeln!(code,"evaluation_store(page,at+offset,e.aovs[a]);").unwrap();} else {writeln!(code,"e.aovs[a]=evaluation_load(page,at+offset);").unwrap();}
            code.push_str("}\n");
        code.push_str(if write {"}\n"} else {"return e;}\n"});
    }
    // Runtime camera variants consume the same generated module as the shipped
    // shaders. Embed these headers there so variants need only that module.
    source.replace("// EVALUATION_STORAGE", &code)
        .replace("#include \"incident_records.slangh\"", include_str!("../shaders/incident_records.slangh"))
        .replace("#include \"incident_gather.slangh\"", include_str!("../shaders/incident_gather.slangh"))
}

pub fn compose_body(policy: &str, opaque: bool) -> String {
    let shade = format!("shade_pixel<{policy},NoPrograms,CameraTransmittance,CameraDiffusion,3>(gid);");
    if opaque {
        shade
    } else {
        format!("if(camera_config.screen!=0u && camera_config.lit!=0u) {{composite_pixel<{policy},NoPrograms,CameraTransmittance,3>(gid);}} else {{{shade}}}")
    }
}

/// Shipped camera entries: classification, composition and generic table evaluators.
#[allow(dead_code)] // Build-time entry generation; runtime uses the embedded entries.
pub fn entry_source(stage:&str)->String {
    let stage = match stage {
        "classify_opaque" => "classify",
        "scatter_opaque" => "scatter",
        _ => stage,
    };
    let compose;
    let body=match stage {
        "evaluate"|"evaluate_opaque"=>"evaluate_material<CameraPolicy,NoPrograms>(gid);",
        SCALAR_COVERAGE_ENTRY=>"evaluate_material<CameraPolicy,NoPrograms,true,NoPrograms,0>(gid);",
        "index"=>"index_evaluation_slots(gid,lane);",
        "classify"=>"classify_evaluations(gid,lane,false);",
        "prefix"=>"if(all(gid==uint3(0u))) {prefix_evaluations();}",
        "scatter"=>"classify_evaluations(gid,lane,true);",
        stage if composition_entry(stage) => {
            compose = compose_body("CameraPolicy", stage == "combine_centroid" || stage.starts_with("combine_opaque"));
            &compose
        },
        _=>panic!("unknown camera stage"),
    };
    let threads=if stage.starts_with("evaluate") {"REG_CAMERA_BIN_GROUP_WIDTH,1,1"} else {"8,8,1"};
    let lane=if matches!(stage,"index"|"classify"|"scatter") {",uint lane:SV_GroupIndex"} else {""};
    let stage=match stage {s if s.starts_with("evaluate")=>"evaluate",s if composition_entry(s)=>"combine",_=>stage};
    format!("import camera_config;\nimport vork_constants;\nimport surface;\nimport decoupled;\n[shader(\"compute\")][numthreads({threads})] void camera_{stage}(uint3 gid:SV_DispatchThreadID{lane}) {{{body}}}\n")
}
