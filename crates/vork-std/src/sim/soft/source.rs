use super::rest::{Body, prepare};
use crate::sim::Source;
use anyhow::{Context, Result, ensure};
use glam::{DMat4, DQuat};
use serde_json::Value;
use std::path::{Path, PathBuf};
use vork_scene::v2::Transform;

fn assets(
    nodes: &[Value],
    parent: DMat4,
    assets: &mut Vec<(String, PathBuf, DMat4)>,
) -> Result<()> {
    for node in nodes {
        let mut trs = serde_json::Map::new();
        for key in ["translation", "rotation", "scale"] {
            if let Some(value) = node.get(key) {
                trs.insert(key.to_owned(), value.clone());
            }
        }
        let transform: Transform = serde_json::from_value(Value::Object(trs))?;
        let world = parent
            * DMat4::from_scale_rotation_translation(
                glam::Vec3::from_array(transform.scale).as_dvec3(),
                DQuat::from_array(
                    transform
                        .rotation
                        .unwrap_or([0., 0., 0., 1.])
                        .map(f64::from),
                ),
                glam::Vec3::from_array(transform.translation).as_dvec3(),
            );
        if node["type"] == "asset"
            && let Some(file) = node["file"]
                .as_str()
                .filter(|f| vork_usd::is_file(Path::new(f)))
        {
            assets.push((
                node["name"].as_str().unwrap_or_default().to_owned(),
                PathBuf::from(file),
                world,
            ));
        }
        if let Some(children) = node["children"].as_array() {
            self::assets(children, world, assets)?;
        }
    }
    Ok(())
}

pub(super) fn resolve(
    scene: &Source,
    body: &str,
) -> Result<(String, String, Body, Vec<super::binding::Visual>)> {
    let (nodes, base) = match scene {
        Source::Document(scene, _) => (scene["nodes"].clone(), Path::new(".")),
        Source::Typed(scene, _, base) => (serde_json::to_value(&scene.nodes)?, *base),
        Source::Names(_) => anyhow::bail!("body lookup requires scene nodes"),
    };
    let mut candidates = Vec::new();
    assets(
        nodes.as_array().context("expected scene nodes")?,
        DMat4::IDENTITY,
        &mut candidates,
    )?;
    let mut bodies = Vec::new();
    for (name, file, world) in candidates {
        if !body.starts_with('/') && name != body {
            continue;
        }
        let path = base.join(file);
        let scene = vork_usd::Scene::read(&path, &vork_inputs::bytes(&path)?, |p| {
            Ok(vork_inputs::bytes(p)?.to_vec())
        })?;
        let stage = scene.physics(|_, _, _| {})?;
        for (p, prim) in &stage.prims {
            if prim
                .schemas
                .iter()
                .any(|s| s == "OmniPhysicsDeformableBodyAPI")
                && (!body.starts_with('/') || p == body)
            {
                ensure!(
                    prim.unsupported.is_empty(),
                    "{p}: unsupported body fields {:?}",
                    prim.unsupported
                );
                let prepared = prepare(&stage, p, world).with_context(|| format!("{name} {p}"))?;
                let visuals = super::binding::visuals(&stage, p, world, &prepared)?;
                bodies.push((name.clone(), p.clone(), prepared, visuals));
            }
        }
    }
    ensure!(
        bodies.len() == 1,
        "body {body:?} resolves to {} deformable bodies; name a unique USD asset node or composed body path",
        bodies.len()
    );
    Ok(bodies.pop().unwrap())
}
