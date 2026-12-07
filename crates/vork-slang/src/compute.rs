//! Standalone compute entries use the same compiler, depfile and WGSL validation.
use super::*;
use vork_scene::v2::BufferType;
#[derive(Debug, Serialize, Deserialize)]
pub struct ComputeProgram {
    pub wgsl: String,
    pub slang: String,
    pub inputs: InputLayout,
    pub dependencies: Vec<PathBuf>,
    pub warnings: String,
    pub previous_columns: BTreeSet<u32>,
    pub queries: Vec<QueryFilter>,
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ComputeAccess {
    Writable,
    ReadOnly,
    CallbackInput,
    Previous,
}

pub struct ComputeBinding {
    pub alias: String,
    pub kind: BufferType,
    pub access: ComputeAccess,
}

/// Slang prints the source line followed by a caret under the nonconstant expression.
fn compute_error(error: anyhow::Error, origin: &Path, bindings: &str, accessors: &[ComputeBinding]) -> anyhow::Error {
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
    if let Some(binding) = read_only_write(&message, accessors) {
        let explanation = match binding.access {
            ComputeAccess::CallbackInput => "callback control inputs can only be read. Update the buffer in its producing pass.",
            ComputeAccess::Previous => "previous values are snapshots. Write through a writable current binding.",
            _ => "a pass outside a recorded solver only reads its buffers, and a frame pass only reads simulation state. Write a buffer of your own; a solver changes through its callbacks or by re-running its builder.",
        };
        message.push_str(&format!("\nhint: {} is bound read-only here: {explanation}", binding.alias));
    }
    anyhow::anyhow!(message)
}

/// The binding of a write operation omitted because of its declared access.
fn read_only_write<'a>(message: &str, accessors: &'a [ComputeBinding]) -> Option<&'a ComputeBinding> {
    message.split("undefined identifier '").skip(1).find_map(|rest| {
        let identifier = rest.split('\'').next()?;
        let (alias, operation) = if let Some(alias) = identifier.strip_suffix("_store") {
            (alias, None)
        } else {
            let (alias, operation) = identifier.rsplit_once("_atomic_")?;
            (alias, Some(operation))
        };
        let binding = accessors.iter().find(|binding| binding.alias == alias)?;
        if binding.access == ComputeAccess::Writable { return None; }
        let supported = match (binding.kind, operation) {
            (_, None) => true,
            (BufferType::U32, Some(operation)) => COMPUTE_ATOMICS.contains(&operation),
            (BufferType::F32, Some(operation)) => operation == "add",
            _ => false,
        };
        supported.then_some(binding)
    })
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
    /// The same typed access declarations used to generate the authored accessors.
    pub fn with_compute_bindings(mut self, bindings: Vec<ComputeBinding>) -> Self {
        self.compute_bindings = bindings.into();
        self
    }

    pub(super) fn compute_error(&self, error: anyhow::Error, origin: &Path, bindings: &str) -> anyhow::Error {
        compute_error(error, origin, bindings, &self.compute_bindings)
    }

    /// Keep solver resources in the compute adapter. Its imported callback
    /// module sees only the generated read accessors for authored bindings.
    pub fn with_sim_callback(mut self, source: &str, readers: &str) -> Result<Self> {
        reject_reserved(source, "simulation callback")?;
        self.callback_module = Some(format!("import vork;\n{readers}\n#line 1 \"sim_callback.slang\"\n{source}\n").into());
        Ok(self)
    }

    /// `bindings` supplies install-resolved typed accessors before the authored module.
    /// The module defines `void compute(ComputeContext ctx, Inputs inputs)`.
    pub fn compile_compute(
        &self,
        source: &str,
        origin: &Path,
        bindings: &str,
        workgroup: u32,
    ) -> Result<ComputeProgram> {
        self.compile_compute_with_reflection(source, origin, bindings, workgroup, |reflect| reflect(self))
    }

    /// Reflection describes the module's Inputs and is independent of the
    /// executable entry configuration. The caller can cache it using the input
    /// identity for the source, imports and generated binding declarations.
    pub fn compile_compute_with_reflection(
        &self,
        source: &str,
        origin: &Path,
        bindings: &str,
        workgroup: u32,
        load_inputs: impl FnOnce(&mut dyn FnMut(&Compiler) -> Result<InputLayout>) -> Result<InputLayout>,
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
        if let Some(module) = &self.callback_module {
            fs::write(work.0.join("sim_callback.slang"), module.as_bytes())?;
        }
        let mut includes = vec![work.0.clone()];
        includes.extend(include_paths(origin));
        let program = format!(
            "import vork;\n{bindings}\n{}",
            compute_source(source)
        );
        let probe = format!(
            "{program}ConstantBuffer<Inputs> vork_inputs; [shader(\"compute\")][numthreads(1,1,1)] void vork_entry() {{}}"
        );
        let diagnostic = |error: anyhow::Error| self.compute_error(error, origin, bindings);
        let inputs = load_inputs(&mut |compiler| {
            let _event = progress::announce("compute reflection probe", &origin.to_string_lossy());
            // The probe dumps the AST, which names every definition of compute.
            let reflected = compiler.run(&work, &probe, &includes, true).map_err(|error| {
                match enums::compute_beside_fluid_module(&work.0) {
                    Ok(Some(message)) => anyhow::anyhow!(message),
                    _ => diagnostic(error),
                }
            })?;
            let mut inputs = InputLayout::reflect(&reflected.reflection)?;
            enums::reflect(&work.0, &mut inputs)?;
            ensure!(
                inputs.fields.iter().all(|f| !matches!(
                    f.ty,
                    Type::Image | Type::Aov | Type::FloatGrid | Type::VectorGrid
                )),
                "compute inputs must be numeric"
            );
            Ok(inputs)
        })?;
        let decode = inputs.slang_decode();
        let source = format!(
            "{program}\n[shader(\"compute\")][numthreads({workgroup},1,1)] void vork_entry(uint3 id:SV_DispatchThreadID) {{ if(id.x >= vork_offset.value.w) return; id+=vork_offset.value.xyz; uint base=0; {decode} compute(ComputeContext(id, vork_tick.frame, vork_tick.time, vork_tick.dt, vork_tick.reserved), inputs); }}"
        );
        let mut output = {
            let _event = progress::announce("compute executable miss", &origin.to_string_lossy());
            self.run(&work, &source, &includes, false).map_err(diagnostic)?
        };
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
    fn access_hint_requires_a_read_only_binding_and_a_supported_write() {
        let accessors = [
            ("density", BufferType::F32, ComputeAccess::ReadOnly),
            ("ids", BufferType::U32, ComputeAccess::ReadOnly),
            ("writable", BufferType::F32, ComputeAccess::Writable),
            ("previous_writable", BufferType::F32, ComputeAccess::Previous),
            ("swirl", BufferType::F32, ComputeAccess::CallbackInput),
        ].map(|(alias, kind, access)| ComputeBinding { alias: alias.into(), kind, access });
        for (missing, hint) in [
            ("density_store", Some("density is bound read-only here")),
            ("density_atomic_add", Some("density is bound read-only here")),
            ("density_atomic_min", None),
            ("ids_atomic_min", Some("ids is bound read-only here")),
            ("writable_atomic_min", None),
            ("unknown_store", None),
            ("previous_writable_store", Some("previous_writable is bound read-only here: previous values are snapshots")),
            ("swirl_store", Some("swirl is bound read-only here: callback control inputs")),
        ] {
            let error = anyhow::anyhow!("compute.slang(3): error 30015: undefined identifier '{missing}'.");
            let message = compute_error(error, Path::new("authored.slang"), "", &accessors).to_string();
            assert_eq!(message.contains("hint:"), hint.is_some(), "{message}");
            if let Some(hint) = hint { assert!(message.contains(hint), "{message}"); }
        }
    }

    #[test]
    #[ignore = "requires pinned Slang"]
    fn callback_inputs_reflect_only_instance_fields() -> Result<()> {
        let compiler = Compiler::discover().with_sim_callback(
            "public struct Inputs {
                internal static const float defaultRate = 2.;
                public float rate = defaultRate;
                public float amount;
            };",
            "",
        )?;
        let program = compiler.compile_compute(
            "import sim_callback; void compute(ComputeContext c, Inputs i) {}",
            Path::new("callback-inputs.slang"),
            "struct Tick {uint frame;float time;float dt;uint reserved;};
             [[vk::binding(0,0)]] ConstantBuffer<Tick> vork_tick;
             struct Offset {uint4 value;};
             [[vk::binding(1,0)]] ConstantBuffer<Offset> vork_offset;",
            64,
        )?;
        let names: Vec<_> = program.inputs.fields.iter().map(|field| field.name.as_str()).collect();
        assert_eq!(names, ["rate", "amount"]);
        let words = program.inputs.pack(&BTreeMap::new(), |_, _| unreachable!())?;
        assert!(words.iter().all(|&word| word == 0));
        Ok(())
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
        for module in library_modules().filter(|module| !module.material && !module.name.starts_with("fluid/") && !module.name.starts_with("cloth/") && !module.name.starts_with("sim/smoke/")) {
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
        for module in library_modules().filter(|module| module.name.starts_with("sim/smoke/")) {
            let entry = match module.name {
                "sim/smoke/grid" => "d_store(ctx.id.x, smoke_position(float3(smoke_cell(ctx.id.x))).x);",
                "sim/smoke/velocity" => "v1_store(ctx.id.x, smoke_velocity(float3(smoke_cell(ctx.id.x))));",
                "sim/smoke/advect" => "smoke_advect(ctx);",
                "sim/smoke/sources" => "smoke_sources(ctx, inputs);",
                "sim/smoke/forces" => "smoke_forces(ctx, inputs);",
                "sim/smoke/divergence" => "smoke_divergence(ctx);",
                "sim/smoke/pressure" => "smoke_pressure(ctx, inputs.colour, 1.5);",
                "sim/smoke/project" => "smoke_project(ctx);",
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
                    // The renderer defines `<alias>_count` for every bound buffer as a
                    // property read from a runtime binding record (vork-render
                    // compute.rs address_header). A property getter, as there, is never a
                    // compile-time constant, so templates get no stronger contract here.
                    let count=buffer["data"].as_array().map_or(0,|d| d.len());
                    bindings+=&format!("property uint {alias}_count {{get {{return {count}u;}}}} {ty} {alias}_load(uint i){{return {ty}(0);}} void {alias}_store(uint i,{ty} value){{}}");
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
    #[cfg(vork_private_tests)]
    fn compute_includes_fluid_templates() -> Result<()> {
        let json = include_str!("../../../examples/water/scene.json"); // export-example-private: only compiled with VORK_PRIVATE_TESTS=1
        let scene: serde_json::Value = serde_json::from_str(json)?;
        let programs: Vec<_> = scene["programs"].as_object().unwrap().iter()
            .filter(|(_, program)| program["schedule"] == "simulation")
            .map(|(name, _)| name.as_str()).collect();
        check_fluid_templates(json, &programs, &[])
    }
    #[test]
    #[ignore = "requires pinned Slang"]
    #[cfg(vork_private_tests)]
    fn fluid_pass_outside_the_module_table_does_not_compile() -> Result<()> {
        // FLUID_PASS and the 0.4.0-0.8.0 stage numbers select from one table.
        let scene: serde_json::Value = serde_json::from_str(include_str!("../../../examples/water/scene.json"))?; // export-example-private: only compiled with VORK_PRIVATE_TESTS=1
        let source = scene["programs"]["bin_clear"]["source"].as_str().unwrap();
        ensure!(source.contains("#define FLUID_PASS fluid_bin_clear\n"), "builder form changed");
        let source = source.replace("#define FLUID_PASS fluid_bin_clear\n", "void fluid_unlisted(ComputeContext ctx) {}\n#define FLUID_PASS fluid_unlisted\n");
        let error = Compiler::discover().compile_compute(&source, Path::new("fluid-unlisted.slang"), &fluid_bindings(&scene), 64).unwrap_err();
        let message = format!("{error:#}");
        ensure!(message.contains("fluid_unlisted") && message.contains("FluidPass"), "{message}");
        Ok(())
    }
    #[test]
    #[ignore = "requires pinned Slang"]
    fn compute_includes_frozen_040_fluid_without_status() -> Result<()> {
        // Original water with whitewater, impact without whitewater, and a
        // drop with a published film cover the old authored binding patterns.
        // Their wrappers end at the include and select passes by stage input.
        for scene in [
            include_str!("../../vork-render/tests/fixtures/water-0.4.0/scene.json"),
            include_str!("../../vork-render/tests/fixtures/water-0.4.0/impact.json"),
            include_str!("../../vork-render/tests/fixtures/water-0.4.0/drop-film.json"),
        ] {
            check_fluid_templates(scene, &["init","marker_publish","fit","film_publish"], &["stage"])?;
        }
        check_fluid_templates(include_str!("../../vork-render/tests/fixtures/water-0.4.0/scene.json"), &["white_step"], &["stage"])
    }
    #[test]
    #[cfg(vork_private_tests)] // Reads the private scenes; the frozen 0.4.0 fixtures carry the include-only form publicly.
    #[ignore = "requires pinned Slang"]
    fn compute_includes_greenlight_fluid_programs() -> Result<()> {
        // Frozen 0.8.0-era wrappers: fit and film publication end at the
        // module include and rely on it for the entry; solver passes are
        // whole vendored sources selected by their stage input.
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenes/greenlight/scene");
        for name in ["sim-drop-tiny.json", "sim-drop-shift.json"] {
            let scene: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(directory.join(name))?)?;
            let bindings = fluid_bindings(&scene);
            let files: std::collections::BTreeSet<_> = scene["programs"].as_object().unwrap().values()
                .filter(|program| program["schedule"] == "simulation")
                .map(|program| program["file"].as_str().unwrap().to_owned()).collect();
            for file in files {
                let origin = directory.join(&file);
                let result = Compiler::discover().compile_compute(&std::fs::read_to_string(&origin)?, &origin, &bindings, 64)
                    .with_context(|| format!("{name}: {file}"))?;
                ensure!(result.dependencies.is_empty(), "{name}: {file} must include bundled fluid modules only");
            }
        }
        Ok(())
    }
    /// Compiles each named program; `inputs` are the input fields it must reflect:
    /// none for FLUID_PASS wrappers, `stage` for 0.4.0-0.8.0 include-only wrappers.
    /// A frozen builder wrapper and its binding shapes, with source rewritten by
    /// `edit`. The fixture states the wrappers' shared preamble (constants,
    /// geometry, empty Inputs) once, as lines, and each wrapper's pass ending.
    fn water_program(name: &str, edit: impl FnOnce(&str) -> String) -> Result<(String, String)> {
        let scene: serde_json::Value = serde_json::from_str(include_str!("../tests/fixtures/fluid-wrappers.json"))?;
        let mut source = String::new();
        for line in scene["preamble"].as_array().context("fixture preamble")? {
            source += line.as_str().context("fixture preamble line")?;
            source.push('\n');
        }
        source += scene["programs"][name].as_str().with_context(|| format!("fixture program {name}"))?;
        ensure!(source.contains(&format!("#define FLUID_PASS fluid_{name}\n")), "builder form changed");
        Ok((edit(&source), fluid_bindings(&scene)))
    }
    #[test]
    #[ignore = "requires pinned Slang"]
    fn compute_beside_a_fluid_module_is_refused_from_the_parse() -> Result<()> {
        // The wrapper an unreleased builder wrote (#4195 to #4350): the module
        // include, then its own compute. Multi-pass and single-pass modules.
        for (name, module) in [("bin_clear", "solver"), ("fit", "surface")] {
            let include = format!("#include \"fluid/{module}.slang\"\n");
            let retired = format!("{include}void compute(ComputeContext ctx, Inputs inputs) {{ fluid_{name}(ctx); }}\n");
            let (source, bindings) = water_program(name, |source| source.replace(&format!("#define FLUID_PASS fluid_{name}\n{include}"), &retired))?;
            let error = format!("{:#}", Compiler::discover().compile_compute(&source, Path::new("retired.slang"), &bindings, 64).unwrap_err());
            ensure!(error.starts_with("line ") && error.contains("(fluid/entry.slang)")
                && error.ends_with("Regenerate the scene with vork.fluid.build"), "{name}: {error}");
            // Quoting that form in a comment or an inactive block is not a definition.
            for quoted in [format!("/*\n{retired}*/\n"), format!("#if 0\n{retired}#endif\n")] {
                let (source, bindings) = water_program(name, |source| source.replace("struct Inputs {};\n", &format!("struct Inputs {{}};\n{quoted}")))?;
                Compiler::discover().compile_compute(&source, Path::new("quoted.slang"), &bindings, 64)
                    .with_context(|| format!("{name} quoting the retired form"))?;
            }
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires pinned Slang"]
    fn single_pass_fluid_modules_run_their_pass_when_none_is_chosen() -> Result<()> {
        // Include-only wrappers with empty Inputs, as surface and film accepted before #4408.
        for name in ["fit", "film_publish"] {
            let (source, bindings) = water_program(name, |source| source.replace(&format!("#define FLUID_PASS fluid_{name}\n"), ""))?;
            let program = Compiler::discover().compile_compute(&source, Path::new("include-only.slang"), &bindings, 64)
                .with_context(|| format!("{name} without FLUID_PASS"))?;
            ensure!(program.inputs.fields.is_empty(), "{name}: {:?}", program.inputs.fields);
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires pinned Slang"]
    fn fluid_stage_outside_the_pass_table_is_refused() -> Result<()> {
        // A 0.4.0 wrapper (no fluid_status binding) and a 0.8.0-form wrapper
        // with one: both select a pass by stage from the module's table.
        let frozen: serde_json::Value = serde_json::from_str(include_str!("../../vork-render/tests/fixtures/water-0.4.0/scene.json"))?;
        let (status_less, status_less_bindings) = (frozen["programs"]["divergence"]["source"].as_str().unwrap().to_owned(), fluid_bindings(&frozen));
        ensure!(!status_less_bindings.contains("VORK_FLUID_STATUS_BOUND"), "fixture gained a status binding");
        let (with_status, status_bindings) = water_program("pressure_surface", |source| source
            .replace("struct Inputs {};", "struct Inputs {int stage=0;};").replace("#define FLUID_PASS fluid_pressure_surface\n", ""))?;
        let invalid_default = with_status.replace("struct Inputs {int stage=0;};", "struct Inputs {int stage=99;};");
        for (source, bindings, valid) in [(&status_less, &status_less_bindings, 2), (&with_status, &status_bindings, 21)] {
            let layout = Compiler::discover().compile_compute(source, Path::new("stage.slang"), bindings, 64)?.inputs;
            let pack = |values: serde_json::Value| layout.pack(&serde_json::from_value(values).unwrap(), |_, _| unreachable!());
            pack(serde_json::json!({"stage": valid}))?;
            pack(serde_json::json!({"stage": f64::from(valid)}))?; // Scene numbers arrive as floats.
            pack(serde_json::json!({}))?; // The initializer, 0, is fluid_init.
            for stage in [serde_json::json!(99), serde_json::json!(99.)] {
                let error = format!("{:#}", pack(serde_json::json!({"stage": stage})).unwrap_err());
                ensure!(error.starts_with("input stage: 99 is not a FluidStage; expected one of 0 (fluid_init), 1 (fluid_transfer_velocity)"), "{error}");
            }
        }
        let layout = Compiler::discover().compile_compute(&invalid_default, Path::new("stage.slang"), &status_bindings, 64)?.inputs;
        let error = format!("{:#}", layout.pack(&BTreeMap::new(), |_, _| unreachable!()).unwrap_err());
        ensure!(error.starts_with("input stage: the program's default 99 is not a FluidStage"), "{error}");
        Ok(())
    }
    #[test]
    #[ignore = "requires pinned Slang"]
    fn authored_fluid_stage_enum_restricts_no_input() -> Result<()> {
        // A program's own FluidStage and an unrelated int stage: only the
        // declaration fluid/entry.slang makes selects passes.
        let program = Compiler::discover().compile_compute(
            "enum FluidStage {Rise=3,Fall=5}; struct Inputs {int stage=0;}; void compute(ComputeContext ctx, Inputs inputs) { result_store(ctx.id.x, uint(inputs.stage + int(FluidStage::Rise))); }",
            Path::new("authored-stage.slang"),
            "struct Tick {uint frame;float time;float dt;uint reserved;}; [[vk::binding(0,0)]] ConstantBuffer<Tick> vork_tick; struct Offset { uint4 value; }; [[vk::binding(1,0)]] ConstantBuffer<Offset> vork_offset; [[vk::binding(2,0)]] RWStructuredBuffer<uint> result; void result_store(uint i,uint v){result[i]=v;}",
            64)?;
        let stage = program.inputs.fields.iter().find(|field| field.name == "stage").context("stage input")?;
        ensure!(stage.cases.is_none() && stage.enumeration.is_none(), "authored stage restricted: {:?}", stage.cases);
        let words = program.inputs.pack(&serde_json::from_value(serde_json::json!({"stage": 7}))?, |_, _| unreachable!())?;
        ensure!(words[stage.offset] == 7, "stage packed as {}", words[stage.offset]);
        program.inputs.pack(&BTreeMap::new(), |_, _| unreachable!())?;
        Ok(())
    }
    #[test]
    #[ignore = "requires pinned Slang"]
    fn authored_fluid_entry_paths_are_not_the_fluid_module() -> Result<()> {
        // Authored includes whose paths end in fluid/entry.slang: neither is the
        // module vork writes into the compiler workspace.
        let authored = Workspace::new()?;
        for directory in ["myfluid", "vendor/fluid", "other/fluid"] {
            fs::create_dir_all(authored.0.join(directory))?;
        }
        fs::write(authored.0.join("myfluid/entry.slang"), "enum FluidStage {Rise=3,Fall=5};\n")?;
        fs::write(authored.0.join("vendor/fluid/entry.slang"), "enum FluidStage {Rise=3,Fall=5};\n")?;
        fs::write(authored.0.join("other/fluid/entry.slang"), "void compute(ComputeContext ctx, Inputs inputs) { result_store(ctx.id.x, 1u); }\n")?;
        let origin = authored.0.join("authored.slang");
        let bindings = "struct Tick {uint frame;float time;float dt;uint reserved;}; [[vk::binding(0,0)]] ConstantBuffer<Tick> vork_tick; struct Offset { uint4 value; }; [[vk::binding(1,0)]] ConstantBuffer<Offset> vork_offset; [[vk::binding(2,0)]] RWStructuredBuffer<uint> result; void result_store(uint i,uint v){result[i]=v;}";
        for include in ["myfluid/entry.slang", "vendor/fluid/entry.slang"] {
            let program = Compiler::discover().compile_compute(
                &format!("#include \"{include}\"\nstruct Inputs {{int stage=0;}}; void compute(ComputeContext ctx, Inputs inputs) {{ result_store(ctx.id.x, uint(inputs.stage + int(FluidStage::Rise))); }}"),
                &origin, bindings, 64)?;
            let stage = program.inputs.fields.iter().find(|field| field.name == "stage").context("stage input")?;
            ensure!(stage.cases.is_none(), "{include} restricted stage: {:?}", stage.cases);
            let words = program.inputs.pack(&serde_json::from_value(serde_json::json!({"stage": 7}))?, |_, _| unreachable!())?;
            ensure!(words[stage.offset] == 7, "stage packed as {}", words[stage.offset]);
        }
        // Two definitions of compute, neither in the fluid module: Slang's own
        // redefinition error, not the retired fluid wrapper's refusal.
        let error = Compiler::discover().compile_compute(
            "struct Inputs {int stage=0;};\n#include \"other/fluid/entry.slang\"\nvoid compute(ComputeContext ctx, Inputs inputs) { result_store(ctx.id.x, 2u); }",
            &origin, bindings, 64).err().context("two definitions of compute compiled")?;
        let error = format!("{error:#}");
        ensure!(!error.contains("vork.fluid.build") && error.contains("compute"), "{error}");
        Ok(())
    }
    fn check_fluid_templates(json:&str, programs:&[&str], inputs:&[&str]) -> Result<()> {
        let scene:serde_json::Value=serde_json::from_str(json)?;
        let bindings=fluid_bindings(&scene);
        for &name in programs {
            let source=scene["programs"][name]["source"].as_str().unwrap();
            let result=Compiler::discover().compile_compute(source,Path::new("fluid-include.slang"),&bindings,64)?;
            ensure!(result.dependencies.is_empty(),"bundled fluid includes must not depend on checkout paths");
            let fields: Vec<_> = result.inputs.fields.iter().map(|field| field.name.as_str()).collect();
            ensure!(fields == inputs, "fluid program {name} inputs {fields:?}, expected {inputs:?}");
        }
        Ok(())
    }
    fn fluid_bindings(scene:&serde_json::Value) -> String {
        let mut bindings=String::from("struct Tick {uint frame;float time;float dt;uint reserved;}; [[vk::binding(0,0)]] ConstantBuffer<Tick> vork_tick; struct Offset {uint4 value;}; [[vk::binding(1,0)]] ConstantBuffer<Offset> vork_offset;");
        for (name,b) in scene["buffers"].as_object().unwrap() {
            if name == "fluid_status" { bindings += "\n#define VORK_FLUID_STATUS_BOUND 1\n"; }
            let ty=match b["type"].as_str().unwrap() {"f32"=>"float","u32"=>"uint","vec3"=>"float3","vec4"=>"float4",_=>unreachable!()};
            let dims=b["dims"].as_array().map(|d|d.iter().map(|v|v.as_u64().unwrap()).collect::<Vec<_>>()).unwrap_or_else(||vec![b["data"].as_array().unwrap().len() as u64,1,1]);
            bindings+=&format!("static const uint {name}_count={}u; static const uint3 {name}_dims=uint3({},{},{}); {ty} {name}_load(uint i) {{return {ty}(0);}} void {name}_store(uint i,{ty} v) {{}}",dims.iter().product::<u64>(),dims[0],dims[1],dims[2]);
            if ty=="uint" {bindings+=&format!("uint {name}_atomic_min(uint i,uint v) {{return 0xffffffffu;}} uint {name}_atomic_compare_exchange(uint i,uint expected,uint desired) {{return expected;}}");}
        }
        bindings
    }

}

/// Entry resource use, including opaque query arguments, for installed compute views.
pub fn compute_used_bindings(source:&str)->Result<std::collections::BTreeSet<u32>> {
    let source=format!("{source}\n{}",crate::trace::validation_stubs());
    let module=naga::front::wgsl::parse_str(&source).map_err(|error|anyhow::anyhow!(error.emit_to_string(&source)))?;
    let info=naga::valid::Validator::new(naga::valid::ValidationFlags::all(),naga::valid::Capabilities::SHADER_FLOAT16_IN_FLOAT32 | naga::valid::Capabilities::SHADER_FLOAT32_ATOMIC).validate(&module).map_err(|error|anyhow::anyhow!("{error:?}"))?;
    let entry=module.entry_points.iter().position(|entry|entry.name=="vork_entry").context("compute input reflection requires vork_entry")?;
    Ok(module.global_variables.iter().filter_map(|(handle,global)|global.binding.filter(|binding|binding.group==0 && !info.get_entry_point(entry)[handle].is_empty()).map(|binding|binding.binding)).collect())
}
