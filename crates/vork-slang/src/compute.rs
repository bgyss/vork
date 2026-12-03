//! Standalone compute entries use the same compiler, depfile and WGSL validation.
use super::*;
#[derive(Debug, Serialize, Deserialize)]
pub struct ComputeProgram {
    pub wgsl: String,
    pub slang: String,
    pub inputs: InputLayout,
    pub dependencies: Vec<PathBuf>,
    pub warnings: String,
    pub previous_columns: BTreeSet<u32>,
    pub queries: Vec<QueryFilter>,
    #[serde(default)]
    pub reads_rest_positions: bool,
}
// The diagnostic module name is stable. Relative includes still resolve
// against the authored origin passed to the compiler, including on a cache miss.
pub(super) fn compute_source(source: &str) -> String {
    program_text(source, Path::new("compute.slang"))
}

/// Relocate only Slang's root location lines. Included modules retain their own locations.
pub fn compute_diagnostic(message: &str, origin: &Path) -> String {
    message.split_inclusive('\n').map(|line| {
        if let Some((prefix, location)) = line.split_once("--> compute.slang:") {
            if prefix.trim().is_empty() && location.starts_with(|c: char| c.is_ascii_digit()) {
                return format!("{prefix}--> {}:{location}", origin.display());
            }
        }
        line.to_owned()
    }).collect()
}

/// Slang prints the source line followed by a caret under the nonconstant expression.
pub(super) fn compute_error(error: anyhow::Error, origin: &Path, bindings: &str) -> anyhow::Error {
    let mut message = compute_diagnostic(&format!("{error:#}"), origin);
    let needs_hint = message.lines().zip(message.lines().skip(1)).any(|(source, marker)| {
        let Some((_, source)) = source.split_once("| ") else { return false };
        let Some((_, marker)) = marker.split_once("| ") else { return false };
        if !marker.contains("expression does not evaluate to a compile-time constant") { return false; }
        let Some(start) = marker.find('^') else { return false };
        let Some(before) = source.get(..start) else { return false };
        let Some(extent) = before.rsplit_once('[').and_then(|(_, prefix)| {
            if prefix.contains(']') { return None; }
            source[before.len()-prefix.len()..].split_once(']').map(|(extent,_)| extent)
        }) else { return false };
        extent.split(|c:char| !c.is_ascii_alphanumeric() && c != '_').any(|word| {
            (word.ends_with("_count") && bindings.contains(&format!("property uint {word} "))) ||
            (word.ends_with("_dims") && bindings.contains(&format!("property uint3 {word} ")))
        })
    });
    if needs_hint {
        message.push_str("\nhint: size a fixed array from a literal or a declared maximum, and bounds-check against the runtime count.");
    }
    anyhow::anyhow!(message)
}

pub const COMPUTE_ATOMICS: &[&str] = &["add","sub","min","max","and","or","xor","exchange","compare_exchange"];

// Scalar binding slots are linked at pipeline creation. Slang compiles the
// authored module once, independently of how many physical pages back it.
pub const COMPUTE_PAGE_INTERFACE: &str = r#"
uint4 vork_binding_record(uint i) { __target_switch { case wgsl: __intrinsic_asm "vork_binding_record($0)"; } }
uint2 vork_binding_address(uint i,uint word) { __target_switch { case wgsl: __intrinsic_asm "vork_binding_address($0,$1)"; } }
uint vork_page_read(uint2 a) { __target_switch { case wgsl: __intrinsic_asm "vork_page_read($0)"; } }
uint vork_previous_read(uint2 a,uint column) { __target_switch { case wgsl: __intrinsic_asm "vork_previous_read($0,$1)"; } }
uint vork_geometry_read(uint2 a) { __target_switch { case wgsl: __intrinsic_asm "vork_geometry_read($0)"; } }
void vork_page_write(uint2 a,uint v) { __target_switch { case wgsl: __intrinsic_asm "vork_page_write($0,$1)"; } }
uint vork_page_atomic(uint2 a,uint op,uint v,uint desired) { __target_switch { case wgsl: __intrinsic_asm "vork_page_atomic($0,$1,$2,$3)"; } }
"#;

pub(super) const PAGE_VALIDATION: &str = r#"
@group(7) @binding(0) var<storage,read> vork_compute_proof_words:array<vec4<u32>>;
fn vork_binding_record(i:u32)->vec4<u32>{return vork_compute_proof_words[i];}
fn vork_binding_address(i:u32,word:u32)->vec2<u32>{return vork_compute_proof_words[i+word].xy;}
fn vork_page_read(a:vec2<u32>)->u32{return vork_compute_proof_words[a.y].x;}
fn vork_previous_read(a:vec2<u32>,column:u32)->u32{return vork_compute_proof_words[a.y].x;}
fn vork_geometry_read(a:vec2<u32>)->u32{return vork_compute_proof_words[a.y].x;}
fn vork_page_write(a:vec2<u32>,v:u32){}
fn vork_page_atomic(a:vec2<u32>,op:u32,v:u32,desired:u32)->u32{return vork_compute_proof_words[a.y].x;}
"#;

impl Compiler {
    /// `bindings` supplies install-resolved typed accessors before the authored module.
    /// The module defines `void compute(ComputeContext ctx, Inputs inputs)`.
    pub fn compile_compute(
        &self,
        source: &str,
        origin: &Path,
        bindings: &str,
        workgroup: u32,
    ) -> Result<ComputeProgram> {
        self.version()?;
        let work = Workspace::new()?;
        // Standard modules share the canonical context and closure in every stage.
        write_modules(
            &work,
            &Abi { aov_count: 0,
                context: Abi::spec_context(),
                closure: openpbr_fields(),
            },
            source,
        )?;
        let mut includes = vec![work.0.clone()];
        includes.extend(include_paths(origin));
        let program = format!(
            "import vork;\n{bindings}\n{}",
            compute_source(source)
        );
        let probe = format!(
            "{program}ConstantBuffer<Inputs> vork_inputs; [shader(\"compute\")][numthreads(1,1,1)] void vork_entry() {{}}"
        );
        let diagnostic = |error: anyhow::Error| compute_error(error, origin, bindings);
        let reflected = self.run(&work, &probe, &includes, true).map_err(diagnostic)?;
        let mut inputs = InputLayout::reflect(&reflected.reflection)?;
        enums::reflect(&work.0, &mut inputs)?;
        ensure!(
            inputs.fields.iter().all(|f| !matches!(
                f.ty,
                Type::Image | Type::Aov | Type::FloatGrid | Type::VectorGrid
            )),
            "compute inputs must be numeric"
        );
        let decode = inputs.slang_decode();
        let source = format!(
            "{program}\n[shader(\"compute\")][numthreads({workgroup},1,1)] void vork_entry(uint3 id:SV_DispatchThreadID) {{ if(id.x >= vork_offset.value.w) return; id+=vork_offset.value.xyz; uint base=0; {decode} compute(ComputeContext(id, vork_tick.frame, vork_tick.time, vork_tick.dt, vork_tick.reserved), inputs); }}"
        );
        let mut output = self.run(&work, &source, &includes, false).map_err(diagnostic)?;
        let abi = Abi { aov_count: 0, context: Abi::spec_context(), closure: openpbr_fields() };
        output.wgsl.push_str("\nfn vork_decode_rest_position(words:vec3<u32>)->vec3<f32>{return bitcast<vec3<f32>>(words);}\n");
        let module = validated_module(&output.wgsl, &abi)?;
        let [traces, reads_rest_positions] = effects::calls_intrinsics(&output.wgsl, "vork_entry", &abi,
            ["vork_trace_field", "vork_decode_rest_position"])?;
        let queries = if traces { effects::compute_query_filters(&output.wgsl, &abi)? } else { Vec::new() };
        output.dependencies.retain(|p| !p.starts_with(&work.0));
        Ok(ComputeProgram {
            previous_columns: effects::previous_columns(&module)?,
            queries,
            reads_rest_positions,
            slang: source,
            wgsl: output.wgsl,
            inputs,
            dependencies: output.dependencies,
            warnings: output.diagnostics,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cached_compute_warning_follows_each_authored_origin() {
        let cached = "warning: unused value\n --> compute.slang:2:4\n --> lib/compute.slang:7:2\n";
        for origin in ["first.slang","second.slang"] {
            let warning = compute_diagnostic(cached, Path::new(origin));
            assert!(warning.contains(&format!(" --> {origin}:2:4")));
            assert!(warning.contains(" --> lib/compute.slang:7:2"));
        }
    }

    #[test]
    #[ignore = "requires pinned Slang"]
    fn runtime_count_extent_names_the_fix_and_authored_file() {
        let error = Compiler::discover().compile_compute(
            "struct Inputs {}; void compute(ComputeContext ctx, Inputs inputs) { uint scratch[result_count]; }",
            Path::new("extent.slang"),
            "StructuredBuffer<uint> sizes; property uint result_count { get { return sizes[0]; } }",
            64,
        ).unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("extent.slang:1:"), "{message}");
        assert!(message.contains("size a fixed array from a literal or a declared maximum, and bounds-check against the runtime count"), "{message}");
    }

    #[test]
    #[ignore = "requires pinned Slang"]
    fn compute_error_names_authored_root() {
        let error = Compiler::discover().compile_compute(
            "struct Inputs {}; void compute(ComputeContext ctx, Inputs inputs) { missing_symbol(); }",
            Path::new("solver.slang"), "", 64,
        ).unwrap_err();
        assert!(format!("{error:#}").contains("solver.slang:1:"));
    }

    #[test]
    #[ignore = "requires pinned Slang"]
    fn compute_query_filters_follow_arguments_and_reject_unbounded_work() -> Result<()> {
        let compiler=Compiler::discover();
        let header="struct Tick {uint frame;float time;float dt;uint reserved;}; [[vk::binding(0,0)]] ConstantBuffer<Tick> vork_tick;struct Offset {uint4 value;};[[vk::binding(1,0)]] ConstantBuffer<Offset> vork_offset;[[vk::binding(2,0)]] RWStructuredBuffer<Atomic<uint>> result;void result_store(uint i,float v){result[i].store(asuint(v));}uint result_min(uint i,uint v){return result[i].min(v);}";
        for (index,body,expected) in [
            (0,"result_store(ctx.id.x,1.);",vec![]),
            (1,"result_store(ctx.id.x,probe(ctx.id,2u,1u));",vec![QueryFilter {mask:2,object:Some(1)}]),
            (2,"result_store(ctx.id.x,probe(ctx.id,255u,inputs.target));",vec![QueryFilter {mask:255,object:None}]),
            (3,"for(uint k=0u;k<3u;k++) {result_store(ctx.id.x+k,probe(ctx.id,2u,k+1u));}",vec![QueryFilter {mask:2,object:Some(1)},QueryFilter {mask:2,object:Some(2)},QueryFilter {mask:2,object:Some(3)}]),
            (4,"result_min(ctx.id.x,4u);result_store(ctx.id.x,probe(ctx.id,2u,1u));",vec![QueryFilter {mask:2,object:Some(1)}]),
        ] {
            let source=format!("struct Inputs {{uint target=1u;}};float probe(uint3 id,uint mask,uint object) {{return trace(float3(id),float3(0.,-1.,0.),0.,10.,mask,object).distance;}}void compute(ComputeContext ctx,Inputs inputs) {{{body}}}");
            let program=compiler.compile_compute(&source,Path::new(&format!("compute-query-{index}.slang")),header,64)?;
            assert_eq!(program.queries,expected,"case {index}");
        }
        let source="struct Inputs {bool again=false;};void compute(ComputeContext ctx,Inputs i) {while(i.again){result_store(ctx.id.x,trace(float3(0.),float3(0.,-1.,0.),0.,1.).distance);}}";
        assert!(format!("{:#}",compiler.compile_compute(source,Path::new("compute-query-loop.slang"),header,64).unwrap_err()).contains("provably finite"));
        Ok(())
    }
    #[test]
    #[ignore = "requires pinned Slang"]
    fn compute_reflects_numeric_defaults_and_enum_inputs() -> Result<()> {
        let program = Compiler::discover().compile_compute(
            "enum Mode {Add=7,Multiply=11}; struct Inputs {uint amount=3; Mode mode=Mode::Add;}; void compute(ComputeContext ctx, Inputs inputs) { result_store(ctx.id.x, inputs.mode==Mode::Add ? inputs.amount : 2*inputs.amount); }",
            Path::new("compute-inputs.slang"),
            "struct Tick {uint frame;float time;float dt;uint reserved;}; [[vk::binding(0,0)]] ConstantBuffer<Tick> vork_tick; struct Offset { uint4 value; }; [[vk::binding(1,0)]] ConstantBuffer<Offset> vork_offset; [[vk::binding(2,0)]] RWStructuredBuffer<uint> result; void result_store(uint i,uint v){result[i]=v;}",
            64)?;
        assert_eq!(program.inputs.fields.len(), 2);
        assert_eq!(
            program.inputs.fields[1].enumeration.as_ref().unwrap().cases,
            ["Add", "Multiply"]
        );
        assert!(program.wgsl.contains("vork_material_word"));
        Ok(())
    }
    #[test]
    #[ignore = "requires pinned Slang; compile in code-only phase"]
    fn compute_imports_bundled_library_modules() -> Result<()> {
        // Simulation templates require caller-owned buffers/configuration; covered below.
        for module in library_modules().filter(|module| !module.material && !module.name.starts_with("fluid/") && !module.name.starts_with("cloth/") && !module.name.starts_with("smoke/")) {
            let source = format!(
                "import {}; {} void compute(ComputeContext ctx, Inputs inputs) {{ uint3 id=ctx.id; uint frame=ctx.frame; float time=ctx.time; float dt=ctx.dt; }}",
                module.name.replace('/', "."),
                if module.source.contains("struct Inputs") {
                    ""
                } else {
                    "struct Inputs {};"
                }
            );
            let program=Compiler::discover().compile_compute(
            &source,
            Path::new("compute-import.slang"),
            "struct Tick {uint frame;float time;float dt;uint reserved;}; [[vk::binding(0,0)]] ConstantBuffer<Tick> vork_tick; struct Offset { uint4 value; }; [[vk::binding(1,0)]] ConstantBuffer<Offset> vork_offset;",
            64,
        )?;
            ensure!(
                program.dependencies.is_empty(),
                "embedded module workspaces must not enter dependency paths"
            );
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires pinned Slang"]
    fn compute_includes_smoke_templates() -> Result<()> {
        // Smoke is an inclusion template, like fluid and cloth: module imports
        // cannot see the caller's domain constants, typed bindings or callbacks.
        let mut bindings = String::from(
            "struct Tick {uint frame;float time;float dt;uint reserved;};
             [[vk::binding(0,0)]] ConstantBuffer<Tick> vork_tick;
             struct Offset {uint4 value;};
             [[vk::binding(1,0)]] ConstantBuffer<Offset> vork_offset;");
        for (slot, (name, ty)) in [
            ("d", "float"), ("t", "float"), ("fuel", "float"),
            ("d1", "float"), ("t1", "float"), ("fuel1", "float"),
            ("v", "float3"), ("v1", "float3"), ("v2", "float3"),
            ("rhs", "float"), ("pressure", "float"),
        ].into_iter().enumerate() {
            bindings += &format!(
                "[[vk::binding({},0)]] RWStructuredBuffer<{ty}> {name}_buffer;
                 {ty} {name}_load(uint i) {{return {name}_buffer[i];}}
                 void {name}_store(uint i,{ty} value) {{{name}_buffer[i]=value;}}",
                slot + 2);
        }
        for module in library_modules().filter(|module| module.name.starts_with("smoke/")) {
            let entry = match module.name {
                "smoke/grid" => "d_store(ctx.id.x, smoke_position(float3(smoke_cell(ctx.id.x))).x);",
                "smoke/advect" => "smoke_advect(ctx);",
                "smoke/sources" => "smoke_sources(ctx, inputs);",
                "smoke/forces" => "smoke_forces(ctx, inputs);",
                "smoke/divergence" => "smoke_divergence(ctx);",
                "smoke/pressure" => "smoke_pressure(ctx, inputs.colour, 1.5);",
                "smoke/project" => "smoke_project(ctx);",
                other => panic!("add a configured smoke entry for {other}"),
            };
            let source = format!(r#"
                static const int3 SMOKE_DIMS=int3(8,10,12);
                static const float3 SMOKE_CELL=float3(.15,.2,.25), SMOKE_ORIGIN=float3(-1.,2.,-3.);
                struct Inputs {{int colour=0; float strength=1.;}};
                float3 smoke_source(float3 p,float time,float dt,float3 value,Inputs inputs) {{
                    return value + dt * inputs.strength * float3(p.x,time,0.);
                }}
                float3 smoke_force(float3 p,float time,float3 value,Inputs inputs) {{
                    return float3(0.,value.y * inputs.strength,0.);
                }}
                #include "{}.slang"
                void compute(ComputeContext ctx,Inputs inputs) {{{entry}}}
            "#, module.name);
            let program = Compiler::discover().compile_compute(
                &source, Path::new("smoke-include.slang"), &bindings, 64)
                .with_context(|| format!("include {}", module.name))?;
            ensure!(program.dependencies.is_empty(),
                "bundled smoke includes must not depend on checkout paths");
            assert_eq!(program.inputs.fields.len(), 2);
            assert!(program.wgsl.contains("storage"), "the entry must retain real buffer work");
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires pinned Slang and Python SDK"]
    fn compute_includes_cloth_templates() -> Result<()> {
        let script=r#"
import json
from vork.cloth import attach
scenes=[]
for collider in [None,'body']:
    scene=dict(buffers=dict(p=dict(type='vec3',data=[[0,1,0],[1,1,0],[0,1,1]]),uv=dict(type='vec2',data=[[0,0],[-1,0],[0,1]]),bp=dict(type='vec3',data=[[-1,0,-1],[1,0,-1],[0,0,1]])),geometry=dict(cloth=dict(attributes=dict(POSITION='p',TEXCOORD_0='uv')),body=dict(attributes=dict(POSITION='bp'))),nodes=[dict(type='mesh',name='cloth',geometry='cloth'),dict(type='mesh',name='body',geometry='body')])
    attach(scene,'cloth',collider=collider,pins=[0])
    scenes.append(scene)
print(json.dumps(scenes))
"#;
        let python=if cfg!(target_os="windows") {"python"} else {"python3"};
        let output=std::process::Command::new(python).args(["-c",script])
            .env("PYTHONPATH",Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/python"))
            .output().context("generate configured cloth wrappers with the Python SDK")?;
        ensure!(output.status.success(),"cloth authoring failed: {}",String::from_utf8_lossy(&output.stderr));
        let scenes:Vec<serde_json::Value>=serde_json::from_slice(&output.stdout)?;
        for scene in scenes {
            for material in scene["materials"].as_object().unwrap().values() {
                let program = &scene["programs"][material["program"].as_str().unwrap()];
                let mut bindings=String::from("struct Tick {uint frame;float time;float dt;uint reserved;}; [[vk::binding(0,0)]] ConstantBuffer<Tick> vork_tick; struct Offset {uint4 value;}; [[vk::binding(1,0)]] ConstantBuffer<Offset> vork_offset;");
                // The renderer supplies these evaluated-geometry accessors; this
                // code-only test checks includes/types, while L4 tests exercise sampling.
                bindings+="float3 geometry_POSITION_load(uint i){return float3(0);} float3 geometry_POSITION_load(Geometry g,uint i){return float3(0);} float3 geometry_to_world(Geometry g,float3 p){return p;}";
                for (alias, value) in material["inputs"].as_object().unwrap() {
                    let Some(target) = value["buffer"].as_str() else {continue;};
                    let buffer=&scene["buffers"][target];
                    let ty=match buffer["type"].as_str().unwrap() {"f32"=>"float","u32"=>"uint","vec2"=>"float2","vec3"=>"float3","vec4"=>"float4",_=>unreachable!()};
                    bindings+=&format!("{ty} {alias}_load(uint i){{return {ty}(0);}} void {alias}_store(uint i,{ty} value){{}}");
                    if ty=="uint" {bindings+=&format!("uint {alias}_atomic_max(uint i,uint value){{return 0u;}}");}
                }
                let result=Compiler::discover().compile_compute(program["source"].as_str().unwrap(),Path::new("cloth-include.slang"),&bindings,64)?;
                ensure!(result.dependencies.is_empty(),"bundled cloth includes must not depend on checkout paths");
            }
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires pinned Slang"]
    fn compute_includes_fluid_templates() -> Result<()> {
        check_fluid_templates(include_str!("../../../examples/water/scene.json"), &["init","capacity","fit","white_step"])
    }
    #[test]
    #[ignore = "requires pinned Slang"]
    fn compute_includes_frozen_040_fluid_without_status() -> Result<()> {
        // Original water with whitewater, impact without whitewater, and a
        // drop with a published film cover the old authored binding patterns.
        for scene in [
            include_str!("../../vork-render/tests/fixtures/water-0.4.0/scene.json"),
            include_str!("../../vork-render/tests/fixtures/water-0.4.0/impact.json"),
            include_str!("../../vork-render/tests/fixtures/water-0.4.0/drop-film.json"),
        ] {
            check_fluid_templates(scene, &["init","marker_publish","film_publish"])?;
        }
        Ok(())
    }
    fn check_fluid_templates(json:&str, programs:&[&str]) -> Result<()> {
        let scene:serde_json::Value=serde_json::from_str(json)?;
        let mut bindings=String::from("struct Tick {uint frame;float time;float dt;uint reserved;}; [[vk::binding(0,0)]] ConstantBuffer<Tick> vork_tick; struct Offset {uint4 value;}; [[vk::binding(1,0)]] ConstantBuffer<Offset> vork_offset;");
        for (name,b) in scene["buffers"].as_object().unwrap() {
            if name == "fluid_status" { bindings += "\n#define VORK_FLUID_STATUS_BOUND 1\n"; }
            let ty=match b["type"].as_str().unwrap() {"f32"=>"float","u32"=>"uint","vec3"=>"float3","vec4"=>"float4",_=>unreachable!()};
            let dims=b["dims"].as_array().map(|d|d.iter().map(|v|v.as_u64().unwrap()).collect::<Vec<_>>()).unwrap_or_else(||vec![b["data"].as_array().unwrap().len() as u64,1,1]);
            bindings+=&format!("static const uint {name}_count={}u; static const uint3 {name}_dims=uint3({},{},{}); {ty} {name}_load(uint i) {{return {ty}(0);}} void {name}_store(uint i,{ty} v) {{}}",dims.iter().product::<u64>(),dims[0],dims[1],dims[2]);
            if ty=="uint" {bindings+=&format!("uint {name}_atomic_min(uint i,uint v) {{return 0xffffffffu;}} uint {name}_atomic_compare_exchange(uint i,uint expected,uint desired) {{return expected;}}");}
        }
        for &name in programs {
            let result=Compiler::discover().compile_compute(scene["programs"][name]["source"].as_str().unwrap(),Path::new("fluid-include.slang"),&bindings,64)?;
            ensure!(result.dependencies.is_empty(),"bundled fluid includes must not depend on checkout paths");
        }
        Ok(())
    }

}

/// Entry resource use, including opaque query arguments, for installed compute views.
pub fn compute_used_bindings(source:&str)->Result<std::collections::BTreeSet<u32>> {
    let source=format!("{source}\n{}",crate::trace::validation_stubs());
    let module=naga::front::wgsl::parse_str(&source).map_err(|error|anyhow::anyhow!(error.emit_to_string(&source)))?;
    let info=naga::valid::Validator::new(naga::valid::ValidationFlags::all(),naga::valid::Capabilities::SHADER_FLOAT16_IN_FLOAT32).validate(&module).map_err(|error|anyhow::anyhow!("{error:?}"))?;
    let entry=module.entry_points.iter().position(|entry|entry.name=="vork_entry").context("compute input reflection requires vork_entry")?;
    Ok(module.global_variables.iter().filter_map(|(handle,global)|global.binding.filter(|binding|binding.group==0 && !info.get_entry_point(entry)[handle].is_empty()).map(|binding|binding.binding)).collect())
}
