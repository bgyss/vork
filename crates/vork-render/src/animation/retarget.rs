//! Install reference correspondences once. The ordinary layer sampler supplies
//! source locals at the requested instant, including cubic and stepped clips.
use super::*;
use glam::{Mat3, Quat};
use std::collections::{BTreeMap, BTreeSet};
use vork_scene::{Retarget, Transform};

struct Skeleton {
    locals: Vec<Transform>,
    /// Exact imported matrices the channels cannot express (see `fk`).
    exact: Vec<Option<Mat4>>,
    /// The authored locals with the record's reference pose applied.
    reference_locals: Vec<Transform>,
    parents: Vec<Option<usize>>,
    order: Vec<usize>,
    reference: Vec<Mat4>,
    /// Orientation frames of the reference pose (see `frames`).
    reference_frames: Vec<Mat3>,
}

impl Skeleton {
    fn new(
        doc: &gltf::Document,
        ids: &crate::import::identity::Identities,
        pose: &vork_scene::Table<[f32; 4]>,
    ) -> Result<Self> {
        let mut parents = vec![None; doc.nodes().len()];
        let mut order = Vec::with_capacity(parents.len());
        for node in doc.nodes() {
            for child in node.children() {
                parents[child.index()] = Some(node.index());
            }
        }
        let mut stack: Vec<_> = doc
            .nodes()
            .filter(|n| parents[n.index()].is_none())
            .collect();
        while let Some(node) = stack.pop() {
            order.push(node.index());
            stack.extend(node.children());
        }
        let (locals, exact): (Vec<_>, Vec<_>) = doc
            .nodes()
            .map(|n| {
                let imported = super::fk::gltf_local(&n);
                (imported.local, imported.exact)
            })
            .unzip();
        let mut reference_locals = locals.clone();
        let mut seen = BTreeSet::new();
        for (selector, &rotation) in pose {
            let index = ids.resolve(selector)?;
            ensure!(
                seen.insert(index),
                "duplicate reference pose entry {selector}"
            );
            let q = Quat::from_array(rotation);
            ensure!(
                q.is_finite() && (q.length_squared() - 1.).abs() < 0.001,
                "{selector}: expected a unit reference quaternion"
            );
            reference_locals[index].rotation = Some(q.normalize().to_array());
        }
        Ok(Self::posed(locals, exact, reference_locals, parents, order))
    }

    /// The skeleton with its reference worlds and frames from one walk over
    /// the reference locals and the imported exact matrices.
    fn posed(
        locals: Vec<Transform>,
        exact: Vec<Option<Mat4>>,
        reference_locals: Vec<Transform>,
        parents: Vec<Option<usize>>,
        order: Vec<usize>,
    ) -> Self {
        let mut s = Self {
            exact,
            locals,
            reference_locals,
            parents,
            order,
            reference: Vec::new(),
            reference_frames: Vec::new(),
        };
        (s.reference, s.reference_frames) = s.worlds_and_frames(&s.reference_locals);
        s
    }

    /// Affine worlds W from `locals` by the one FK pass.
    #[cfg(test)]
    fn worlds(&self, locals: &[Transform]) -> Vec<Mat4> {
        self.worlds_and_frames(locals).0
    }

    /// Signed orientation frames F from `locals` by the same pass. Unequal
    /// magnitudes stretch and shear world columns and a reflection can pass
    /// for a turn, so no rotation is read back from a world matrix.
    fn worlds_and_frames(&self, locals: &[Transform]) -> (Vec<Mat4>, Vec<Mat3>) {
        #[cfg(test)]
        tests::WALKS.with(|walks| walks.set(walks.get() + 1));
        super::fk::walk(&self.parents, locals, |i| self.exact[i])
    }

    fn mapped_parent(&self, node: usize, mapped: &BTreeSet<usize>) -> Option<usize> {
        let mut parent = self.parents[node];
        while let Some(p) = parent {
            if mapped.contains(&p) {
                break;
            }
            parent = self.parents[p];
        }
        parent
    }
}

pub(super) struct Map {
    source: Skeleton,
    target: Skeleton,
    pairs: BTreeMap<usize, usize>,
    source_root: usize,
    target_root: usize,
    scale: f32,
    label: String,
    /// Target joint names, for diagnostics.
    names: BTreeMap<usize, String>,
    warned: std::sync::Once,
    mirrored: std::sync::Once,
}

/// Why a mapped target joint takes no rotation at a sample.
#[derive(Clone, Copy, Debug)]
enum Miss {
    /// A zero-scale frame or zero quaternion has no orientation.
    Collapsed,
    /// The desired frame mirrors the target joint's: a sampled scale sign
    /// differs from the reference, which no rotation can express.
    Mirrored,
}

/// A world that keeps an orientation: a zero or vanishing scale on the joint or
/// an ancestor collapses it.
fn live(world: Mat4) -> bool {
    super::fk::valid(Mat3::from_mat4(world))
}

impl Map {
    pub(super) fn bind(
        record: &Retarget,
        source_doc: &gltf::Document,
        source_fbx: bool,
        target_doc: &gltf::Document,
        target_fbx: bool,
    ) -> Result<Self> {
        let sources = crate::import::identity::nodes(source_doc, source_fbx)?;
        let targets = crate::import::identity::nodes(target_doc, target_fbx)?;
        let source = Skeleton::new(source_doc, &sources, &record.source_pose)?;
        let target = Skeleton::new(target_doc, &targets, &record.target_pose)?;
        let mut pairs = BTreeMap::new();
        let mut source_set = BTreeSet::new();
        // The authored name of each resolved joint, for diagnostics: each
        // address resolves once, through the identities' index.
        let mut source_names: BTreeMap<usize, &str> = BTreeMap::new();
        let mut target_names: BTreeMap<usize, &str> = BTreeMap::new();
        let mut errors = Vec::new();
        for (from, to) in &record.bone_map {
            match (sources.resolve(from), targets.resolve(to)) {
                (Ok(s), Ok(t)) => {
                    if !source_set.insert(s) {
                        errors.push(format!("duplicate source {from}"));
                    }
                    if pairs.insert(t, s).is_some() {
                        errors.push(format!("duplicate target {to}"));
                    }
                    source_names.insert(s, from.as_str());
                    target_names.insert(t, to.as_str());
                }
                (s, t) => errors.extend(
                    [s.err(), t.err()]
                        .into_iter()
                        .flatten()
                        .map(|e| e.to_string()),
                ),
            }
        }
        ensure!(
            errors.is_empty(),
            "retarget.bone_map: {}",
            errors.join(", ")
        );
        let source_root = sources.resolve(&record.root)?;
        let target_root = pairs
            .iter()
            .find(|(_, s)| **s == source_root)
            .map(|(&t, _)| t)
            .context("retarget.root must identify a mapped source joint")?;
        let target_set: BTreeSet<usize> = pairs.keys().copied().collect();
        for (&t, &s) in &pairs {
            ensure!(
                source.mapped_parent(s, &source_set)
                    == target.mapped_parent(t, &target_set).map(|p| pairs[&p]),
                "retarget.bone_map: incompatible mapped ancestry at target joint {t}"
            );
        }
        for (&t, &s) in &pairs {
            let parent = target.parents[t].map_or(Mat4::IDENTITY, |p| target.reference[p]);
            ensure!(
                target.exact[t].is_none(),
                "{}",
                super::fk::exact_edit(target_doc.nodes().nth(t).and_then(|n| n.name()).unwrap_or("<unnamed>"), "retarget.bone_map")
            );
            ensure!(
                live(source.reference[s]) && live(target.reference[t]) && live(parent),
                "retarget: reference pose collapses mapped target joint {t} or its source; give mapped joints and their ancestors nonzero reference scale"
            );
        }
        // Motion scale is the ratio of the roots' reference heights above
        // their lowest mapped joints, so each root must stand above its feet.
        let lowest = |s: &Skeleton, mapped: &BTreeSet<usize>| {
            mapped
                .iter()
                .copied()
                .min_by(|&a, &b| s.reference[a].w_axis.y.total_cmp(&s.reference[b].w_axis.y))
                .expect("the motion root is mapped")
        };
        let height = |s: &Skeleton, root: usize, mapped: &BTreeSet<usize>| {
            s.reference[root].w_axis.y - s.reference[lowest(s, mapped)].w_axis.y
        };
        let sh = height(&source, source_root, &source_set);
        let th = height(&target, target_root, &target_set);
        if !(sh > 1e-7 && th > 1e-7) {
            let describe = |side: &str, s: &Skeleton, root: usize, mapped: &BTreeSet<usize>, names: &BTreeMap<usize, &str>| {
                let others: BTreeSet<usize> = mapped.iter().copied().filter(|&i| i != root).collect();
                let low = if others.is_empty() { root } else { lowest(s, &others) };
                format!(
                    "{side} skeleton: root {:?} at height {:.4} m, lowest mapped joint {:?} at {:.4} m",
                    names[&root], s.reference[root].w_axis.y, names[&low], s.reference[low].w_axis.y
                )
            };
            let mut failed = Vec::new();
            if !(sh > 1e-7) {
                failed.push(describe("source (clip)", &source, source_root, &source_set, &source_names));
            }
            if !(th > 1e-7) {
                failed.push(describe("target (asset)", &target, target_root, &target_set, &target_names));
            }
            // The nearest mapped source joint below the root that stands above
            // the feet on both skeletons, usually the pelvis.
            let depth_below = |mut node: usize| {
                let mut depth = 0;
                while node != source_root {
                    node = source.parents[node]?;
                    depth += 1;
                }
                Some(depth)
            };
            let suggestion = pairs
                .iter()
                .filter(|&(&t, &s)| {
                    s != source_root
                        && height(&source, s, &source_set) > 1e-7
                        && height(&target, t, &target_set) > 1e-7
                })
                .filter_map(|(_, &s)| Some((depth_below(s)?, s)))
                .min()
                .map_or("a mapped joint above the feet, such as the pelvis".into(), |(_, s)| {
                    format!("{:?}", source_names[&s])
                });
            anyhow::bail!(
                "retarget.root {:?}: the motion root must stand above the lowest mapped joint on both reference skeletons (motion scale is the ratio of those heights); {}; set retarget.root to {suggestion}",
                record.root,
                failed.join("; ")
            );
        }
        Ok(Self {
            source,
            target,
            pairs,
            source_root,
            target_root,
            scale: th / sh,
            label: format!("clip retarget with root {:?}", record.root),
            names: target_names.into_iter().map(|(t, name)| (t, name.to_owned())).collect(),
            warned: std::sync::Once::new(),
            mirrored: std::sync::Once::new(),
        })
    }

    /// The performance plays in the character frame: the motion root's parent
    /// as it comes into this layer, relative to its reference. Moving or
    /// turning an unmapped ancestor (a skeleton root, an armature) moves the
    /// whole retargeted body with it; at reference the frame is the identity.
    /// A mapped ancestor's rotation is the clip's to write, so the frame reads
    /// it at its reference rotation and never applies it a second time.
    ///
    /// An additive layer adds the sampled pose relative to the reference pose
    /// carried through the same frame: a clip at its reference pose adds
    /// nothing, whatever the incoming pose.
    ///
    /// A sample whose mapped frames are collapsed (zero scale on a source
    /// joint or ancestor, or on an incoming target parent) has no rotation to
    /// transfer. Those target joints keep their incoming locals at that sample.
    pub(super) fn apply(
        &self,
        inputs: &[(tracks::AssetTarget, &Sample)],
        target: &mut [Transform],
        weight: f32,
        additive: bool,
    ) {
        let mut locals = self.source.locals.clone();
        let mut collapsed = false;
        use gltf::animation::Property;
        for &(track, sample) in inputs {
            let Sample::Numeric(v) = sample else { continue };
            let local = &mut locals[track.node];
            match track.property {
                Property::Rotation => match glam::Vec4::from_slice(v).try_normalize() {
                    Some(q) => local.rotation = Some(q.to_array()),
                    None => collapsed = true,
                },
                Property::Translation => local.translation.copy_from_slice(v),
                Property::Scale => local.scale.copy_from_slice(v),
                Property::MorphTargetWeights => {}
            }
        }
        let sampled = self.source.worlds_and_frames(&locals);
        let character = self.character(target);
        let desired = self.desired((!collapsed).then_some((&sampled.0, &sampled.1)), target, character);
        let reference = additive.then(|| {
            self.desired(Some((&self.source.reference, &self.source.reference_frames)), target, character)
        });
        for &t in &self.target.order {
            let Some(&s) = self.pairs.get(&t) else { continue };
            let joint = match &reference {
                None => desired[t],
                Some(reference) => desired[t].and_then(|(rotation, translation)| {
                    let (r, rt) = reference[t]?;
                    Ok((r.inverse() * rotation, translation.zip(rt).map(|(a, b)| a - b)))
                }),
            };
            let (rotation, translation) = match joint {
                Ok(joint) => joint,
                Err(Miss::Collapsed) => {
                    self.warned.call_once(|| crate::warnings::diagnostic(&format!(
                        "{}: a zero-scale frame or zero quaternion has no rotation to transfer; kept the incoming pose at those samples",
                        self.label
                    )));
                    continue;
                }
                Err(Miss::Mirrored) => {
                    self.mirrored.call_once(|| crate::warnings::diagnostic(&format!(
                        "{}: target joint {:?}: a sampled scale sign mirrors the clip relative to its reference pose, and a rotation cannot express a mirror; kept the incoming pose at those samples",
                        self.label,
                        self.names.get(&t).map_or("<unnamed>", String::as_str)
                    )));
                    continue;
                }
            };
            tracks::blend(
                target[t].rotation_mut(),
                &rotation.to_array(),
                weight,
                additive,
                Combine::Rotation,
            );
            if let Some(translation) = translation.filter(|_| s == self.source_root) {
                tracks::blend(
                    &mut target[t].translation,
                    &translation.to_array(),
                    weight,
                    additive,
                    Combine::Add,
                );
            }
        }
    }

    /// The character frame: the incoming world of the motion root's parent,
    /// with every mapped joint above it at its reference rotation, relative to
    /// the parent's reference world (checked nonsingular at bind), and the
    /// same for its orientation frame.
    fn character(&self, target: &[Transform]) -> (Mat4, Mat3) {
        let Some(parent) = self.target.parents[self.target_root] else { return (Mat4::IDENTITY, Mat3::IDENTITY) };
        let (mut world, mut frame) = (Mat4::IDENTITY, Mat3::IDENTITY);
        let mut node = Some(parent);
        while let Some(n) = node {
            let mut local = target[n].clone();
            if self.pairs.contains_key(&n) {
                // The authored reference rotation, never one read back from a
                // world matrix: that cannot tell a signed scale from a turn.
                local.rotation = self.target.reference_locals[n].rotation;
            }
            world = super::fk::local_world(&local, self.target.exact[n].as_ref()) * world;
            frame = super::fk::local_frame(&local) * frame;
            node = self.target.parents[n];
        }
        (
            world * self.target.reference[parent].inverse(),
            frame * self.target.reference_frames[parent].transpose(),
        )
    }

    /// The local rotation each mapped target joint takes from `sampled`
    /// source worlds and orientation frames in the character frame, and for
    /// the motion root its translation, by index of every target node; a
    /// miss where a frame is collapsed or `sampled` is (`Collapsed`), or
    /// where the desired frame's parity differs from the joint's (`Mirrored`).
    /// Orientation frames are orthonormal, so each inverse is a transpose;
    /// matrices only place the motion root. Unmapped entries are unused.
    fn desired(
        &self,
        sampled: Option<(&[Mat4], &[Mat3])>,
        target: &[Transform],
        (character, character_frame): (Mat4, Mat3),
    ) -> Vec<Result<(Quat, Option<Vec3>), Miss>> {
        let mut result = vec![Err(Miss::Collapsed); target.len()];
        let mut worlds = vec![Mat4::IDENTITY; target.len()];
        let mut frames = vec![Mat3::IDENTITY; target.len()];
        let character_live = live(character);
        for &t in &self.target.order {
            let parent = self.target.parents[t].map(|p| (worlds[p], frames[p]));
            let (parent_world, parent_frame) = parent.unwrap_or((Mat4::IDENTITY, Mat3::IDENTITY));
            let mut local = target[t].clone();
            if let Some(&s) = self.pairs.get(&t) {
                // Reference frames are checked nonsingular at bind.
                let joint = match sampled {
                    Some((source_worlds, source)) if character_live && live(parent_world) && live(source_worlds[s]) => {
                        let world = character_frame
                            * source[s]
                            * self.source.reference_frames[s].transpose()
                            * self.target.reference_frames[t];
                        super::fk::rotation_for(parent_frame, world, local.scale)
                            .map(|rotation| (rotation, source_worlds[s].w_axis))
                            .ok_or(Miss::Mirrored)
                    }
                    _ => Err(Miss::Collapsed),
                };
                result[t] = joint.map(|(rotation, position)| {
                    local.rotation = Some(rotation.to_array());
                    let translation = (s == self.source_root).then(|| {
                        let displacement =
                            (position - self.source.reference[s].w_axis).truncate() * self.scale;
                        parent_world.inverse().transform_point3(
                            character.transform_point3(self.target.reference[t].w_axis.truncate() + displacement),
                        )
                    });
                    if let Some(translation) = translation {
                        local.translation = translation.to_array();
                    }
                    (rotation, translation)
                });
            }
            (worlds[t], frames[t]) = super::fk::child(parent, &local, self.target.exact[t].as_ref());
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// Skeleton FK walks on this thread, so a test can count them.
        pub(super) static WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn walks() -> usize {
        WALKS.with(std::cell::Cell::get)
    }

    #[test]
    fn building_a_skeleton_walks_its_reference_pose_once_with_the_imported_matrices() -> Result<()> {
        // Audit 373: construction walked the reference pose with an empty
        // exact-matrix table, then again with the imported one. One walk now
        // reads the real table, so a sheared parent's matrix reaches the
        // reference worlds of its posed child, and frames come from the same
        // walk.
        let doc = gltf::Gltf::from_slice(serde_json::json!({"asset":{"version":"2.0"},"nodes":[
            {"name":"Root","children":[1]},
            {"name":"Sheared","matrix":[2,0,0,0, 0.5,1,0,0, 0,0,1,0, 0,1,0,1],"children":[2]},
            {"name":"Tip","translation":[0,1,0]}]}).to_string().as_bytes())?;
        let ids = crate::import::identity::nodes(&doc, false)?;
        let turn = Quat::from_rotation_z(0.6);
        let pose: vork_scene::Table<[f32; 4]> = serde_json::from_value(serde_json::json!({"Tip": turn.to_array()}))?;
        let before = walks();
        let skeleton = Skeleton::new(&doc, &ids, &pose)?;
        assert_eq!(walks() - before, 1, "reference pose walked more than once");
        assert!(skeleton.exact[1].is_some(), "the shear must stay an exact matrix");
        let (worlds, frames) = super::super::fk::walk(&skeleton.parents, &skeleton.reference_locals, |i| skeleton.exact[i]);
        let (plain, _) = super::super::fk::walk(&skeleton.parents, &skeleton.reference_locals, |_| None);
        assert!(!worlds[2].abs_diff_eq(plain[2], 1e-3), "fixture must depend on the exact table");
        for joint in 0..3 {
            assert!(skeleton.reference[joint].abs_diff_eq(worlds[joint], 1e-6), "joint {joint} world");
            assert!(skeleton.reference_frames[joint].abs_diff_eq(frames[joint], 1e-6), "joint {joint} frame");
        }

        // Binding a retarget builds each skeleton once: one walk apiece.
        let rig = gltf::Gltf::from_slice(serde_json::json!({"asset":{"version":"2.0"},"nodes":[
            {"name":"root","scale":[-2,1,1],"children":[1]},
            {"name":"hips","translation":[0,1,0],"children":[2]},
            {"name":"foot","translation":[0,-0.9,0]}]}).to_string().as_bytes())?;
        let record: Retarget = serde_json::from_value(serde_json::json!({
            "root": "hips", "bone_map": {"root": "root", "hips": "hips", "foot": "foot"},
        }))?;
        let before = walks();
        Map::bind(&record, &rig, false, &rig, false)?;
        assert_eq!(walks() - before, 2, "binding walks each reference pose once");
        Ok(())
    }

    /// The rotation of a world whose scale is positive and uniform.
    fn rotation(m: Mat4) -> Option<Quat> {
        live(m).then(|| m.to_scale_rotation_translation().1.normalize())
    }

    fn skeleton(parent: Quat, length: f32) -> Skeleton {
        let mut locals = vec![Transform::default(); 3];
        locals[0].translation = [0., length, 0.];
        locals[1].rotation = Some(parent.to_array());
        locals[2].translation = [0., -length, 0.];
        Skeleton::posed(locals.clone(), vec![None; 3], locals, vec![None, Some(0), Some(1)], vec![0, 1, 2])
    }

    #[test]
    fn sparse_reference_map_compensates_animated_unmapped_parent() {
        let target_ref = Quat::from_rotation_x(0.4);
        let source_ref = Quat::from_rotation_z(0.3);
        let map = Map {
            source: skeleton(source_ref, 2.),
            target: skeleton(target_ref, 1.),
            pairs: [(0, 0), (2, 2)].into_iter().collect(),
            source_root: 0,
            target_root: 0,
            scale: 0.5,
            label: "test".into(),
            names: Default::default(),
            warned: std::sync::Once::new(),
            mirrored: std::sync::Once::new(),
        };
        let mut locals = map.target.locals.clone();
        let incoming = Quat::from_rotation_y(-0.6);
        locals[1].rotation = Some(incoming.to_array());
        let displacement = Sample::numeric(vec![2., 2., 0.]);
        let channel = tracks::AssetTarget {
            asset: 0,
            node: 0,
            property: gltf::animation::Property::Translation,
            component: None,
        };
        map.apply(&[(channel, &displacement)], &mut locals, 1., false);
        assert!(Vec3::from_array(locals[0].translation).distance(Vec3::new(1., 1., 0.)) < 1e-5);
        let worlds = map.target.worlds(&locals);
        assert!(rotation(worlds[1]).unwrap().angle_between(incoming) < 0.001);
        assert!(rotation(worlds[2]).unwrap().angle_between(target_ref) < 0.001);
        assert!(((worlds[2].w_axis - worlds[1].w_axis).length() - 1.).abs() < 1e-5);
    }

    #[test]
    fn an_animated_unmapped_skeleton_root_carries_the_retargeted_body() {
        // Target: unmapped `root` at the origin, mapped hips 1 above it and a
        // foot 1 below the hips. Source: hips 2 up, foot 2 below; half scale.
        let mut locals = vec![Transform::default(); 3];
        locals[1].translation = [0., 1., 0.];
        locals[2].translation = [0., -1., 0.];
        let target = Skeleton::posed(locals.clone(), vec![None; 3], locals, vec![None, Some(0), Some(1)], vec![0, 1, 2]);
        let mut locals = vec![Transform::default(); 2];
        locals[0].translation = [0., 2., 0.];
        locals[1].translation = [0., -2., 0.];
        let source = Skeleton::posed(locals.clone(), vec![None; 2], locals, vec![None, Some(0)], vec![0, 1]);
        let map = Map {
            source,
            target,
            pairs: [(1, 0), (2, 1)].into_iter().collect(),
            source_root: 0,
            target_root: 1,
            scale: 0.5,
            label: "test".into(),
            names: Default::default(),
            warned: std::sync::Once::new(),
            mirrored: std::sync::Once::new(),
        };
        let channel = |node, property| tracks::AssetTarget {
            asset: 0,
            node,
            property,
            component: None,
        };
        // The source hips step 2 along +X and the foot turns.
        let step = Sample::numeric(vec![2., 2., 0.]);
        let turn = Quat::from_rotation_z(0.4);
        let foot = Sample::numeric(turn.to_array().to_vec());
        let inputs = [
            (channel(0, gltf::animation::Property::Translation), &step),
            (channel(1, gltf::animation::Property::Rotation), &foot),
        ];
        // The skeleton root is moved down 0.25 and turned a quarter about Y.
        let placement = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let mut locals = map.target.locals.clone();
        locals[0].translation = [0., 0., -0.25];
        locals[0].rotation = Some(placement.to_array());
        map.apply(&inputs, &mut locals, 1., false);
        let worlds = map.target.worlds(&locals);
        // The scaled step (1, 0, 0) from the reference hips (0, 1, 0), carried
        // by the root: R_y(90°) (1, 1, 0) + (0, 0, -0.25).
        let hips = worlds[1].w_axis.truncate();
        assert!(hips.distance(Vec3::new(0., 1., -1.25)) < 1e-5, "{hips}");
        assert!(rotation(worlds[1]).unwrap().angle_between(placement) < 1e-4);
        assert!(rotation(worlds[2]).unwrap().angle_between(placement * turn) < 1e-4);
        // With the root at reference the body plays where the source does.
        let mut locals = map.target.locals.clone();
        map.apply(&inputs, &mut locals, 1., false);
        let worlds = map.target.worlds(&locals);
        assert!(worlds[1].w_axis.truncate().distance(Vec3::new(1., 1., 0.)) < 1e-5);
        assert!(rotation(worlds[2]).unwrap().angle_between(turn) < 1e-4);
    }

    #[test]
    fn a_reference_pose_additive_clip_keeps_a_turned_mapped_floor_root() {
        // Audit 285 (1): floor root, pelvis (the motion root) and foot all
        // mapped on both skeletons; reference rotations are the identity.
        let skeleton = |height: f32| {
            let mut locals = vec![Transform::default(); 3];
            locals[1].translation = [0., height, 0.];
            locals[2].translation = [0.1, -height * 0.9, 0.];
            Skeleton::posed(locals.clone(), vec![None; 3], locals, vec![None, Some(0), Some(1)], vec![0, 1, 2])
        };
        let map = Map {
            source: skeleton(2.),
            target: skeleton(1.),
            pairs: [(0, 0), (1, 1), (2, 2)].into_iter().collect(),
            source_root: 1,
            target_root: 1,
            scale: 0.5,
            label: "test".into(),
            names: Default::default(),
            warned: std::sync::Once::new(),
            mirrored: std::sync::Once::new(),
        };
        let channel = |node, property| tracks::AssetTarget {
            asset: 0,
            node,
            property,
            component: None,
        };
        // The clip holds the reference pose on every mapped joint.
        let identity = Sample::numeric(Quat::IDENTITY.to_array().to_vec());
        let pelvis = Sample::numeric(vec![0., 2., 0.]);
        let inputs = [
            (channel(0, gltf::animation::Property::Rotation), &identity),
            (channel(1, gltf::animation::Property::Rotation), &identity),
            (channel(1, gltf::animation::Property::Translation), &pelvis),
            (channel(2, gltf::animation::Property::Rotation), &identity),
        ];
        // An earlier layer places the character: the floor root moved and
        // turned 45° about Y, the foot bent.
        let turn = Quat::from_rotation_y(std::f32::consts::FRAC_PI_4);
        let mut incoming = map.target.locals.clone();
        incoming[0].translation = [0.5, 0., -0.25];
        incoming[0].rotation = Some(turn.to_array());
        incoming[2].rotation = Some(Quat::from_rotation_x(0.3).to_array());
        let before = map.target.worlds(&incoming);
        for weight in [1., 0.5] {
            let mut locals = incoming.clone();
            map.apply(&inputs, &mut locals, weight, true);
            for (joint, (a, b)) in before.iter().zip(map.target.worlds(&locals)).enumerate() {
                assert!(
                    a.abs_diff_eq(b, 1e-5),
                    "weight {weight}: joint {joint} moved from {a} to {b}"
                );
            }
        }
        // A replace layer owns the mapped floor root's rotation and plays the
        // body from the floor root's incoming position.
        let mut locals = incoming.clone();
        map.apply(&inputs, &mut locals, 1., false);
        let worlds = map.target.worlds(&locals);
        assert!(rotation(worlds[0]).unwrap().angle_between(Quat::IDENTITY) < 1e-4);
        assert!(rotation(worlds[1]).unwrap().angle_between(Quat::IDENTITY) < 1e-4);
        let hips = worlds[1].w_axis.truncate();
        assert!(hips.distance(Vec3::new(0.5, 1., -0.25)) < 1e-5, "{hips}");
    }

    #[test]
    fn a_reference_pose_replace_clip_keeps_a_signed_scale_rig_in_place() -> Result<()> {
        // Audit 300 (1) and audit 313 (1): an unmapped armature and a mapped
        // floor root with signed scale, uniform or not, an off-axis pelvis
        // (the motion root) turned 30° about Z, and a foot. Two negative
        // scales are a half-turn in disguise; one is a mirror. Unequal
        // magnitudes shear the pelvis's world frame.
        let mut failures = Vec::new();
        let armatures = [[1., 1., 1.], [-4., 1., 1.], [-2., 1., -0.5]];
        let roots = [[-1., 1., -1.], [1., 1., -1.], [-1., 1., 1.], [-3., 1., 1.], [-2., 1., -0.5]];
        let sources = [[1., 1., 1.], [-1., 1., -1.], [1., 1., -1.], [-2., 1., -0.5]];
        let turn = Quat::from_rotation_z(std::f32::consts::FRAC_PI_6);
        for armature in armatures {
            for target_scale in roots {
                for source_scale in sources {
                    let source = gltf::Gltf::from_slice(serde_json::json!({"asset":{"version":"2.0"},"nodes":[
                        {"name":"root","scale":source_scale,"children":[1]},
                        {"name":"pelvis","translation":[0.3,2,0],"children":[2]},
                        {"name":"foot_l","translation":[0.1,-1.8,0.2]}]}).to_string().as_bytes())?;
                    let target = gltf::Gltf::from_slice(serde_json::json!({"asset":{"version":"2.0"},"nodes":[
                        {"name":"Armature","scale":armature,"children":[1]},
                        {"name":"root","scale":target_scale,"children":[2]},
                        {"name":"hips","translation":[0.2,1,0.1],"rotation":turn.to_array(),"children":[3]},
                        {"name":"foot.L","translation":[0.1,-0.9,0]}]}).to_string().as_bytes())?;
                    let record: Retarget = serde_json::from_value(serde_json::json!({
                        "root": "pelvis",
                        "bone_map": {"root": "root", "pelvis": "hips", "foot_l": "foot.L"},
                    }))?;
                    let map = Map::bind(&record, &source, false, &target, false)?;
                    let channel = |node, property| tracks::AssetTarget {
                        asset: 0,
                        node,
                        property,
                        component: None,
                    };
                    let identity = Sample::numeric(Quat::IDENTITY.to_array().to_vec());
                    let reference = map.target.worlds(&map.target.locals);
                    // The pelvis at its reference, then stepped 2 along its parent's X.
                    for step in [0., 2.] {
                        let pelvis = Sample::numeric(vec![0.3 + step, 2., 0.]);
                        let inputs = [
                            (channel(0, gltf::animation::Property::Rotation), &identity),
                            (channel(1, gltf::animation::Property::Rotation), &identity),
                            (channel(1, gltf::animation::Property::Translation), &pelvis),
                            (channel(2, gltf::animation::Property::Rotation), &identity),
                        ];
                        for additive in [false, true] {
                            let mut locals = map.target.locals.clone();
                            map.apply(&inputs, &mut locals, 1., additive);
                            let worlds = map.target.worlds(&locals);
                            // Half scale; the source root's scale carries the step.
                            let moved = Vec3::new(source_scale[0] * step * 0.5, 0., 0.);
                            for joint in 0..4 {
                                let expected = Mat4::from_translation(if joint < 2 { Vec3::ZERO } else { moved })
                                    * reference[joint];
                                if !worlds[joint].abs_diff_eq(expected, 1e-4) {
                                    failures.push(format!(
                                        "armature {armature:?}, root {target_scale:?}, source root {source_scale:?}, step {step}, additive {additive}: joint {joint} at {} not {}",
                                        worlds[joint], expected
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
        Ok(())
    }

    #[test]
    fn a_retarget_onto_its_own_skeleton_plays_the_clip_under_signed_nonuniform_scale() -> Result<()> {
        // Audit 313 (1), moving poses: source and target are one skeleton
        // under a mirrored or half-turned armature with unequal magnitudes,
        // so the retarget must hand back the sampled locals exactly.
        let mut failures = Vec::new();
        for armature in [[-4., 1., 1.], [-2., 1., -0.5], [1., 3., -1.]] {
            for root in [[1., 1., 1.], [-3., 1., 1.], [-2., 1., -0.5]] {
                let doc = gltf::Gltf::from_slice(serde_json::json!({"asset":{"version":"2.0"},"nodes":[
                    {"name":"Armature","scale":armature,"children":[1]},
                    {"name":"root","scale":root,"children":[2]},
                    {"name":"hips","translation":[0.2,1,0.1],"rotation":Quat::from_rotation_z(0.5).to_array(),"children":[3]},
                    {"name":"foot.L","translation":[0.1,-0.9,0]}]}).to_string().as_bytes())?;
                let record: Retarget = serde_json::from_value(serde_json::json!({
                    "root": "hips",
                    "bone_map": {"root": "root", "hips": "hips", "foot.L": "foot.L"},
                }))?;
                let map = Map::bind(&record, &doc, false, &doc, false)?;
                let channel = |node, property| tracks::AssetTarget {
                    asset: 0,
                    node,
                    property,
                    component: None,
                };
                let rotations = [
                    (1, Quat::from_rotation_y(0.2)),
                    (2, Quat::from_rotation_y(0.35) * Quat::from_rotation_z(0.5)),
                    (3, Quat::from_rotation_x(0.7)),
                ];
                let samples: Vec<_> = rotations.iter().map(|(_, q)| Sample::numeric(q.to_array().to_vec())).collect();
                let hips = Sample::numeric(vec![0.5, 1.1, -0.2]);
                let mut inputs: Vec<_> = rotations.iter().zip(&samples)
                    .map(|(&(node, _), sample)| (channel(node, gltf::animation::Property::Rotation), sample))
                    .collect();
                inputs.push((channel(2, gltf::animation::Property::Translation), &hips));
                let mut locals = map.target.locals.clone();
                map.apply(&inputs, &mut locals, 1., false);
                for &(node, q) in &rotations {
                    let got = Quat::from_array(locals[node].resolved_rotation());
                    if got.angle_between(q) > 1e-4 {
                        failures.push(format!("armature {armature:?}, root {root:?}: joint {node} turned {got} not {q}"));
                    }
                }
                let translation = Vec3::from_array(locals[2].translation);
                if translation.distance(Vec3::new(0.5, 1.1, -0.2)) > 1e-4 {
                    failures.push(format!("armature {armature:?}, root {root:?}: hips at {translation}"));
                }
            }
        }
        assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
        Ok(())
    }

    #[test]
    fn a_fully_mapped_self_retarget_reproduces_clip_worlds_and_keeps_target_lengths() -> Result<()> {
        // Design witness (audit 330 item 1): one skeleton on both sides, every
        // joint mapped, full-weight replace, matching references, and only
        // rotations and the motion root's displacement animated. The target
        // then plays the clip's ordinary worlds under signed, unequal scale.
        // A clip that also translates a mapped non-root joint (a wrist) is not
        // that witness: retargeting keeps target lengths and moves only the
        // motion root, so the wrist keeps its reference offset.
        let mut failures = Vec::new();
        for armature in [[1., 1., 1.], [-4., 1., 1.], [-2., 1., -0.5]] {
            let doc = gltf::Gltf::from_slice(serde_json::json!({"asset":{"version":"2.0"},"nodes":[
                {"name":"Armature","scale":armature,"rotation":Quat::from_rotation_y(0.4).to_array(),"children":[1]},
                {"name":"hips","translation":[0.2,1,0.1],"rotation":Quat::from_rotation_z(0.5).to_array(),"scale":[1,-1.5,0.8],"children":[2]},
                {"name":"spine","translation":[0,0.4,0],"children":[3]},
                {"name":"wrist","translation":[0.3,0.2,0]}]}).to_string().as_bytes())?;
            let record: Retarget = serde_json::from_value(serde_json::json!({
                "root": "hips",
                "bone_map": {"Armature": "Armature", "hips": "hips", "spine": "spine", "wrist": "wrist"},
            }))?;
            let map = Map::bind(&record, &doc, false, &doc, false)?;
            let channel = |node, property| tracks::AssetTarget { asset: 0, node, property, component: None };
            let rotations = [
                (1, Quat::from_rotation_y(0.35) * Quat::from_rotation_z(0.5)),
                (2, Quat::from_euler(glam::EulerRot::XYZ, 0.2, -0.3, 0.6)),
                (3, Quat::from_rotation_x(0.7)),
            ];
            let samples: Vec<_> = rotations.iter().map(|(_, q)| Sample::numeric(q.to_array().to_vec())).collect();
            let hips = Sample::numeric(vec![0.5, 1.1, -0.2]);
            let wrist = Sample::numeric(vec![0.1, 0.6, 0.25]);
            let mut playback = map.source.locals.clone();
            for &(node, q) in &rotations {
                playback[node].rotation = Some(q.to_array());
            }
            playback[1].translation = [0.5, 1.1, -0.2];
            for translated in [false, true] {
                let mut inputs: Vec<_> = rotations.iter().zip(&samples)
                    .map(|(&(node, _), sample)| (channel(node, gltf::animation::Property::Rotation), sample))
                    .collect();
                inputs.push((channel(1, gltf::animation::Property::Translation), &hips));
                if translated {
                    inputs.push((channel(3, gltf::animation::Property::Translation), &wrist));
                }
                let mut locals = map.target.locals.clone();
                map.apply(&inputs, &mut locals, 1., false);
                let got = map.target.worlds(&locals);
                // Ordinary playback of the same clip; with the wrist translated
                // it keeps its reference offset under the retarget contract.
                let expected = map.source.worlds(&playback);
                for joint in 0..4 {
                    if !got[joint].abs_diff_eq(expected[joint], 1e-4 * 4.) {
                        failures.push(format!("armature {armature:?}, wrist translated {translated}: joint {joint} at {} not {}", got[joint], expected[joint]));
                    }
                }
                if locals[3].translation != map.target.locals[3].translation {
                    failures.push(format!("armature {armature:?}: wrist offset {:?} changed", locals[3].translation));
                }
            }
        }
        assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
        Ok(())
    }

    #[test]
    fn binding_a_wide_bone_map_resolves_each_address_once() -> Result<()> {
        // Audit 090b item 7: a shallow skeleton of thousands of uniquely named
        // siblings, every one mapped by name, with a mapped root above the
        // feet. Installation resolves each address once through the index
        // (one entry examined per lookup), not once per joint per skeleton.
        const JOINTS: usize = 3000;
        let doc = |prefix: &str| -> Result<gltf::Gltf> {
            let mut nodes = vec![serde_json::json!({
                "name": format!("{prefix}hips"),
                "translation": [0, 1, 0],
                "children": (1..=JOINTS).collect::<Vec<_>>(),
            })];
            for i in 0..JOINTS {
                nodes.push(serde_json::json!({
                    "name": format!("{prefix}j{i}"),
                    "translation": [(i as f32 * 1e-3), -0.5, 0],
                }));
            }
            let json = serde_json::json!({"asset": {"version": "2.0"}, "nodes": nodes});
            Ok(gltf::Gltf::from_slice(json.to_string().as_bytes())?)
        };
        let (source, target) = (doc("")?, doc("T_")?);
        let mut bone_map = serde_json::Map::new();
        bone_map.insert("hips".into(), "T_hips".into());
        for i in 0..JOINTS {
            bone_map.insert(format!("j{i}"), format!("T_j{i}").into());
        }
        let record: Retarget =
            serde_json::from_value(serde_json::json!({"root": "hips", "bone_map": bone_map}))?;
        let before = crate::import::identity::examined();
        let map = Map::bind(&record, &source, false, &target, false)?;
        // Two addresses per mapped pair, and the root.
        assert_eq!(
            crate::import::identity::examined() - before,
            2 * (JOINTS + 1) + 1
        );
        assert_eq!(map.pairs.len(), JOINTS + 1);
        assert_eq!(
            map.names.get(&JOINTS).map(String::as_str),
            Some(format!("T_j{}", JOINTS - 1).as_str())
        );
        Ok(())
    }

    #[test]
    fn a_sampled_scale_sign_flip_never_turns_a_retargeted_joint() -> Result<()> {
        // Audit 325 (6): identity references on both skeletons; the source
        // spine's Y scale is STEP-keyed from +1 to -1 while every joint holds
        // its reference rotation. A mirror is not a turn: at full replace
        // weight the target spine and everything below it hold still instead
        // of picking up a half-turn about an axis the decomposition chose.
        let doc = |names: [&str; 4]| -> Result<gltf::Gltf> {
            Ok(gltf::Gltf::from_slice(serde_json::json!({"asset":{"version":"2.0"},"nodes":[
                {"name":names[0],"children":[1]},
                {"name":names[1],"translation":[0,1,0],"children":[2]},
                {"name":names[2],"translation":[0,0.3,0],"children":[3]},
                {"name":names[3],"translation":[0.2,0.5,0.1]}]}).to_string().as_bytes())?)
        };
        let source = doc(["root", "pelvis", "spine", "head"])?;
        let target = doc(["Root", "Hips", "Spine", "Head"])?;
        let record: Retarget = serde_json::from_value(serde_json::json!({
            "root": "pelvis",
            "bone_map": {"root": "Root", "pelvis": "Hips", "spine": "Spine", "head": "Head"},
        }))?;
        let map = Map::bind(&record, &source, false, &target, false)?;
        let channel = |node, property| tracks::AssetTarget { asset: 0, node, property, component: None };
        let identity = Sample::numeric(Quat::IDENTITY.to_array().to_vec());
        let pelvis = Sample::numeric(vec![0., 1., 0.]);
        let mut incoming = map.target.locals.clone();
        incoming[2].rotation = Some(Quat::from_rotation_x(0.2).to_array());
        let before = map.target.worlds(&incoming);
        let mut failures = Vec::new();
        // The STEP keys: unflipped, flipped, then unflipped again, where the
        // retarget resumes (audit 330 item 3: the mismatch is diagnosed and
        // never written as a rotation).
        for (key, scale) in [[1., 1., 1.], [1., -1., 1.], [1., 1., 1.]].into_iter().enumerate() {
            let scale = Sample::numeric(scale.to_vec());
            let inputs = [
                (channel(0, gltf::animation::Property::Rotation), &identity),
                (channel(1, gltf::animation::Property::Rotation), &identity),
                (channel(1, gltf::animation::Property::Translation), &pelvis),
                (channel(2, gltf::animation::Property::Rotation), &identity),
                (channel(2, gltf::animation::Property::Scale), &scale),
                (channel(3, gltf::animation::Property::Rotation), &identity),
            ];
            let mut locals = incoming.clone();
            map.apply(&inputs, &mut locals, 1., false);
            let worlds = map.target.worlds(&locals);
            // The clip's reference pose owns the spine: identity before the
            // flip, the incoming rotation once the flip leaves no rotation.
            let expected = if key == 1 { before.clone() } else { map.target.worlds(&map.target.locals) };
            for joint in 0..4 {
                if !worlds[joint].abs_diff_eq(expected[joint], 1e-4) {
                    failures.push(format!("key {key}: joint {joint} at {} not {}", worlds[joint], expected[joint]));
                }
            }
        }
        assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
        Ok(())
    }

    #[test]
    fn a_floor_root_refusal_names_each_skeleton_and_the_joint_to_use() -> Result<()> {
        // Source like UAL: an armature, a skin root turned -90° about X on the
        // floor, the pelvis 0.9 above it and a foot 0.05 above the floor.
        let source = gltf::Gltf::from_slice(br#"{"asset":{"version":"2.0"},"nodes":[
            {"name":"Armature","children":[1]},
            {"name":"root","rotation":[-0.70710677,0,0,0.70710677],"children":[2]},
            {"name":"pelvis","translation":[0,0,0.9],"children":[3]},
            {"name":"foot_l","translation":[0.1,0,-0.85]}]}"#)?;
        let target = gltf::Gltf::from_slice(br#"{"asset":{"version":"2.0"},"nodes":[
            {"name":"root","children":[1]},
            {"name":"hips","translation":[0,0.15,0],"children":[2]},
            {"name":"foot.L","translation":[0,-0.14,0]}]}"#)?;
        let record = |root: &str| -> Result<Retarget> {
            Ok(serde_json::from_value(serde_json::json!({
                "root": root,
                "bone_map": {"root": "root", "pelvis": "hips", "foot_l": "foot.L"},
            }))?)
        };
        let error = match Map::bind(&record("root")?, &source, false, &target, false) {
            Ok(_) => anyhow::bail!("a floor-level motion root has no height to scale by"),
            Err(error) => format!("{error:#}"),
        };
        for part in [
            r#"retarget.root "root""#,
            r#"source (clip) skeleton: root "root" at height 0.0000 m, lowest mapped joint "foot_l" at 0.0500 m"#,
            r#"target (asset) skeleton: root "root" at height 0.0000 m, lowest mapped joint "foot.L" at 0.0100 m"#,
            r#"set retarget.root to "pelvis""#,
        ] {
            assert!(error.contains(part), "{part:?} missing from: {error}");
        }
        // The armature's turn is part of the reference: the pelvis root binds
        // and scales by its height over the lowest mapped joint, here the
        // mapped floor root on both skeletons.
        let map = Map::bind(&record("pelvis")?, &source, false, &target, false)?;
        assert!((map.scale - 0.15 / 0.9).abs() < 1e-5, "{}", map.scale);
        Ok(())
    }

    #[test]
    fn singular_frames_keep_the_incoming_pose_and_later_frames_resume() {
        let map = Map {
            source: skeleton(Quat::IDENTITY, 1.),
            target: skeleton(Quat::IDENTITY, 1.),
            pairs: [(0, 0), (1, 1), (2, 2)].into_iter().collect(),
            source_root: 0,
            target_root: 0,
            scale: 1.,
            label: "test".into(),
            names: Default::default(),
            warned: std::sync::Once::new(),
            mirrored: std::sync::Once::new(),
        };
        let channel = |node, property| tracks::AssetTarget {
            asset: 0,
            node,
            property,
            component: None,
        };
        let turn = Quat::from_rotation_z(0.5);
        let rotation = Sample::numeric(turn.to_array().to_vec());
        let zero = Sample::numeric(vec![0., 0., 0.]);
        let held = Quat::from_rotation_x(0.3);
        let mut incoming = map.target.locals.clone();
        incoming[2].rotation = Some(held.to_array());
        let finite = |locals: &[Transform]| {
            locals.iter().all(|l| {
                Vec3::from_array(l.translation).is_finite()
                    && Quat::from_array(l.resolved_rotation()).is_finite()
            })
        };
        // A zero-scale source joint, then a zero-scale target parent.
        for (source_scale, target_scale) in [(true, false), (false, true)] {
            let mut locals = incoming.clone();
            if target_scale {
                locals[1].scale = [0., 0., 0.];
            }
            let mut inputs = vec![(channel(2, gltf::animation::Property::Rotation), &rotation)];
            if source_scale {
                inputs.push((channel(1, gltf::animation::Property::Scale), &zero));
            }
            map.apply(&inputs, &mut locals, 1., false);
            assert!(finite(&locals), "{locals:?}");
            assert!(Quat::from_array(locals[2].resolved_rotation()).angle_between(held) < 1e-4);
            // A later nonsingular frame maps normally from the same storage.
            locals[1].scale = [1., 1., 1.];
            map.apply(&inputs[..1], &mut locals, 1., false);
            assert!(Quat::from_array(locals[2].resolved_rotation()).angle_between(turn) < 1e-4);
        }
    }
}
