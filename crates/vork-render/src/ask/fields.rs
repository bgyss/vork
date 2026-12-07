use super::evaluation::{CpuScene, Pose};
use anyhow::{Context, Result};
use serde_json::{Value, json};

fn lookup(mut value: Value, path: &str) -> Result<Value> {
    if path.is_empty() {
        return Ok(value);
    }
    for key in path.split('.') {
        value = value
            .get(key)
            .or_else(|| key.parse::<usize>().ok().and_then(|i| value.get(i)))
            .cloned()
            .with_context(|| format!("ask: field {path:?} does not exist on this value"))?;
    }
    Ok(value)
}

pub(super) fn named<'a>(path: &'a str, names: impl Iterator<Item = &'a str>) -> Option<(&'a str, &'a str)> {
    names
        .filter(|name| !name.is_empty())
        .filter_map(|name| {
            path.strip_prefix(name)
                .and_then(|tail| tail.strip_prefix('.').map(|tail| (name, tail)))
        })
        .max_by_key(|(name, _)| name.len())
}

fn node(pose: &Pose, index: usize) -> Result<Value> {
    let source = &pose.nodes[index].node;
    let mut value = serde_json::to_value(source)?;
    // These fields deliberately omit defaults when writing a scene; an answer
    // still exposes the decoded Rust value, including an identity rotation.
    value["rotation"] = json!(source.transform.resolved_rotation());
    // Scene serialization leaves tool data out; a read returns it as authored.
    if let Some(extras) = &source.extras {
        value["extras"] = Value::Object(extras.clone());
    }
    if let Some(composition) = &source.composition {
        value["composition"]["compositor"] = compositor(&composition.compositor)?;
    }
    value["children"] = Value::Array(
        pose.nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.parent == Some(index))
            .map(|(i, _)| node(pose, i))
            .collect::<Result<_>>()?,
    );
    Ok(value)
}

fn material(
    scene: &CpuScene,
    name: &str,
    source: &vork_scene::v2::Material,
    tail: Option<&str>,
) -> Result<Value> {
    let mut value = serde_json::to_value(source)?;
    if source.implementation() == vork_scene::v2::MaterialImplementation::OpenPbr {
        for parameter in vork_scene::v2::OPENPBR {
            if !source.inputs.contains_key(parameter.name) {
                value["inputs"][parameter.name] =
                    if parameter.kind == vork_scene::v2::OpenPbrKind::Bool {
                        json!(parameter.default[0] != 0.)
                    } else if parameter.default.len() == 1 {
                        json!(parameter.default[0])
                    } else {
                        json!(parameter.default)
                    };
            }
        }
    }
    if source.implementation() != vork_scene::v2::MaterialImplementation::OpenPbr {
        let wanted = tail
            .and_then(|t| t.strip_prefix("inputs."))
            .map(|t| t.split('.').next().unwrap());
        let all = tail.is_none() || tail == Some("inputs");
        if all || wanted.is_some_and(|name| !source.inputs.contains_key(name)) {
            for (name, default) in scene.input_defaults(name, source)? {
                if source.inputs.contains_key(&name) || (!all && wanted != Some(name.as_str())) {
                    continue;
                }
                value["inputs"][&name]=default.with_context(||format!(
                    "not built yet: this answer needs program {:?} input {name:?}; author its input value",source.program))?;
            }
        }
    }
    Ok(value)
}

fn compositor(entries: &[vork_scene::v2::CompositeEntry]) -> Result<Value> {
    let mut value = serde_json::to_value(entries)?;
    for (value, entry) in value.as_array_mut().unwrap().iter_mut().zip(entries) {
        if let vork_scene::v2::CompositeEntry::Node(step) = entry {
            value["name"] = json!(step.name);
            value["resolution"] = serde_json::to_value(&step.resolution)?;
        }
    }
    Ok(value)
}

/// A generated column read as explicit expansion publishes it: its rows as
/// `data` and no file `count`. Only the rows `tail` reaches are formatted.
fn generated_buffer(scene: &CpuScene, mut entry: Value, name: &str, tail: &str) -> Result<Value> {
    entry["count"] = Value::Null;
    if let Some(row) = tail.strip_prefix("data.") {
        let (index, component) = row.split_once('.').unwrap_or((row, ""));
        let index = index.parse::<usize>().context("ask: data requires a row index")?;
        let mut row = scene.buffer(name, false, Some([index, 1]))?;
        return lookup(row[0].take(), component);
    }
    if tail.is_empty() || tail == "data" {
        entry["data"] = scene.buffer(name, false, None)?;
    }
    lookup(entry, tail)
}

pub(super) fn read(
    scene: &CpuScene,
    pose: &Pose,
    request: &vork_time::Request,
    path: &str,
) -> Result<Value> {
    if let Some(path) = path.strip_prefix("nodes.") {
        let (name, tail) = named(path, scene.nodes.iter().map(|n| n.node.name.as_str()))
            .context("ask: field needs a named node and a property")?;
        return lookup(node(pose, scene.node(name)?)?, tail);
    }
    if let Some(path) = path.strip_prefix("materials.") {
        let (name, tail) = named(path, pose.materials.keys().map(String::as_str))
            .context("ask: field needs a named material and a property")?;
        return lookup(material(scene, name, &pose.materials[name], Some(tail))?, tail);
    }
    // The stored form: generated columns stay descriptors until a field reads them.
    let mut value = serde_json::to_value::<&vork_scene::v2::SceneFields>(&scene.scene)?;
    value["$schema"] = json!(scene.scene.schema);
    value["simulation"] = serde_json::to_value(&scene.scene.simulation)?;
    value["propagation"] = serde_json::to_value(&scene.scene.propagation)?;
    value["render"] = serde_json::to_value(&pose.render)?;
    // A composition's entries read back with their nullable fields: the scene's, each rendered image's and
    // (in `node`) each node's.
    if let Some(composition) = &scene.scene.composition {
        value["composition"]["compositor"] = compositor(&composition.compositor)?;
    }
    for (name, image) in &scene.scene.images {
        if let Some(composition) = &image.composition {
            value["images"][name]["composition"]["compositor"] = compositor(&composition.compositor)?;
        }
    }
    if path == "nodes" {
        return Ok(Value::Array(
            pose.nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.parent.is_none())
                .map(|(i, _)| node(pose, i))
                .collect::<Result<_>>()?,
        ));
    }
    if path == "materials" {
        return Ok(Value::Object(
            pose.materials
                .iter()
                .map(|(name, m)| Ok((name.clone(), material(scene, name, m, None)?)))
                .collect::<Result<_>>()?,
        ));
    }
    for (name, geometry) in &scene.scene.geometry {
        value["geometry"][name]["crease_edge"] = json!(geometry.crease_edge);
        value["geometry"][name]["status"] = serde_json::to_value(&geometry.status)?;
    }
    for (name, program) in &scene.scene.programs {
        value["programs"][name]["source_origin"] = json!(program.source_origin);
    }
    if path == "images" || path.starts_with("images.") {
        for name in scene.scene.images.keys() {
            value["images"][name]["time"] =
                json!(scene.image_time(name, pose, request)?.numeric()?);
        }
    }
    if path.is_empty() || path == "buffers" {
        for name in scene.scene.generated_buffer_words.keys() {
            let entry = value["buffers"][name].take();
            value["buffers"][name] = generated_buffer(scene, entry, name, "")?;
        }
    }
    for table in ["images", "buffers", "geometry", "programs"] {
        if let Some(path) = path.strip_prefix(&format!("{table}.")) {
            let (name, tail) = named(
                path,
                value[table].as_object().unwrap().keys().map(String::as_str),
            )
            .with_context(|| format!("ask: field needs a named {table} entry and a property"))?;
            if table == "buffers" && scene.scene.generated_buffer_words.contains_key(name) {
                return generated_buffer(scene, value[table][name].clone(), name, tail);
            }
            return lookup(value[table][name].clone(), tail);
        }
    }
    lookup(value, path)
}
