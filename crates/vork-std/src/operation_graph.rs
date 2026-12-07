//! Preflight named modelling references before opening any input resources.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use vork_scene::v2::{definitions, document_writes, named_references};

fn operand(value: &Value) -> Result<&str> {
    value
        .as_str()
        .or_else(|| value.get("geometry")?.as_str())
        .filter(|name| !name.is_empty())
        .context("supply a geometry name or an object with geometry and optional TRS")
}

fn dependencies(value: &Value) -> Result<Vec<&str>> {
    match value.get("geo").and_then(Value::as_str) {
        Some("boolean") => {
            let inputs = value
                .get("inputs")
                .and_then(Value::as_array)
                .context("boolean requires ordered inputs")?;
            ensure!(inputs.len() >= 2, "boolean needs at least two inputs");
            inputs
                .iter()
                .enumerate()
                .map(|(i, v)| operand(v).with_context(|| format!("inputs[{i}]")))
                .collect()
        }
        Some("bevel") => Ok(vec![operand(
            value.get("input").context("bevel requires input")?,
        )?]),
        _ => Ok(Vec::new()),
    }
}

fn imported_assets(document: &Value) -> BTreeSet<&str> {
    let mut assets = BTreeSet::new();
    let mut arrays = vec![document.get("nodes")];
    while let Some(array) = arrays.pop() {
        for node in array.and_then(Value::as_array).into_iter().flatten() {
            if node.get("type").and_then(Value::as_str) == Some("asset")
                && let Some(name) = node
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
            {
                assets.insert(name);
            }
            arrays.push(node.get("children"));
        }
    }
    assets
}

pub fn asset_selector(name: &str, mut is_asset: impl FnMut(&str) -> bool) -> Option<(&str, &str)> {
    name.rmatch_indices('/').find_map(|(at, _)| {
        let (owner, selector) = (&name[..at], &name[at + 1..]);
        is_asset(owner).then_some((owner, selector))
    })
}

pub fn order(document: &Value) -> Result<Vec<&str>> {
    let Some(table) = document.get("geometry").and_then(Value::as_object) else {
        return Ok(Vec::new());
    };
    if !table.values().any(|geometry| {
        matches!(
            geometry.get("geo").and_then(Value::as_str),
            Some("boolean" | "bevel")
        )
    }) {
        let mut names: Vec<_> = table.keys().map(String::as_str).collect();
        names.sort_unstable();
        return Ok(names);
    }
    let assets = imported_assets(document);
    let mut graph = BTreeMap::new();
    let mut referenced = BTreeSet::new();
    let mut errors = Vec::new();
    for (name, value) in table {
        let deps = dependencies(value).unwrap_or_else(|e| {
            errors.push(format!("geometry {name}: {e:#}"));
            Vec::new()
        });
        referenced.extend(deps.iter().copied());
        graph.insert(name.as_str(), deps);
    }
    let mut finished = BTreeSet::new();
    let mut ordered = Vec::new();
    let roots = graph
        .keys()
        .copied()
        .filter(|name| !referenced.contains(name));
    for root in roots.chain(graph.keys().copied()) {
        if finished.contains(root) {
            continue;
        }
        let mut active = BTreeSet::from([root]);
        let mut stack = vec![(root, 0)];
        while let Some((name, next)) = stack.last_mut() {
            let name = *name;
            let Some(&child) = graph[name].get(*next) else {
                stack.pop();
                active.remove(name);
                finished.insert(name);
                ordered.push(name);
                continue;
            };
            *next += 1;
            let problem = if !graph.contains_key(child) {
                if asset_selector(child, |owner| assets.contains(owner)).is_some() {
                    continue;
                }
                "missing geometry, define the input or correct its name"
            } else if active.contains(child) {
                "cycle, remove the recursive input"
            } else {
                if !finished.contains(child) {
                    stack.push((child, 0));
                    active.insert(child);
                }
                continue;
            };
            let path = stack
                .iter()
                .map(|(n, _)| *n)
                .chain([child])
                .collect::<Vec<_>>()
                .join(" -> ");
            errors.push(format!("{path}: {problem}"));
        }
    }
    if !errors.is_empty() {
        errors.sort();
        bail!("{}", errors.join("; "));
    }
    Ok(ordered)
}

/// The part of a scene one modelling operation reads: the geometry it reaches
/// through other operations, and the buffers that geometry names in its
/// buffer fields (the typed slots of [`named_references`]). A modelling call
/// parses and validates only this, so a problem elsewhere in the scene cannot
/// refuse it.
///
/// An imported operand is placed by the scene's node tree, its constraints and
/// its animation, and an operand whose buffers something can write (a compute
/// material binding them writable, a take playing into them, by the rule the
/// loaded scene applies: [`document_writes`]) is computed; either keeps the
/// whole scene, whose freeze check refuses it. A reader of the same buffers (a
/// node instancing with them, a surface material sampling them) changes
/// nothing the operation reads, so it does not.
pub fn operand_scene(document: &Value, root: &str) -> Value {
    let Some(table) = document.get("geometry").and_then(Value::as_object) else {
        return document.clone();
    };
    let assets = imported_assets(document);
    let mut geometry = serde_json::Map::new();
    let mut buffers = BTreeSet::new();
    let mut inline = Vec::new();
    let mut stack = vec![root];
    while let Some(name) = stack.pop() {
        if geometry.contains_key(name) {
            continue;
        }
        let Some(value) = table.get(name) else {
            if asset_selector(name, |owner| assets.contains(owner)).is_some() {
                return document.clone();
            }
            // Missing: expansion reports it with its full path.
            continue;
        };
        if ["take", "output", "generation"]
            .iter()
            .any(|field| value.get(field).is_some())
        {
            return document.clone();
        }
        stack.extend(dependencies(value).unwrap_or_default());
        // Std shapes and operations carry options, not buffer fields.
        if value.get("std").is_none() && value.get("geo").is_none() {
            named_references("geometry", value, &mut |table, name| {
                if table == "buffers" {
                    buffers.insert(name);
                }
            });
            definitions("geometry", value, &mut |table, definition| {
                if table == "buffers" {
                    inline.push(definition);
                }
            });
        }
        geometry.insert(name.to_owned(), value.clone());
    }
    let inline = &inline;
    if document_writes(document, &|slot| match slot {
        Value::String(name) => buffers.contains(name.as_str()),
        definition => inline.contains(&definition),
    }) {
        return document.clone();
    }
    let entries = |field: &str| {
        document
            .get(field)
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(|entries| entries.iter())
    };
    let mut scoped = serde_json::Map::new();
    for key in ["$schema", "version"] {
        if let Some(value) = document.get(key) {
            scoped.insert(key.into(), value.clone());
        }
    }
    scoped.insert("nodes".into(), Value::Array(vec![]));
    let kept: serde_json::Map<_, _> = entries("buffers")
        .filter(|(name, _)| buffers.contains(name.as_str()))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    if !kept.is_empty() {
        scoped.insert("buffers".into(), Value::Object(kept));
    }
    scoped.insert("geometry".into(), Value::Object(geometry));
    Value::Object(scoped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn shared_inputs_precede_each_consumer_once() {
        let scene = json!({"geometry":{
            "a":{"geo":"boolean","inputs":["z","c"]},
            "c":{"geo":"bevel","input":{"geometry":"z","scale":[1,2,1]}},
            "z":{"std":"box"}
        }});
        assert_eq!(order(&scene).unwrap(), ["z", "c", "a"]);
    }

    #[test]
    fn imported_operands_are_leaves_and_geometry_keys_take_precedence() {
        let mut scene = json!({"nodes":[{"children":[{"type":"asset","name":"car","file":"car.glb"}]}],
            "geometry":{"finished":{"geo":"bevel","input":"car/Wheel"}}});
        assert_eq!(order(&scene).unwrap(), ["finished"]);
        scene["geometry"]["car/Wheel"] = json!({"std":"box"});
        assert_eq!(order(&scene).unwrap(), ["car/Wheel", "finished"]);
    }

    #[test]
    fn reports_paths_before_evaluation() {
        let scene = json!({"geometry":{
            "visible":{"geo":"bevel","input":"cut"},
            "cut":{"geo":"boolean","inputs":["wall",{"geometry":"cut"}]},
            "other":{"geo":"bevel","input":"absent"}
        }});
        let e = order(&scene).unwrap_err().to_string();
        for path in [
            "visible -> cut -> wall",
            "visible -> cut -> cut",
            "other -> absent",
        ] {
            assert!(e.contains(path), "{e}");
        }
    }

    #[test]
    fn an_operation_reads_only_its_operands() {
        let scene = json!({"version":2,
        "nodes":[{"name":"wall","geometry":"pierced","materials":["brick"]}],
        "materials":{"brick":{"base_color":"screen"}},
        "images":{"screen":{"canvas":{"broken":true}}},
        "buffers":{"p":{"type":"vec3","data":[]},"i":{"type":"u32","data":[]},"unused":{"type":"f32","data":[]}},
        "geometry":{
            "blank":{"attributes":{"POSITION":"p"},"indices":"i"},
            "cutter":{"std":"cylinder"},
            "pierced":{"geo":"boolean","operation":"difference","inputs":["blank",{"geometry":"cutter"}]},
            "finished":{"geo":"bevel","input":"pierced","width":0.01},
            "other":{"std":"text","text":"far away"}
        }});
        let scoped = operand_scene(&scene, "finished");
        assert_eq!(
            scoped,
            json!({"version":2,"nodes":[],
            "buffers":{"p":{"type":"vec3","data":[]},"i":{"type":"u32","data":[]}},
            "geometry":{
                "blank":{"attributes":{"POSITION":"p"},"indices":"i"},
                "cutter":{"std":"cylinder"},
                "pierced":{"geo":"boolean","operation":"difference","inputs":["blank",{"geometry":"cutter"}]},
                "finished":{"geo":"bevel","input":"pierced","width":0.01}
            }})
        );
        // A string that happens to name a table entry is not a reference:
        // "box" is the operand's own name, not the malformed buffer "box".
        let mut same_name = json!({"version":2,"nodes":[],
            "buffers":{"box":{"type":"vec3","data":"not a buffer"}},
            "images":{"box":{"canvas":{"broken":true}}},
            "geometry":{"box":{"std":"box"},"rounded":{"geo":"bevel","input":"box","width":0.01}}});
        assert_eq!(
            operand_scene(&same_name, "rounded"),
            json!({"version":2,"nodes":[],
            "geometry":{"box":{"std":"box"},"rounded":{"geo":"bevel","input":"box","width":0.01}}})
        );
        // Readers of an operand's buffer change nothing it reads (audit
        // 328-4): a node instancing with it, a surface material sampling it,
        // and an unrelated broken image stay out.
        let mut readers = json!({"version":2,
            "buffers":{"p":{"type":"vec3","data":[]}},
            "images":{"p":{"canvas":{"broken":true}},"bad":{"canvas":{"broken":true}}},
            "programs":{"look":{"source":"x"}},
            "materials":{"tint":{"program":"look","inputs":{"offsets":{"buffer":"p"}}},
                "plain":{"base_color":"bad"}},
            "nodes":[{"name":"crowd","geometry":"cube","instances":{"attributes":{"TRANSLATION":"p"}}}],
            "geometry":{"cube":{"std":"box"},"blank":{"attributes":{"POSITION":"p"}},
                "rounded":{"geo":"bevel","input":"blank","width":0.01}}});
        assert_eq!(
            operand_scene(&readers, "rounded"),
            json!({"version":2,"nodes":[],
            "buffers":{"p":{"type":"vec3","data":[]}},
            "geometry":{"blank":{"attributes":{"POSITION":"p"}},
                "rounded":{"geo":"bevel","input":"blank","width":0.01}}})
        );
        // A compute program writing it is a writer: the whole scene decides.
        readers["programs"]["look"]["schedule"] = json!("frame");
        assert_eq!(operand_scene(&readers, "rounded"), readers);
        // An operand buffer that a material of an unknown program binds may
        // be computed too.
        same_name["geometry"]["box"] = json!({"attributes":{"POSITION":"box"}});
        same_name["materials"] = json!({"wind":{"program":"push","inputs":{"positions":{"buffer":"box"}}}});
        assert_eq!(operand_scene(&same_name, "rounded"), same_name);
        let mut imported = scene.clone();
        imported["nodes"] = json!([{"type":"asset","name":"car","file":"car.glb"}]);
        imported["geometry"]["finished"]["input"] = json!("car/Wheel");
        assert_eq!(operand_scene(&imported, "finished"), imported);
    }

    /// Audit 352: a writer of an operand's buffer keeps the whole scene,
    /// wherever it is authored, so the loaded scene's freeze check sees it.
    #[test]
    fn a_writer_anywhere_keeps_the_scene() {
        let scoped = json!({"version":2,"nodes":[],
            "buffers":{"p":{"type":"vec3","data":[]}},
            "geometry":{"blank":{"attributes":{"POSITION":"p"}},
                "rounded":{"geo":"bevel","input":"blank","width":0.01}}});
        let base = json!({"version":2,
            "buffers":{"p":{"type":"vec3","data":[]}},
            "nodes":[{"name":"group","children":[{"name":"crowd","type":"mesh","geometry":"cube",
                "instances":{"attributes":{"TRANSLATION":"p"}}}]}],
            "geometry":{"cube":{"std":"box"},"blank":{"attributes":{"POSITION":"p"}},
                "rounded":{"geo":"bevel","input":"blank","width":0.01}}});
        // 352-1: instancing with the operand's buffer reads it; playing a
        // take into it, in a child node, writes it.
        assert_eq!(operand_scene(&base, "rounded"), scoped);
        let mut playing = base.clone();
        playing["nodes"][0]["children"][0]["instances"]["take"] = json!("crowd.take");
        assert_eq!(operand_scene(&playing, "rounded"), playing);
        // 352-2: a geometry take writes its columns, named or inline.
        let take = json!({"take":"rain.take","attributes":{"POSITION":"p"}});
        let mut named = base.clone();
        named["geometry"]["rain"] = take.clone();
        named["nodes"][0]["children"][0]["geometry"] = json!("rain");
        assert_eq!(operand_scene(&named, "rounded"), named);
        let mut inline = base.clone();
        inline["nodes"][0]["children"][0]["geometry"] = take;
        assert_eq!(operand_scene(&inline, "rounded"), inline);
        // An inline operand buffer and an inline take column with the same
        // content load as one buffer.
        let column = json!({"type":"vec3","data":[[0,0,0]]});
        let mut shared = base.clone();
        shared["geometry"]["blank"]["attributes"]["POSITION"] = column.clone();
        shared["nodes"][0]["children"][0]["instances"] =
            json!({"take":"crowd.take","attributes":{"TRANSLATION":column}});
        assert_eq!(operand_scene(&shared, "rounded"), shared);
        // 352-3: an authored program resolves before the std namespace.
        let mut deform = base.clone();
        deform["programs"] = json!({"std/deform":{"source":"x","schedule":"frame","dispatch":1}});
        deform["materials"] =
            json!({"wind":{"program":"std/deform","inputs":{"positions":{"buffer":"p"}}}});
        assert_eq!(operand_scene(&deform, "rounded"), deform);
        // 352 kludge 1: the loaded scene's rule, so a frame program reading
        // simulation state is a reader and does not keep the scene.
        let mut state = base.clone();
        state["programs"] = json!({"look":{"source":"x","schedule":"frame","dispatch":1}});
        state["materials"] = json!({"look":{"program":"look","inputs":{"state":{"buffer":"p"}}}});
        state["simulation"] = json!({"t0":0,"dt":0.01,"seed":7,"state":["p"],"init":[],"steps":[]});
        assert_eq!(operand_scene(&state, "rounded"), scoped);
    }
}
