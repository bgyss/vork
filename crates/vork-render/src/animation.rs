//! Immutable glTF tracks; only poses and morph weights are sampled per frame.
use super::*;
#[cfg(test)]
use glam::Quat;
use std::sync::Arc;
mod tracks;
pub(crate) mod style;
use tracks::Combine;
use tracks::{Curve, Interpolation};
pub(crate) use tracks::{blend, fold_material_inputs,ClockNode,MaterialBinding, NodeTracks, Plan, Sample, Samples, BindingPlan, Gain, GainTile, SoundClock, SoundScratch, SoundPlan};
pub(crate) use tracks::Combine as BlendKind;

type BindNodes = Vec<(Option<usize>, vork_scene::Transform, Vec<f32>)>;
type SkinBindings = Vec<Vec<(usize, Mat4)>>;
type ClipFile = (gltf::Document, Vec<gltf::buffer::Data>);
#[derive(Default)]
pub(super) struct SourceCache {
    binds: std::collections::HashMap<String, (Arc<BindNodes>, Arc<SkinBindings>)>,
    clips: std::collections::HashMap<(String, Option<PathBuf>, usize), Arc<Vec<Track>>>,
    files: std::collections::HashMap<PathBuf, Arc<ClipFile>>,
}

#[derive(Clone)]
pub(super) struct Asset {
    fbx: bool,
    layers: Arc<Vec<Layer>>,
    native: Option<(Arc<Plan>, usize)>,
    native_asset: Option<usize>,
    pub active: bool,
    /// Immutable install-time pose for assets without animation.
    bind_pose: Option<Arc<Pose>>,
    nodes: Arc<BindNodes>,
    visibility: Vec<vork_scene::Visibility>,
    skins: Arc<SkinBindings>,
}
/// One clip layer of the scene plan, by plan layer index, and its decoded channels.
struct Layer {
    layer: usize,
    tracks: Arc<Vec<Track>>,
}
struct Track {
    node: usize,
    property: gltf::animation::Property,
    curve: Arc<Curve>,
}
pub(super) struct Pose {
    pub collapsed: Vec<bool>,
    pub worlds: Vec<Mat4>,
    pub weights: Vec<Vec<f32>>,
    pub visibility: Vec<u32>,
}
pub(super) fn rest_weights<'a>(node: &gltf::Node<'a>) -> &'a [f32] {
    node.weights()
        .or_else(|| node.mesh().and_then(|mesh| mesh.weights()))
        .unwrap_or(&[])
}

fn clip_node_indices(doc: &gltf::Document, fbx: bool) -> std::collections::HashMap<std::borrow::Cow<'_, str>, Option<usize>> {
    let mut nodes = std::collections::HashMap::new();
    for node in doc.nodes() {
        if let Some(name) = crate::import::identity::clip_node_name(node.name(), fbx) {
            nodes.entry(name).and_modify(|index| *index = None).or_insert(Some(node.index()));
        }
    }
    nodes
}

impl Asset {
    /// Bind and clip data for one asset node; `clips` are the plan's clip layers
    /// that target it, by layer index. Templates share decoded bindings and tracks.
    pub fn cached(
        doc: &gltf::Document,
        buffers: &[gltf::buffer::Data],
        clips: &[(usize, &vork_scene::Clip)],
        base: &Path,
        source_key: &str,
        cache: &mut SourceCache,
    ) -> Result<Self> {
        let nodes: Arc<BindNodes> = if let Some((nodes, _)) = cache.binds.get(source_key) {
            Arc::clone(nodes)
        } else {
            let mut nodes: Vec<_> = doc
                .nodes()
                .map(|n| {
                    let (translation, rotation, scale) = n.transform().decomposed();
                    (
                        None,
                        vork_scene::Transform {
                            translation,
                            rotation: Some(rotation),
                            scale,
                        },
                        rest_weights(&n).to_vec(),
                    )
                })
                .collect();
            for n in doc.nodes() {
                for c in n.children() {
                    nodes[c.index()].0 = Some(n.index());
                }
            }
            Arc::new(nodes)
        };
        let mut layers = Vec::new();
        for &(index, clip) in clips {
            let external_path = clip.file.as_ref().map(|p| base.join(p));
            let external = external_path
                .as_ref()
                .map(|path| {
                    if let Some(file) = cache.files.get(path) {
                        return Ok(Arc::clone(file));
                    }
                    // Parse an external clip file once, even when its clips/playbacks differ.
                    let gltf = crate::import::open(path)
                        .with_context(|| format!("load clip {}", path.display()))?;
                    let buffers = crate::import::buffers(&gltf.document, path.parent(), gltf.blob)?;
                    let file = Arc::new((gltf.document, buffers));
                    cache.files.insert(path.clone(), Arc::clone(&file));
                    Ok::<_, anyhow::Error>(file)
                })
                .transpose()?;
            let (source_doc, buffers) = external
                .as_deref()
                .map_or((doc, buffers), |(d, b)| (d, b.as_slice()));
            let count = source_doc.animations().len();
            let selected = if let Some(name) = &clip.name {
                ensure!(count > 0, "clip.name {name:?}: asset has no clips");
                let matches = source_doc
                    .animations()
                    .filter(|a| a.name() == Some(name))
                    .count();
                ensure!(
                    matches > 0,
                    "{}",
                    ::vork_scene::v2::diagnostics::unknown(
                        "animation clip",
                        name,
                        source_doc.animations().filter_map(|a| a.name())
                    )
                );
                ensure!(
                    matches == 1,
                    "animation clip name {name:?} is ambiguous ({matches} matches); select clip.index"
                );
                source_doc.animations().find(|a| a.name() == Some(name))
            } else {
                let index = clip.index.unwrap_or(0) as usize;
                ensure!(count > 0, "clip.index {index}: asset has no clips");
                ensure!(
                    index < count,
                    "clip.index {index} does not exist; asset has {count} clips (indices 0..{count})"
                );
                source_doc.animations().nth(index)
            };
            let external_fbx = external_path.as_deref().is_some_and(crate::import::fbx::is_file);
            let clip = selected.expect("clip selection was checked");
            let clip_key = (source_key.to_owned(), external_path, clip.index());
            if let Some(tracks) = cache.clips.get(&clip_key) {
                layers.push(Layer {
                    layer: index,
                    tracks: Arc::clone(tracks),
                });
                continue;
            }
            let names = external.as_ref().map(|_| (
                clip_node_indices(source_doc, external_fbx),
                clip_node_indices(doc, crate::import::fbx::is_file(source_key.as_ref())),
            ));
            let mut tracks = Vec::new();
            for c in clip.channels() {
                let target = if let Some((sources, targets)) = &names {
                    let name = crate::import::identity::clip_node_name(c.target().node().name(), external_fbx)
                        .context("external animation target needs a node name")?;
                    ensure!(sources.get(&name).copied().flatten().is_some(), "ambiguous external animation node {name}");
                    targets.get(&name).copied().flatten().with_context(||
                        format!("external animation target {name} must match exactly one named node")
                    )?
                } else {
                    c.target().node().index()
                };
                let reader = c.reader(|b| Some(&buffers[b.index()]));
                let times: Vec<_> = reader.read_inputs().context("animation inputs")?.collect();
                let property = c.target().property();
                let values: Vec<f32> = match reader.read_outputs().context("animation outputs")? {
                    gltf::animation::util::ReadOutputs::Translations(v) => v.flatten().collect(),
                    gltf::animation::util::ReadOutputs::Rotations(v) => {
                        v.into_f32().flatten().collect()
                    }
                    gltf::animation::util::ReadOutputs::Scales(v) => v.flatten().collect(),
                    gltf::animation::util::ReadOutputs::MorphTargetWeights(v) => {
                        v.into_f32().collect()
                    }
                };
                let interpolation = c.sampler().interpolation();
                ensure!(!times.is_empty(), "empty animation track");
                let width = values.len()
                    / times.len()
                    / if interpolation == gltf::animation::Interpolation::CubicSpline {
                        3
                    } else {
                        1
                    };
                let expected = match property {
                    gltf::animation::Property::Translation | gltf::animation::Property::Scale => 3,
                    gltf::animation::Property::Rotation => 4,
                    gltf::animation::Property::MorphTargetWeights => {
                        let mesh = doc.nodes().nth(target).unwrap().mesh()
                            .context("weights animation requires mesh")?;
                        let expected = mesh.primitives().next()
                            .context("weights animation requires primitive")?.morph_targets().len();
                        ensure!(mesh.primitives().all(|p| p.morph_targets().len() == expected),
                            "animation target mesh primitives have inconsistent morph counts");
                        expected
                    },
                };
                ensure!(
                    width == expected
                        && width > 0
                        && values.len()
                            == width
                                * times.len()
                                * if interpolation == gltf::animation::Interpolation::CubicSpline {
                                    3
                                } else {
                                    1
                                },
                    "animation output shape mismatch"
                );
                ensure!(
                    times.iter().all(|t| t.is_finite() && *t >= 0.)
                        && times.windows(2).all(|t| t[0] < t[1])
                        && values.iter().all(|v| v.is_finite()),
                    "invalid animation keys"
                );
                tracks.push(Track {
                    node: target,
                    property,
                    curve: Arc::new(Curve {
                        times: times.into(),
                        values: values.into(),
                        width,
                        rotation: property == gltf::animation::Property::Rotation,
                        euler: false,
                        interpolation: match interpolation {
                            gltf::animation::Interpolation::Step => Interpolation::Step,
                            gltf::animation::Interpolation::Linear => Interpolation::Linear,
                            gltf::animation::Interpolation::CubicSpline => Interpolation::Cubic,
                        },
                    }),
                });
            }
            let tracks = Arc::new(tracks);
            cache.clips.insert(clip_key, Arc::clone(&tracks));
            layers.push(Layer {
                layer: index,
                tracks,
            });
        }
        let skins: Arc<SkinBindings> = if let Some((_, skins)) = cache.binds.get(source_key) {
            Arc::clone(skins)
        } else {
            Arc::new(
                doc.skins()
                    .map(|s| {
                        let inverse: Vec<_> = s
                            .reader(|b| Some(&buffers[b.index()]))
                            .read_inverse_bind_matrices()
                            .map(|v| v.map(|m| Mat4::from_cols_array_2d(&m)).collect())
                            .unwrap_or_else(|| vec![Mat4::IDENTITY; s.joints().len()]);
                        s.joints()
                            .zip(inverse)
                            .map(|(j, m)| (j.index(), m))
                            .collect()
                    })
                    .collect(),
            )
        };
        cache
            .binds
            .entry(source_key.to_owned())
            .or_insert_with(|| (Arc::clone(&nodes), Arc::clone(&skins)));
        let mut asset = Self {
            fbx: crate::import::fbx::is_file(source_key.as_ref()),
            layers: Arc::new(layers),
            native: None,
            native_asset: None,
            active: false,
            bind_pose: None,
            visibility: vec![Default::default(); nodes.len()],
            nodes,
            skins,
        };
        asset.bind_pose = Some(Arc::new(asset.evaluate_sampled(None, None)));
        Ok(asset)
    }
    /// Registers this asset in the one scene plan; freeze/attach it after all imports.
    pub fn register_native(
        mut self,
        plan: &mut Plan,
        doc: &gltf::Document,
        root: &str,
        asset: usize,
        overrides: &vork_scene::Table<vork_scene::AssetNodeOverrides>,
    ) -> Result<Self> {
        self.visibility = doc.nodes().map(|node| crate::buffers::imported_override(overrides, node.index(), node.name().unwrap_or(""))
            .and_then(|value| value.visibility.clone()).unwrap_or_default()).collect();
        self.bind_pose = Some(Arc::new(self.evaluate_sampled(None, None)));
        let mut active = plan.bind_asset(doc, root, asset, self.fbx)?;
        for imported in self.layers.iter() {
            for track in imported.tracks.iter() {
                plan.add_clip_curve(
                    imported.layer,
                    Arc::clone(&track.curve),
                    tracks::AssetTarget {
                        asset,
                        node: track.node,
                        property: track.property,
                        component: None,
                    },
                );
                active = true;
            }
        }
        if active {
            self.native_asset = Some(asset);
        }
        Ok(self)
    }
    pub fn attach_plan(&mut self, plan: Arc<Plan>) {
        if let Some(asset) = self.native_asset {
            self.native = Some((plan, asset));
        }
    }
    pub fn animated(&self) -> bool {
        self.native_asset.is_some() || !self.layers.is_empty()
    }
    #[cfg(test)]
    pub fn pose(&self, time: f32) -> Arc<Pose> {
        if let Some((plan, _)) = &self.native {
            let mut samples = plan.samples();
            plan.sample_into(time, &mut samples);
            self.pose_sampled(&samples)
        } else {
            Arc::new(self.evaluate_sampled(None, None))
        }
    }
    pub fn pose_sampled(&self, samples: &Samples) -> Arc<Pose> {
        if !self.animated() {
            return Arc::clone(self.bind_pose.as_ref().expect("installed bind pose"));
        }
        Arc::new(self.evaluate_sampled(Some(samples), self.native.as_ref().map(|(plan, _)| plan.as_ref())))
    }
    pub(crate) fn pose_with_plan(&self, samples: &Samples, plan: &Plan) -> Arc<Pose> {
        if !self.animated() { return Arc::clone(self.bind_pose.as_ref().expect("installed bind pose")); }
        Arc::new(self.evaluate_sampled(Some(samples), Some(plan)))
    }
    pub(crate) fn local_transforms_with_plan(&self, samples: &Samples, plan: &Plan) -> Vec<vork_scene::Transform> {
        self.sample_local_inputs(Some(samples), Some(plan)).0
    }
    fn sample_local_inputs(&self, sampled: Option<&Samples>, plan: Option<&Plan>)
        -> (Vec<vork_scene::Transform>, Vec<Vec<f32>>, Vec<vork_scene::Visibility>) {
        let mut transforms: Vec<_> = self.nodes.iter().map(|n| n.1.clone()).collect();
        let mut weights: Vec<_> = self.nodes.iter().map(|n| n.2.clone()).collect();
        let mut visibility = self.visibility.clone();
        if let Some((plan, asset)) = plan.zip(self.native_asset) {
            let mut apply =
                |target: tracks::AssetTarget, sample: &tracks::Sample, weight, additive| {
                    let tracks::Sample::Numeric(sample) = sample else {
                        return;
                    };
                    use gltf::animation::Property;
                    let node = target.node;
                    match target.property {
                        Property::Translation => tracks::blend(
                            &mut transforms[node].translation,
                            sample,
                            weight,
                            additive,
                            Combine::Add,
                        ),
                        Property::Scale => tracks::blend(
                            &mut transforms[node].scale,
                            sample,
                            weight,
                            additive,
                            Combine::Multiply,
                        ),
                        Property::Rotation => tracks::blend(
                            transforms[node].rotation_mut(),
                            sample,
                            weight,
                            additive,
                            Combine::Rotation,
                        ),
                        Property::MorphTargetWeights => {
                            if let Some(component) = target.component {
                                let length = weights[node].len().max(component + 1);
                                weights[node].resize(length, 0.);
                                tracks::blend(
                                    &mut weights[node][component..component + 1],
                                    sample,
                                    weight,
                                    additive,
                                    Combine::Add,
                                );
                            } else {
                                weights[node].resize(sample.len(), 0.);
                                tracks::blend(
                                    &mut weights[node],
                                    sample,
                                    weight,
                                    additive,
                                    Combine::Add,
                                );
                            }
                        }
                    }
                };
            if let Some(samples) = sampled {
                plan.apply_asset(asset, samples, &mut apply);
                plan.apply_asset_visibility(asset, samples, &mut visibility);
            }
        }
        (transforms, weights, visibility)
    }
    fn evaluate_sampled(&self, sampled: Option<&Samples>, plan: Option<&Plan>) -> Pose {
        let (transforms, weights, visibility) = self.sample_local_inputs(sampled, plan);
        let mut worlds = vec![Mat4::IDENTITY; self.nodes.len()];
        let mut masks = vec![constants::RAY_VISIBILITY_ALL; self.nodes.len()];
        let mut collapsed = vec![false; self.nodes.len()];
        let mut visited = vec![false; self.nodes.len()];
        let mut pending = Vec::new();
        // The document has already been checked for cycles. Walk up to a
        // computed ancestor, then evaluate the pending nodes parent-first.
        for index in 0..self.nodes.len() {
            let mut next = Some(index);
            while let Some(node) = next.filter(|&node| !visited[node]) {
                pending.push(node);
                next = self.nodes[node].0;
            }
            while let Some(node) = pending.pop() {
                let parent = self.nodes[node].0;
                worlds[node] =
                    parent.map_or(Mat4::IDENTITY, |p| worlds[p]) * transforms[node].matrix();
                masks[node] = parent.map_or(constants::RAY_VISIBILITY_ALL, |p| masks[p])
                    & crate::lights::object_visibility_mask(&visibility[node]);
                collapsed[node] =
                    transforms[node].scale.contains(&0.) || parent.is_some_and(|p| collapsed[p]);
                visited[node] = true;
            }
        }
        Pose {
            worlds,
            weights,
            visibility: masks,
            collapsed,
        }
    }

    pub fn rest_pose(&self) -> &Pose {
        self.bind_pose.as_deref().expect("installed bind pose")
    }

    pub fn matrices(&self, pose: &Pose, node: usize, skin: Option<usize>) -> Vec<Mat4> {
        skin.map_or_else(
            || vec![pose.worlds[node]],
            |s| {
                self.skins[s]
                    .iter()
                    .map(|(j, b)| pose.worlds[*j] * *b)
                    .collect()
            },
        )
    }
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
#[allow(non_snake_case)]
pub(super) struct Influence {
    pub JOINTS_0: [u32; 4],
    pub WEIGHTS_0: [f32; 4],
}
#[derive(Clone)]
pub(super) struct Deform {
    pub cpu: Option<Arc<crate::subdivision::CpuDeform>>,
    pub native: Option<Arc<crate::geometry::NativeDeform>>,
    pub job: usize,
    pub leader: usize,
    pub asset: Option<usize>,
    pub node: usize,
    pub skin: Option<usize>,
    // Per joint: rest-position interval followed by each morph-position interval.
    pub bounds: Arc<Vec<Vec<(Vec3, Vec3)>>>,
    pub source: wgpu::Buffer,
    pub influences: wgpu::Buffer,
    pub morphs: wgpu::Buffer,
    pub count: u32,
    pub targets: usize,
    pub joints: usize,
}
#[derive(Clone)]
pub(super) struct FrameDeform {
    pub leader: usize,
    pub chained: Option<crate::passes::deform::Chained>,
    /// Current pose, in the pool ray hits read (hit.slang).
    pub output: crate::geometry::VertexStream,
    /// A zero-length stream has no reader in the installed graph.
    pub previous_output: crate::geometry::VertexStream,
    pub params: wgpu::Buffer,
    pub previous_params: wgpu::Buffer,
    pub bind: wgpu::BindGroup,
}

impl FrameDeform {
    pub(crate) fn pose_rows(&self) -> u32 {
        if self.previous_output.size == 0 { 1 } else { 3 }
    }
}

/// An installed asset named "actor" with the scene's clip layers and tracks.
#[cfg(test)]
pub(crate) fn actor(
    doc: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    scene: serde_json::Value,
    cache: &mut SourceCache,
) -> Result<(Asset, Arc<Plan>)> {
    actor_with_source(doc, buffers, scene, cache, "fixture.gltf")
}

#[cfg(test)]
fn actor_with_source(
    doc: &gltf::Document,
    buffers: &[gltf::buffer::Data],
    scene: serde_json::Value,
    cache: &mut SourceCache,
    source_key: &str,
) -> Result<(Asset, Arc<Plan>)> {
    let mut scene = scene;
    scene["version"] = 2.into();
    scene["nodes"] = serde_json::json!([{"type":"asset","name":"actor","file":"fixture.gltf"}]);
    let input: ::vork_scene::v2::Scene = serde_json::from_value(scene)?;
    let mut plan = Plan::compile(&input, Path::new("."))?;
    let clips: Vec<_> = input
        .animation
        .iter()
        .enumerate()
        .filter_map(|(index, layer)| layer.clip.as_ref().map(|clip| (index, clip)))
        .collect();
    let mut asset = Asset::cached(doc, buffers, &clips, Path::new("."), source_key, cache)?
        .register_native(&mut plan, doc, "actor", 0, &Default::default())?;
    plan.finish_asset_bindings()?;
    let plan = Arc::new(plan);
    asset.attach_plan(Arc::clone(&plan));
    Ok((asset, plan))
}

#[cfg(test)]
mod sharing_tests {
    use super::*;
    #[test]
    fn external_clips_bind_all_named_nodes_and_validate_morph_widths() -> Result<()> {
        let original: serde_json::Value = serde_json::from_str(include_str!("../tests/goldens/skinned-box.gltf"))?;
        for morph in [false, true] {
            let mut source = original.clone();
            source["nodes"][1]["name"] = "RootMotion".into();
            if morph {
                source["nodes"][1]["mesh"] = 0.into();
                let position = source["meshes"][0]["primitives"][0]["attributes"]["POSITION"].clone();
                source["meshes"][0]["primitives"][0]["targets"] = serde_json::json!([
                    {"POSITION":position},{"POSITION":position},{"POSITION":position}]);
                source["animations"][0]["channels"][0]["target"]["path"] = "weights".into();
                source["accessors"][6]["type"] = "SCALAR".into();
                source["accessors"][6]["count"] = 6.into();
            }
            let (external_doc, external_buffers, _) = gltf::import_slice(serde_json::to_vec(&source)?)?;
            let mut target = source.clone();
            target.as_object_mut().unwrap().remove("skins");
            target["nodes"][0].as_object_mut().unwrap().remove("skin");
            target["nodes"].as_array_mut().unwrap().insert(0, serde_json::json!({"name":"padding"}));
            target["animations"][0]["channels"][0]["target"]["node"] = 2.into();
            let (doc, buffers, _) = gltf::import_slice(serde_json::to_vec(&target)?)?;
            let mut cache = SourceCache::default();
            cache.files.insert(Path::new(".").join("external.gltf"), Arc::new((external_doc, external_buffers)));
            let (embedded, _) = actor(&doc, &buffers, serde_json::json!({"animation":[{"clip":{"target":"actor"}}]}), &mut cache)?;
            let external_scene = serde_json::json!({"animation":[{"clip":{"target":"actor","file":"external.gltf"}}]});
            let (external, _) = actor(&doc, &buffers, external_scene.clone(), &mut cache)?;
            for time in [0., 0.5, 1., 0.] {
                assert_eq!(embedded.pose(time).worlds, external.pose(time).worlds);
                assert_eq!(embedded.pose(time).weights, external.pose(time).weights);
            }
            // A separate target document must not reuse bindings for another asset.
            for missing in [false, true] {
                let mut invalid = target.clone();
                invalid["nodes"][if missing {2} else {0}]["name"] = if missing {"other"} else {"RootMotion"}.into();
                let (invalid, buffers, _) = gltf::import_slice(serde_json::to_vec(&invalid)?)?;
                cache.clips.clear(); cache.binds.clear();
                let error = actor(&invalid, &buffers, external_scene.clone(), &mut cache).err().context("ambiguous or missing target accepted")?;
                assert!(format!("{error:#}").contains("exactly one named node"));
            }
            if morph {
                target["meshes"][0]["primitives"][0]["targets"].as_array_mut().unwrap().pop();
                target["animations"] = serde_json::json!([]);
                let (invalid, buffers, _) = gltf::import_slice(serde_json::to_vec(&target)?)?;
                cache.clips.clear(); cache.binds.clear();
                let error = actor(&invalid, &buffers, external_scene, &mut cache).err().context("mismatched morph width accepted")?;
                assert!(format!("{error:#}").contains("animation output shape mismatch"));
            }
        }
        Ok(())
    }
    #[test]
    fn external_fbx_clip_binds_an_escaped_name_under_a_different_parent() -> Result<()> {
        let mut fixture: serde_json::Value = serde_json::from_str(include_str!("../tests/goldens/skinned-box.gltf"))?;
        fixture["nodes"][1]["name"] = "/Walk/Foot%2FL".into();
        let (source, source_buffers, _) = gltf::import_slice(serde_json::to_vec(&fixture)?)?;
        fixture["nodes"][1]["name"] = "Foot/L".into();
        let (target, buffers, _) = gltf::import_slice(serde_json::to_vec(&fixture)?)?;
        let mut cache = SourceCache::default();
        cache.files.insert(Path::new(".").join("walk.fbx"), Arc::new((source, source_buffers)));
        let (external, _) = actor(&target, &buffers, serde_json::json!({"animation":[{"clip":{"target":"actor","file":"walk.fbx"}}]}), &mut cache)?;
        let (embedded, _) = actor(&target, &buffers, serde_json::json!({"animation":[{"clip":{"target":"actor"}}]}), &mut cache)?;
        assert!(external.pose(0.5).worlds[1].abs_diff_eq(embedded.pose(0.5).worlds[1], 1e-5));
        Ok(())
    }

    #[test]
    fn imported_visible_keys_gate_subtrees_and_restore_static_refinements() -> Result<()> {
        let doc = gltf::Gltf::from_slice(br#"{"asset":{"version":"2.0"},"nodes":[{"name":"parent","children":[1]},{"name":"child"},{"name":"sibling"}]}"#)?;
        let mut scene: vork_scene::Scene = serde_json::from_value(serde_json::json!({"version":2,
            "nodes":[{"type":"asset","name":"actor","file":"fixture.gltf","nodes":{"parent":{"visible":false},"child":{"visible_glossy":false}}}],
            "animation":[{"tracks":[{"path":["nodes","actor","nodes","parent","visible"],"keys":[[0,false],[1,true]]}]}]
        }))?;
        let mut plan = Plan::compile(&scene, Path::new("."))?;
        let vork_scene::NodeKind::Asset {nodes:overrides,..} = &scene.nodes[0].kind else {unreachable!()};
        let mut asset = Asset::cached(&doc.document,&[],&[],Path::new("."),"visible",&mut SourceCache::default())?
            .register_native(&mut plan,&doc.document,"actor",0,overrides)?;
        plan.finish_asset_bindings()?;
        // Installation samples imported poses before final program-word binding
        // freezes and attaches the plan.
        let mut samples = plan.samples();
        plan.sample_into(1., &mut samples);
        assert_eq!(asset.pose_with_plan(&samples, &plan).visibility[0], constants::RAY_VISIBILITY_ALL);
        plan.sample_into(0., &mut samples);
        assert_eq!(asset.pose_with_plan(&samples, &plan).visibility[0], 0);
        asset.attach_plan(Arc::new(plan));
        for (time,shown) in [(0.,false),(0.99,false),(1.,true),(0.5,false)] {
            let pose = asset.pose(time);
            assert_eq!(pose.visibility[0], if shown {constants::RAY_VISIBILITY_ALL} else {0});
            assert_eq!(pose.visibility[1], if shown {constants::RAY_VISIBILITY_ALL & !constants::RAY_SPECULAR} else {0});
            assert_eq!(pose.visibility[2],constants::RAY_VISIBILITY_ALL);
        }
        // Index selectors use the same binding as names.
        scene.animation[0].tracks.as_mut().unwrap()[0].path[3] = "#0".into();
        let mut plan = Plan::compile(&scene,Path::new("."))?;
        assert!(plan.bind_asset(&doc.document,"actor",0,false)?);
        Ok(())
    }
    #[test]
    fn static_pose_is_shared_across_sample_times_and_instance_offsets() -> Result<()> {
        let doc = gltf::Gltf::from_slice(
            br#"{"asset":{"version":"2.0"},"nodes":[{"translation":[1,2,3]}]}"#,
        )?;
        let (asset, plan) = actor(
            &doc.document,
            &[],
            serde_json::json!({}),
            &mut SourceCache::default(),
        )?;
        let samples = plan.samples();
        assert!(!asset.animated());
        let a = asset.pose_sampled(&samples);
        let b = asset.pose_sampled(&samples);
        let c = asset.pose_sampled(&samples);
        assert!(Arc::ptr_eq(&a, &b) && Arc::ptr_eq(&a, &c));
        assert_eq!(a.worlds[0].w_axis.truncate(), Vec3::new(1., 2., 3.));
        Ok(())
    }
    #[test]
    fn playback_variants_share_bindings_and_tracks_but_not_poses() -> Result<()> {
        let (doc, buffers, _) =
            gltf::import_slice(include_bytes!("../tests/goldens/skinned-box.gltf"))?;
        let mut cache = SourceCache::default();
        let (a, _) = actor(
            &doc,
            &buffers,
            serde_json::json!({"animation":[{"clip":{"target":"actor"}}]}),
            &mut cache,
        )?;
        let (b, _) = actor(
            &doc,
            &buffers,
            serde_json::json!({"animation":[{"clip":{"target":"actor"},"speed":2}]}),
            &mut cache,
        )?;
        assert!(Arc::ptr_eq(&a.nodes, &b.nodes));
        assert!(Arc::ptr_eq(&a.skins, &b.skins));
        assert!(Arc::ptr_eq(&a.layers[0].tracks, &b.layers[0].tracks));
        assert_ne!(a.pose(0.25).worlds, b.pose(0.25).worlds);
        Ok(())
    }
}

#[cfg(test)]
mod native_tests {
    use super::*;
    #[test]
    fn authored_joint_track_uses_weighted_layers_without_joint_target_nodes() -> Result<()> {
        let (doc, buffers, _) =
            gltf::import_slice(include_bytes!("../tests/goldens/skinned-box.gltf"))?;
        let joint = doc.skins().next().unwrap().joints().next().unwrap();
        let name = joint.name().context("fixture joint needs name")?;
        let (actor, _) = actor(
            &doc,
            &buffers,
            serde_json::json!({"animation":[
                {"tracks":[{"path":["nodes","actor","nodes",name,"translation"],"keys":[[0,[0,0,0]],[2,[0,4,0]]]}],"weight":0.5},
                {"tracks":[{"path":["nodes","actor","nodes",name,"translation"],"keys":[[0,[0,0,0]],[2,[0,2,0]]]}],"blend":"combine"}
            ]}),
            &mut SourceCache::default(),
        )?;
        assert!(actor.animated());
        let local = actor.pose(1.).worlds[joint.index()].w_axis.y;
        assert!(
            (local - 2.).abs() < 1e-6,
            "joint should replace half then add: {local}"
        );
        Ok(())
    }
}

#[cfg(test)]
mod unified_pose_tests {
    use super::*;
    #[test]
    fn named_morph_at_nonzero_index_without_default_weights() -> Result<()> {
        let mut source: serde_json::Value =
            serde_json::from_str(include_str!("../tests/goldens/skinned-box.gltf"))?;
        source["nodes"][0]["name"] = "Face".into();
        source["meshes"][0]["extras"] = serde_json::json!({"targetNames":["blink","smile"]});
        let position = source["meshes"][0]["primitives"][0]["attributes"]["POSITION"].clone();
        source["meshes"][0]["primitives"][0]["targets"] =
            serde_json::json!([{"POSITION":position},{"POSITION":position}]);
        let (doc, buffers, _) = gltf::import_slice(serde_json::to_vec(&source)?)?;
        let (actor, plan) = actor(
            &doc,
            &buffers,
            serde_json::json!({"animation":[{"tracks":[{"path":["nodes","actor","nodes","Face","morph_weights","smile"],"keys":[[0,0],[1,1]]}]}]}),
            &mut SourceCache::default(),
        )?;
        let mut sampled = plan.samples();
        plan.sample_into(0.75, &mut sampled);
        assert_eq!(actor.pose_sampled(&sampled).weights[0], [0., 0.75]);
        Ok(())
    }
    #[test]
    fn clip_weight_and_additive_authored_pose_use_the_same_layer_order() -> Result<()> {
        let (doc, buffers, _) =
            gltf::import_slice(include_bytes!("../tests/goldens/skinned-box.gltf"))?;
        let (clip_only, _) = actor(
            &doc,
            &buffers,
            serde_json::json!({"animation":[{"clip":{"target":"actor"}}]}),
            &mut SourceCache::default(),
        )?;
        let reference = clip_only.pose(0.5).worlds[1].w_axis.truncate() * 0.5 + Vec3::Y * 0.5;
        let (actor, plan) = actor(
            &doc,
            &buffers,
            serde_json::json!({"animation":[
                {"tracks":[{"path":["animation","walk","weight"],"keys":[[0,0],[1,1]]}]},
                {"name":"walk","clip":{"target":"actor","index":0}},
                {"blend":"combine","weight":0.5,"tracks":[{"path":["nodes","actor","nodes","joint","translation"],"keys":[[0,[0,1,0]]]},{"path":["nodes","actor","nodes","joint","rotation"],"keys":[[0,Quat::from_rotation_y(0.8).to_array()]]}]}
            ]}),
            &mut SourceCache::default(),
        )?;
        let mut sampled = plan.samples();
        plan.sample_into(0.5, &mut sampled);
        let pose = actor.pose_sampled(&sampled);
        assert!((pose.worlds[1].w_axis.truncate() - reference).length() < 1e-6);
        let (_, rotation, _) = pose.worlds[1].to_scale_rotation_translation();
        assert!(rotation.dot(Quat::from_rotation_y(0.4)).abs() > 0.99999);
        Ok(())
    }
}

#[cfg(test)]
mod clip_layer_binding_tests {
    use super::*;
    #[test]
    fn two_clips_keep_their_layer_indices_and_reject_later_bad_joint_shape() -> Result<()> {
        let mut source: serde_json::Value =
            serde_json::from_str(include_str!("../tests/goldens/skinned-box.gltf"))?;
        source["animations"][0]["name"] = "Walk".into();
        let mut second = source["animations"][0].clone();
        second["name"] = "Idle".into();
        source["animations"].as_array_mut().unwrap().push(second);
        let (doc, buffers, _) = gltf::import_slice(serde_json::to_vec(&source)?)?;
        let (actor_pose, _) = actor(
            &doc,
            &buffers,
            serde_json::json!({"animation":[
                {"tracks":[{"path":["animation","idle","weight"],"keys":[[0,0],[1,1]]}]},
                {"name":"walk","clip":{"target":"actor","name":"Walk"}},
                {"name":"idle","clip":{"target":"actor","name":"Idle"},"speed":0,"weight":0}
            ]}),
            &mut SourceCache::default(),
        )?;
        let start = actor_pose.pose(0.);
        let midpoint = actor_pose.pose(0.5);
        let end = actor_pose.pose(1.);
        assert_eq!(
            end.worlds, start.worlds,
            "the second clip's lower-layer keyed weight must reach one"
        );
        assert_ne!(
            midpoint.worlds, start.worlds,
            "clip layers must not collapse to the rest pose"
        );
        let joint = doc.skins().next().unwrap().joints().next().unwrap();
        let name = joint.name().unwrap();
        assert!(
            actor(
                &doc,
                &buffers,
                serde_json::json!({"animation":[
                    {"tracks":[{"path":["nodes","actor","nodes",name,"translation"],"keys":[[0,[0,0,0]]]}]},
                    {"tracks":[{"path":["nodes","actor","nodes",name,"translation"],"keys":[[0,[0,0]]]}]}
                ]}),
                &mut SourceCache::default(),
            )
            .is_err()
        );
        Ok(())
    }
}

#[cfg(test)]
mod fbx_file_gate {
    use super::*;
    use glam::Vec3;

    // Compare the actual weighted mesh positions. Exporters may split UV seams
    // differently, so vertex indices do not correspond between the two files.
    fn skinned_points(
        doc: &gltf::Document,
        buffers: &[gltf::buffer::Data],
        asset: &Asset,
        pose: &Pose,
    ) -> Vec<Vec3> {
        let mut points = Vec::new();
        for node in doc.nodes().filter(|n| n.skin().is_some()) {
            let matrices = asset.matrices(pose, node.index(), node.skin().map(|s| s.index()));
            for primitive in node.mesh().unwrap().primitives() {
                let reader = primitive.reader(|b| Some(&buffers[b.index()]));
                let positions: Vec<_> = reader.read_positions().unwrap().map(Vec3::from).collect();
                let mut skinned = vec![Vec3::ZERO; positions.len()];
                for set in 0.. {
                    let Some(joints) = reader.read_joints(set) else { break; };
                    let weights = reader.read_weights(set).unwrap().into_f32();
                    for (vertex, (joints, weights)) in joints.into_u16().zip(weights).enumerate() {
                        for (j, w) in joints.into_iter().zip(weights) {
                            skinned[vertex] += matrices[j as usize].transform_point3(positions[vertex]) * w;
                        }
                    }
                }
                points.extend(skinned);
            }
        }
        points
    }

    #[test]
    fn skin_comparison_includes_the_fifth_influence() -> Result<()> {
        let mut bytes = Vec::new();
        let mut views = Vec::new();
        let mut accessors = Vec::new();
        let mut attribute = |data: &[u8], kind, component| {
            let offset = bytes.len();
            bytes.extend_from_slice(data);
            views.push(serde_json::json!({"buffer":0,"byteOffset":offset,"byteLength":data.len()}));
            accessors.push(serde_json::json!({"bufferView":views.len()-1,"count":1,"type":kind,"componentType":component}));
        };
        attribute(&[0; 12], "VEC3", 5126);
        attribute(&[0,1,2,3], "VEC4", 5121);
        attribute(bytemuck::cast_slice(&[0.2_f32; 4]), "VEC4", 5126);
        attribute(&[4,0,0,0], "VEC4", 5121);
        attribute(bytemuck::cast_slice(&[0.2_f32,0.,0.,0.]), "VEC4", 5126);
        accessors[0]["min"] = serde_json::json!([0,0,0]);
        accessors[0]["max"] = serde_json::json!([0,0,0]);
        let doc = gltf::Document::from_json(serde_json::from_value(serde_json::json!({
            "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0,1,2,3,4,5]}],
            "nodes":[{"skin":0,"mesh":0},{},{},{},{},{"translation":[5,0,0]}],
            "skins":[{"joints":[1,2,3,4,5]}],
            "meshes":[{"primitives":[{"mode":0,"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2,"JOINTS_1":3,"WEIGHTS_1":4}}]}],
            "accessors":accessors,"bufferViews":views,"buffers":[{"byteLength":bytes.len()}]
        }))?)?;
        let buffers = [gltf::buffer::Data(bytes)];
        let (asset, _) = actor(&doc, &buffers, serde_json::json!({}), &mut Default::default())?;
        let points = skinned_points(&doc, &buffers, &asset, asset.rest_pose());
        assert_eq!(points.len(), 1);
        assert!(points[0].abs_diff_eq(Vec3::X, 1e-6));
        Ok(())
    }

    // libtest reports the default skip through #[ignore]. An explicitly
    // requested gate must fail if it cannot perform the comparison.
    fn fixture_dir(variable: &str, required: &[&str]) -> Result<PathBuf> {
        let root = std::env::var_os(variable).map(PathBuf::from)
            .with_context(|| format!("SKIPPED external FBX comparison: {variable} is unset"))?;
        for name in required {
            let path = root.join(name);
            ensure!(path.is_file(), "SKIPPED external FBX comparison: fixture {} is missing", path.display());
        }
        Ok(root)
    }

    // Pass the directory containing both CC0 mannequins and walk.{fbx,glb}.
    #[test]
    #[ignore = "requires VORK_KINEMIQ_DIR with the KinemIQ v1.0 mannequin and walk fixtures"]
    fn kinemiq_walk_and_seek() -> Result<()> {
        let root = fixture_dir("VORK_KINEMIQ_DIR", &["KinemIQ_Mannequin.fbx", "KinemIQ_Mannequin.glb", "walk.fbx", "walk.glb"])?;
        let mut actors = Vec::new();
        let mut surfaces = Vec::new();
        for ext in ["fbx", "glb"] {
            let path = root.join(format!("KinemIQ_Mannequin.{ext}"));
            let source = crate::import::open(&path)?;
            let buffers = crate::import::buffers(&source.document, path.parent(), source.blob)?;
            let scene = serde_json::json!({"animation":[{"clip":{"target":"actor","file":root.join(format!("walk.{ext}")),"name":"Walk_forwards"}}]});
            let (asset, _) = actor_with_source(
                &source.document,
                &buffers,
                scene,
                &mut SourceCache::default(),
                path.to_str().unwrap(),
            )?;
            let joints: std::collections::BTreeMap<_, _> = source
                .document
                .nodes()
                .filter_map(|n| Some((n.name()?.rsplit('/').next()?.to_owned(), n.index())))
                .collect();
            assert_eq!(
                source
                    .document
                    .nodes()
                    .filter(|n| n.skin().is_some())
                    .count(),
                3
            );
            surfaces.push([
                skinned_points(&source.document, &buffers, &asset, asset.rest_pose()),
                skinned_points(&source.document, &buffers, &asset, &asset.pose(0.65)),
            ]);
            actors.push((asset, joints));
        }
        for (pose, label) in ["bind", "walk 0.65s"].iter().enumerate() {
            let mut maximum = 0.0_f32;
            for (from, to) in [
                (&surfaces[0][pose], &surfaces[1][pose]),
                (&surfaces[1][pose], &surfaces[0][pose]),
            ] {
                assert!(!from.is_empty() && !to.is_empty());
                for p in from.iter().step_by(97) {
                    let nearest = to
                        .iter()
                        .map(|q| p.distance_squared(*q))
                        .fold(f32::INFINITY, f32::min);
                    maximum = maximum.max(nearest.sqrt());
                }
            }
            eprintln!("{label} sampled skin surface maximum distance {maximum} m");
            assert!(maximum < 0.001, "{label}: {maximum} m");
        }
        let mut worst = 0.0_f32;
        for time in [0., 0.2, 0.65, 1., 1.3, 0.37] {
            let poses = [actors[0].0.pose(time), actors[1].0.pose(time)];
            let mut matched = 0;
            for (name, &a) in &actors[0].1 {
                if let Some(&b) = actors[1].1.get(name) {
                    if ["Armature", "Scene", "SuperHero_Male", "Eyes", "Eyebrows"]
                        .contains(&name.as_str())
                    {
                        continue;
                    }
                    let error = poses[0].worlds[a]
                        .transform_point3(Vec3::ZERO)
                        .distance(poses[1].worlds[b].transform_point3(Vec3::ZERO));
                    worst = worst.max(error);
                    matched += 1;
                }
            }
            eprintln!(
                "walk {time}s matched {matched} joints, cumulative maximum distance {worst} m"
            );
            assert_eq!(matched, 66);
        }
        let asset = &actors[0].0;
        let direct = asset.pose(0.37);
        let plan = &asset.native.as_ref().unwrap().0;
        let mut samples = plan.samples();
        for i in 0..=37 {
            plan.sample_into(i as f32 / 100., &mut samples);
        }
        let played = asset.pose_sampled(&samples);
        assert!(
            direct
                .worlds
                .iter()
                .zip(&played.worlds)
                .all(|(a, b)| a.abs_diff_eq(*b, 1e-5))
        );
        assert!(worst < 0.001, "{worst} m");
        Ok(())
    }
    #[test]
    #[ignore = "requires VORK_UFBX_DATA with the Maya DQ weights fixture"]
    fn dual_quaternion_animates_with_linear_weights() -> Result<()> {
        let root = fixture_dir("VORK_UFBX_DATA", &["maya_dq_weights_7500_ascii.fbx"])?;
        let fixture = std::fs::read_to_string(root.join("maya_dq_weights_7500_ascii.fbx"))?;
        // Exercise both Maya skin modes on the same authored joints and motion.
        assert!(fixture.contains("SkinningType: \"Blend\""));
        for mode in ["Blend", "DualQuaternion"] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("character.fbx");
            std::fs::write(
                &path,
                fixture.replace(
                    "SkinningType: \"Blend\"",
                    &format!("SkinningType: \"{mode}\""),
                ),
            )?;
            let source = crate::import::open(&path)?;
            let buffers = crate::import::buffers(&source.document, path.parent(), source.blob)?;
            let (asset, _) = actor(
                &source.document,
                &buffers,
                serde_json::json!({"animation":[{"clip":{"target":"actor","name":"Take 001"}}]}),
                &mut SourceCache::default(),
            )?;
            let points = |frame: f32| {
                skinned_points(
                    &source.document,
                    &buffers,
                    &asset,
                    &asset.pose(frame / 24.0),
                )
            };
            let start = points(10.0);
            let end = points(18.0);
            assert!(!start.is_empty());
            // Changing a distance between vertices proves non-rigid deformation.
            let delta = start
                .iter()
                .zip(&end)
                .map(|(a, b)| (a.distance(start[0]) - b.distance(end[0])).abs())
                .fold(0.0_f32, f32::max);
            eprintln!("{mode} maximum change in vertex distance: {delta} m");
            assert!(delta > 1e-4);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires VORK_UFBX_DATA with the Maya FBX and OBJ morph fixtures"]
    fn progressive_morph_matches_source_poses() -> Result<()> {
        let root = fixture_dir("VORK_UFBX_DATA", &["maya_blend_inbetween_7500_ascii.fbx", "maya_blend_inbetween_1.obj", "maya_blend_inbetween_30.obj", "maya_blend_inbetween_60.obj", "maya_blend_inbetween_65.obj", "maya_blend_inbetween_71.obj", "maya_blend_inbetween_80.obj", "maya_blend_inbetween_89.obj", "maya_blend_inbetween_120.obj"])?;
        let path = root.join("maya_blend_inbetween_7500_ascii.fbx");
        let source = crate::import::open(&path)?;
        let buffers = crate::import::buffers(&source.document, path.parent(), source.blob)?;
        let (actor, _) = actor(
            &source.document,
            &buffers,
            serde_json::json!({"animation":[{"clip":{"target":"actor","name":"Take 001"}}]}),
            &mut SourceCache::default(),
        )?;
        let node = source
            .document
            .nodes()
            .find(|n| n.mesh().is_some())
            .unwrap();
        for frame in [1, 30, 60, 65, 71, 80, 89, 120] {
            let pose = actor.pose((frame - 1) as f32 / 24.);
            let file =
                std::fs::read_to_string(root.join(format!("maya_blend_inbetween_{frame}.obj")))?;
            let expected: Vec<_> = file
                .lines()
                .filter_map(|l| l.strip_prefix("v "))
                .map(|l| {
                    let xyz: Vec<f32> = l.split_whitespace().map(|n| n.parse().unwrap()).collect();
                    Vec3::new(xyz[0], xyz[1], xyz[2]) * 0.01
                })
                .collect();
            let mut actual = Vec::new();
            for primitive in node.mesh().unwrap().primitives() {
                let reader = primitive.reader(|b| Some(&buffers[b.index()]));
                let mut positions: Vec<_> =
                    reader.read_positions().unwrap().map(Vec3::from).collect();
                for ((delta, _, _), &w) in
                    reader.read_morph_targets().zip(&pose.weights[node.index()])
                {
                    for (p, d) in positions.iter_mut().zip(delta.unwrap()) {
                        *p += w * Vec3::from(d);
                    }
                }
                actual.extend(
                    positions
                        .iter()
                        .map(|&p| pose.worlds[node.index()].transform_point3(p)),
                );
            }
            for (a, b) in [(&actual, &expected), (&expected, &actual)] {
                let worst = a
                    .iter()
                    .map(|p| {
                        b.iter()
                            .map(|q| p.distance(*q))
                            .fold(f32::INFINITY, f32::min)
                    })
                    .fold(0.0_f32, f32::max);
                eprintln!("frame {frame} maximum point distance {worst} m");
                assert!(worst < 0.00001, "{worst} m");
            }
        }
        Ok(())
    }
}
