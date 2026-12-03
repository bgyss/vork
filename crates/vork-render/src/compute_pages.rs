// Physical storage declarations and selection are linked to the portable compute
// artifact at install. Native query pipelines consume the same slot assignment.
struct ComputePage {
    binding: u32,
    slot: usize,
    reader: &'static str,
    writable: bool,
    atomic: bool,
}
// Below WebGPU's guaranteed 16 KiB uniform binding limit. Larger tables
// (including arbitrary split-span lists) use the storage provider.
const UNIFORM_LAYOUT_RECORDS: usize = 256;
struct ComputePages {
    pages: Vec<ComputePage>,
    uniform: bool,
    contiguous: bool,
}

impl ComputePages {
    fn new(
        used: &BTreeSet<u32>,
        writable: &BTreeSet<u32>,
        atomic: &BTreeSet<u32>,
        implicit: &[GeometryInputBinding],
        uniform: bool,
        contiguous: bool,
    ) -> Self {
        let mut pages: Vec<_> = used
            .iter()
            .enumerate()
            .map(|(slot, page)| ComputePage {
                binding: 4 + slot as u32,
                slot,
                reader: "vork_page_read",
                writable: writable.contains(page),
                atomic: atomic.contains(page),
            })
            .collect();
        let mut predecessor = 0;
        for entry in implicit {
            let (reader, slot) = match entry.input {
                GeometryInput::Previous(page) => (
                    "vork_previous_read",
                    used.iter().position(|p| *p == page).unwrap(),
                ),
                GeometryInput::Predecessor(_) => {
                    let slot = predecessor;
                    predecessor += 1;
                    ("vork_geometry_read", slot)
                }
                GeometryInput::Reference => continue,
            };
            pages.push(ComputePage {
                binding: entry.binding,
                slot,
                reader,
                writable: false,
                atomic: false,
            });
        }
        Self {
            pages,
            uniform,
            contiguous,
        }
    }

    fn single_slot_per_reader(&self) -> bool {
        self.pages.iter().all(|p| p.slot == 0)
    }

    fn wgsl(&self) -> String {
        let mut shader = if self.uniform {
            format!(
                "@group(0) @binding(2) var<uniform> vork_layout:array<vec4<u32>,{UNIFORM_LAYOUT_RECORDS}>;\n"
            )
        } else {
            "@group(0) @binding(2) var<storage,read> vork_layout:array<vec4<u32>>;\n".into()
        };
        shader.push_str("fn vork_binding_record(i:u32)->vec4<u32>{return vork_layout[i];}\n");
        shader.push_str(
            "fn vork_binding_address(i:u32,word:u32)->vec2<u32> {let range=vork_layout[i];\n",
        );
        if self.contiguous {
            let slot = if self.single_slot_per_reader() {
                "0u"
            } else {
                "range.z"
            };
            write!(shader, "return vec2({slot},range.x+word);}}\n").unwrap();
        } else {
            shader.push_str(
                r#"
    if(word<range.w) {return vec2(range.z,range.x+word);}
    for(var j=0u;j<range.y;j++) {
        let span=vork_layout[range.x+j];
        if(word>=span.x && word<span.y) {return vec2(span.w,span.z+(word-span.x));}
    }
    return vec2(0xffffffffu,0u);
}
"#,
            );
        }
        for page in &self.pages {
            let access = if page.writable { "read_write" } else { "read" };
            let ty = if page.atomic { "atomic<u32>" } else { "u32" };
            let binding = page.binding;
            writeln!(shader,"@group(0) @binding({binding}) var<storage,{access}> vork_storage_{binding}:array<{ty}>;").unwrap();
        }
        for reader in ["vork_page_read", "vork_previous_read", "vork_geometry_read"] {
            let column = if reader == "vork_previous_read" { ",column:u32" } else { "" };
            writeln!(shader, "fn {reader}(a:vec2<u32>{column})->u32 {{ switch a.x {{").unwrap();
            for page in self.pages.iter().filter(|page| page.reader == reader) {
                let at = format!("vork_storage_{}[a.y]", page.binding);
                let load = if page.atomic {
                    format!("atomicLoad(&{at})")
                } else {
                    at
                };
                writeln!(shader, "case {}u: {{return {load};}}", page.slot).unwrap();
            }
            shader.push_str("default: {return 0u;} } }\n");
        }
        shader.push_str("fn vork_page_write(a:vec2<u32>,v:u32) {switch a.x {\n");
        for page in self.pages.iter().filter(|page| page.writable) {
            let at = format!("vork_storage_{}[a.y]", page.binding);
            let store = if page.atomic {
                format!("atomicStore(&{at},v)")
            } else {
                format!("{at}=v")
            };
            writeln!(shader, "case {}u: {{{store};}}", page.slot).unwrap();
        }
        shader.push_str("default: {} } }\n");
        shader.push_str(
            "fn vork_page_atomic(a:vec2<u32>,op:u32,v:u32,desired:u32)->u32 {switch a.x {\n",
        );
        for page in self.pages.iter().filter(|page| page.atomic) {
            let at = format!("&vork_storage_{}[a.y]", page.binding);
            writeln!(shader, "case {}u: {{switch op {{", page.slot).unwrap();
            for (code, operation) in ["Add", "Sub", "Min", "Max", "And", "Or", "Xor", "Exchange"]
                .iter()
                .enumerate()
            {
                writeln!(
                    shader,
                    "case {code}u: {{return atomic{operation}({at},v);}}"
                )
                .unwrap();
            }
            writeln!(shader,"case 8u: {{loop {{let r=atomicCompareExchangeWeak({at},v,desired); if(r.exchanged || r.old_value!=v) {{return r.old_value;}}}}}}
                default: {{var old=atomicLoad({at}); loop {{let r=atomicCompareExchangeWeak({at},old,bitcast<u32>(bitcast<f32>(old)+bitcast<f32>(v))); if(r.exchanged) {{return old;}} old=r.old_value;}}}} }} }}").unwrap();
        }
        shader.push_str("default: {} } return select(0u,0xffffffffu,op==2u); }\n");
        shader
    }

    fn slang(&self) -> String {
        let mut shader = if self.uniform {
            format!(
                "struct VorkLayout {{uint4 rows[{UNIFORM_LAYOUT_RECORDS}];}}; [[vk::binding(2,0)]] ConstantBuffer<VorkLayout> vork_layout;\nuint4 vork_binding_record(uint i) {{return vork_layout.rows[i];}}\n"
            )
        } else {
            "[[vk::binding(2,0)]] StructuredBuffer<uint4> vork_layout;\nuint4 vork_binding_record(uint i) {return vork_layout[i];}\n".into()
        };
        shader.push_str(
            "uint2 vork_binding_address(uint i,uint word) {uint4 range=vork_binding_record(i);\n",
        );
        if self.contiguous {
            let slot = if self.single_slot_per_reader() {
                "0u"
            } else {
                "range.z"
            };
            write!(shader, "return uint2({slot},range.x+word); }}\n").unwrap();
        } else {
            shader.push_str(
                r#"
    if(word<range.w) return uint2(range.z,range.x+word);
    for(uint j=0;j<range.y;++j) {
        uint4 span=vork_binding_record(range.x+j);
        if(word>=span.x && word<span.y) return uint2(span.w,span.z+(word-span.x));
    }
    return uint2(0xffffffffu,0u);
}
"#,
            );
        }
        for page in &self.pages {
            let access = if page.writable { "RW" } else { "" };
            let ty = if page.atomic { "Atomic<uint>" } else { "uint" };
            let binding = page.binding;
            writeln!(shader,"[[vk::binding({binding},0)]] {access}StructuredBuffer<{ty}> vork_storage_{binding};").unwrap();
        }
        for reader in ["vork_page_read", "vork_previous_read", "vork_geometry_read"] {
            let column = if reader == "vork_previous_read" { ",uint column" } else { "" };
            writeln!(shader, "uint {reader}(uint2 a{column}) {{switch(a.x) {{").unwrap();
            for page in self.pages.iter().filter(|page| page.reader == reader) {
                let load = if page.atomic { ".load()" } else { "" };
                writeln!(
                    shader,
                    "case {}: return vork_storage_{}[a.y]{load};",
                    page.slot, page.binding
                )
                .unwrap();
            }
            shader.push_str("default: return 0u;} }\n");
        }
        shader.push_str("void vork_page_write(uint2 a,uint v) {switch(a.x) {\n");
        for page in self.pages.iter().filter(|page| page.writable) {
            let store = if page.atomic { ".store(v)" } else { "=v" };
            writeln!(
                shader,
                "case {}: vork_storage_{}[a.y]{store};return;",
                page.slot, page.binding
            )
            .unwrap();
        }
        shader.push_str("default: return;} }\n");
        shader.push_str(
            "uint vork_page_atomic(uint2 a,uint op,uint v,uint desired) {switch(a.x) {\n",
        );
        for page in self.pages.iter().filter(|page| page.atomic) {
            let at = format!("vork_storage_{}[a.y]", page.binding);
            writeln!(shader, "case {}: switch(op) {{", page.slot).unwrap();
            for (code, method) in vork_slang::COMPUTE_ATOMICS[..8].iter().enumerate() {
                writeln!(shader, "case {code}: return {at}.{method}(v);").unwrap();
            }
            writeln!(shader,"case 8: return {at}.compareExchange(v,desired); default: {{uint old={at}.load(); for(;;) {{uint prior={at}.compareExchange(old,asuint(asfloat(old)+asfloat(v))); if(prior==old) return old; old=prior;}} }} }}").unwrap();
        }
        shader.push_str("default: return op==2u ? 0xffffffffu : 0u;} }\n");
        shader
    }
}
