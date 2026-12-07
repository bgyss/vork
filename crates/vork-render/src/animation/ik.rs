//! Each solve consumes one sampled pose. All iteration scratch is per call.
//!
//! A chain is solved in the space of its root's parent. Whatever that parent's
//! evaluated world is (aims, nonuniform scale and shear included), it is one
//! fixed affine map there, so a point the chain reaches in that space is the
//! same point in the world and the rendered chain is the solved chain.
use glam::{Mat3, Mat4, Quat, Vec3};
use vork_scene::{JointLimit, Transform};

fn unit(v: Vec3) -> Option<Vec3> {
    (v.is_finite() && v.length_squared() > 1e-14).then(|| v.normalize())
}

fn perpendicular(axis: Vec3, candidates: &[Vec3]) -> Vec3 {
    let least = [Vec3::X, Vec3::Y, Vec3::Z]
        .into_iter()
        .min_by(|a, b| axis.dot(*a).abs().total_cmp(&axis.dot(*b).abs()))
        .unwrap();
    candidates
        .iter()
        .copied()
        .chain([least])
        .find_map(|v| unit(v - axis * axis.dot(v)))
        .unwrap()
}

fn swing(from: Vec3, to: Vec3) -> Quat {
    if from.dot(to) < -0.999999 {
        Quat::from_axis_angle(perpendicular(from, &[]), std::f32::consts::PI)
    } else {
        Quat::from_rotation_arc(from, to)
    }
}

fn project(local: Quat, rest: Quat, limit: &JointLimit) -> Quat {
    let axis = Vec3::from_array(limit.axis).normalize();
    let delta = (rest.inverse() * local).normalize();
    let delta = if delta.w < 0. { -delta } else { delta };
    let along = delta.xyz().dot(axis);
    let angle = 2. * along.atan2(delta.w);
    let twist = Quat::from_axis_angle(axis, angle);
    let swing = (delta * twist.inverse()).normalize();
    let angle_s = Quat::IDENTITY.angle_between(swing);
    let swing = if angle_s > limit.swing {
        Quat::IDENTITY.slerp(swing, limit.swing / angle_s)
    } else {
        swing
    };
    (rest * swing * Quat::from_axis_angle(axis, angle.clamp(limit.twist[0], limit.twist[1])))
        .normalize()
}

use super::fk::valid as invertible;

fn uniform(scale: Vec3) -> bool {
    let a = scale.abs();
    (a.max_element() - a.min_element()) <= 1e-6 * a.max_element()
}

/// Requested owners and their record residuals, indexed in authored order.
pub(crate) type Misses = std::collections::HashMap<usize, Vec<Option<f32>>>;

/// `parent` is the evaluated world of the chain root's parent; `incoming` are
/// the joints' parent-local transforms at this sample and `rest` their rest
/// parent-local rotations (the joint-limit frames). The goal and pole are
/// world points. Output contains parent-local rotations.
fn solve(
    parent: Mat4,
    incoming: &[Transform],
    rest: &[Quat],
    target: Vec3,
    pole: Option<Vec3>,
    limits: &[Option<JointLimit>],
    weight: f32,
    miss: Option<&mut Option<f32>>,
) -> Option<Vec<Quat>> {
    let n = incoming.len();
    let tip = n - 1;
    if !(parent.is_finite() && invertible(Mat3::from_mat4(parent))) {
        return None;
    }
    let to_parent = parent.inverse();
    let world_target = target;
    let target = to_parent.transform_point3(target);
    let pole = pole.map(|p| to_parent.transform_point3(p));
    let local: Vec<_> = incoming
        .iter()
        .map(|t| Quat::from_array(t.resolved_rotation()).normalize())
        .collect();
    let scale: Vec<_> = incoming.iter().map(|t| Vec3::from_array(t.scale)).collect();
    // A joint's scale acts on its own link and on every link below it.
    if scale[..tip].iter().any(|&s| !invertible(Mat3::from_diagonal(s))) {
        return None;
    }
    // Link i, from joint i to joint i+1, in joint i's frame before its rotation.
    let bones: Vec<_> = (0..tip)
        .map(|i| scale[i] * Vec3::from_array(incoming[i + 1].translation))
        .collect();
    if bones.iter().any(|&b| unit(b).is_none()) {
        return None;
    }
    // A rotation of joint i changes the length of a later link only through a
    // nonuniform scale on an earlier joint. Then link lengths follow the pose.
    let rigid = scale[..tip.saturating_sub(1)].iter().all(|&s| uniform(s));
    // Affine links walk the full linear map (magnitudes included); the tip's
    // orientation frame walks rotations and scale signs alone (see `fk`).
    let frame = |a: Mat3, r: Quat, s: Vec3| a * Mat3::from_quat(r) * Mat3::from_diagonal(s);
    let signs: Vec<_> = incoming.iter().map(|t| super::fk::signs(t.scale)).collect();
    let root = Vec3::from_array(incoming[0].translation);
    let mut initial = vec![root];
    let mut incoming_linear = Mat3::IDENTITY;
    let mut incoming_frame = Mat3::IDENTITY;
    for i in 0..tip {
        initial.push(initial[i] + incoming_linear * (local[i] * bones[i]));
        incoming_linear = frame(incoming_linear, local[i], scale[i]);
        incoming_frame = frame(incoming_frame, local[i], signs[i]);
    }
    let links: Vec<_> = initial.windows(2).map(|w| w[1] - w[0]).collect();
    if links.iter().any(|&v| unit(v).is_none()) {
        return None;
    }
    let initial_lens: Vec<_> = links.iter().map(|v| v.length()).collect();
    let mut lens = initial_lens.clone();
    let rest_link = rest[0] * bones[0];
    let mut points = initial.clone();
    let axis = unit(target - root)
        .or_else(|| unit(initial[tip] - root))
        .or_else(|| unit(links[0]))
        .unwrap_or(Vec3::X);
    if n == 3 {
        let distance = (target - root)
            .length()
            .clamp((lens[0] - lens[1]).abs(), lens[0] + lens[1]);
        let along = if distance > 1e-7 {
            (distance * distance + (lens[0] - lens[1]) * (lens[0] + lens[1])) / (2. * distance)
        } else {
            0.
        };
        let bend = perpendicular(
            axis,
            &[pole.map_or(Vec3::ZERO, |p| p - root), links[0], rest_link],
        );
        points[1] = root + axis * along + bend * (lens[0] * lens[0] - along * along).max(0.).sqrt();
        points[2] = root + axis * distance;
    }
    // A straight chain aimed back along its own line has no bend direction.
    // Without a seed, both FABRIK traversals can stay on that line forever.
    if n > 3
        && (target - root).length() < lens.iter().sum::<f32>()
        && initial[tip].distance_squared(target) > 1e-12
        && links
            .iter()
            .all(|link| link.cross(axis).length_squared() < 1e-12 * link.length_squared())
    {
        let bend = perpendicular(axis, &[pole.map_or(Vec3::ZERO, |p| p - root), rest_link]);
        let amplitude = lens.iter().copied().fold(f32::INFINITY, f32::min);
        for (i, point) in points.iter_mut().enumerate().take(tip).skip(1) {
            *point += bend * amplitude * (std::f32::consts::PI * i as f32 / tip as f32).sin();
        }
    }
    let mut best = Vec::new();
    let mut best_error = f32::INFINITY;
    for iteration in 0..32 {
        if n != 3 || iteration != 0 {
            points[tip] = target;
            for i in (0..tip).rev() {
                let dir =
                    unit(points[i] - points[i + 1]).unwrap_or(-links[i] / initial_lens[i]);
                points[i] = points[i + 1] + dir * lens[i];
            }
        }
        points[0] = root;
        // Forward pass by ordinary FK: each joint turns its link onto the
        // desired direction as seen through the frame its ancestors give it.
        let mut solved = Mat3::IDENTITY;
        let mut solved_frame = Mat3::IDENTITY;
        let mut rotations = Vec::with_capacity(n);
        for i in 0..tip {
            let current = (local[i] * bones[i]).normalize();
            let desired = unit(solved.inverse() * (points[i + 1] - points[i])).unwrap_or(current);
            let mut r = (swing(current, desired) * local[i]).normalize();
            if let Some(limit) = &limits[i] {
                r = project(r, rest[i], limit);
            }
            let next = points[i] + solved * (r * bones[i]);
            lens[i] = next.distance(points[i]);
            points[i + 1] = next;
            solved = frame(solved, r, scale[i]);
            solved_frame = frame(solved_frame, r, signs[i]);
            rotations.push(r);
        }
        // Keep the tip's incoming orientation frame in the parent's space:
        // Q = Fsᵀ·Fi·R. Both frames carry the same scale signs, so Q is a
        // proper rotation, and magnitudes stretching the chain never turn it.
        let mut r = super::fk::proper(solved_frame.transpose() * incoming_frame)
            .map(|q| (q * local[tip]).normalize())?;
        if let Some(limit) = &limits[tip] {
            r = project(r, rest[tip], limit);
        }
        rotations.push(r);
        let error = points[tip].distance_squared(target);
        if error < best_error {
            best_error = error;
            best = rotations;
        }
        if error < 1e-12 || (rigid && n == 3 && limits.iter().all(Option::is_none)) {
            break;
        }
    }
    (best.len() == n).then(|| {
        if let Some(miss) = miss {
            // Walk FK with the selected full-weight rotations before mixing
            // them into the incoming pose. Rotation and scale of the tip
            // itself do not affect its origin.
            let tip_parent = incoming[..tip].iter().zip(&best).fold(
                parent,
                |world, (local, &rotation)| {
                    let solved = Transform { rotation: Some(rotation.to_array()), ..local.clone() };
                    world * super::fk::local_world(&solved, None)
                },
            );
            let tip_origin = tip_parent.transform_point3(incoming[tip].translation.into());
            let distance = tip_origin.distance(world_target);
            *miss = distance.is_finite().then_some(distance);
        }
        local
            .iter()
            .zip(best)
            .map(|(q, r)| q.slerp(r, weight.clamp(0., 1.)).normalize())
            .collect()
    })
}

#[derive(Clone, Debug)]
pub(crate) struct Record {
    pub index: usize,
    pub joints: Vec<usize>,
    /// Scene node indices, bound by the target plan once the complete scene
    /// name table exists, imported nodes included.
    pub goal: usize,
    pub pole: Option<usize>,
    pub limits: Vec<Option<JointLimit>>,
    label: String,
    warned: std::sync::Arc<std::sync::Once>,
    absent: std::sync::Arc<std::sync::Once>,
}

impl Record {
    pub fn bind(
        index: usize,
        character: &str,
        rig: &vork_scene::Rig,
        parent: impl Fn(usize) -> Option<usize>,
        joint: impl Fn(&str) -> anyhow::Result<usize>,
    ) -> anyhow::Result<Self> {
        use anyhow::{Context, ensure};
        ensure!(rig.ik.len() >= 3, "supply at least three contiguous joints");
        ensure!((0. ..=1.).contains(&rig.weight), "weight must be in [0,1]");
        let joints = rig
            .ik
            .iter()
            .map(|name| joint(name))
            .collect::<anyhow::Result<Vec<_>>>()?;
        ensure!(
            joints.windows(2).all(|w| parent(w[1]) == Some(w[0])),
            "list contiguous joints from root to tip"
        );
        let mut limits = vec![None; joints.len()];
        for (name, limit) in &rig.limits {
            let j = joint(name)?;
            let i = joints
                .iter()
                .position(|&b| b == j)
                .context("limit must name a joint in ik")?;
            ensure!(limits[i].is_none(), "duplicate limit on {name}");
            ensure!(
                (Vec3::from_array(limit.axis).length_squared() - 1.).abs() < 1e-4
                    && (0. ..=std::f32::consts::PI).contains(&limit.swing)
                    && limit.twist.iter().all(|v| v.is_finite())
                    && limit.twist[0] <= limit.twist[1],
                "limit {name}: supply a unit axis, swing in [0,pi] and an ordered twist interval"
            );
            limits[i] = Some(limit.clone());
        }
        Ok(Self {
            index,
            joints,
            limits,
            goal: usize::MAX,
            pole: None,
            label: format!(
                "{character} rig {:?}",
                rig.name.as_deref().unwrap_or("<unnamed>")
            ),
            warned: std::sync::Arc::new(std::sync::Once::new()),
            absent: std::sync::Arc::new(std::sync::Once::new()),
        })
    }

    /// The one solve both native and imported chains use. `parent` is the
    /// evaluated world of the chain root's parent at this sample. `None`
    /// leaves the incoming pose: zero weight, an absent goal or pole (rule 1),
    /// or a collapsed frame.
    pub fn solve(
        &self,
        parent: Mat4,
        incoming: &[Transform],
        rest: &[Quat],
        worlds: &[Mat4],
        absent: impl Fn(usize) -> bool,
        weight: f32,
        miss: Option<&mut Option<f32>>,
    ) -> Option<Vec<Quat>> {
        if weight <= 0. {
            return None;
        }
        if absent(self.goal) || self.pole.is_some_and(&absent) {
            self.absent.call_once(|| {
                crate::warnings::diagnostic(&format!(
                    "{}: goal or pole is absent at a sample; drew the incoming pose there",
                    self.label
                ))
            });
            return None;
        }
        let point = |i: usize| worlds[i].w_axis.truncate();
        let rotations = solve(
            parent,
            incoming,
            rest,
            point(self.goal),
            self.pole.map(point),
            &self.limits,
            weight,
            miss,
        );
        if rotations.is_none() {
            self.warned.call_once(|| {
                crate::warnings::diagnostic(&format!(
                    "{}: skipped IK; use nonzero links and nonzero scales on the chain and its ancestors",
                    self.label
                ))
            });
        }
        rotations
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solve(
        parent: Mat4,
        incoming: &[Transform],
        rest: &[Quat],
        target: Vec3,
        pole: Option<Vec3>,
        limits: &[Option<JointLimit>],
        weight: f32,
    ) -> Option<Vec<Quat>> {
        super::solve(parent, incoming, rest, target, pole, limits, weight, None)
    }

    fn trs(translation: Vec3, rotation: Quat, scale: Vec3) -> Transform {
        Transform {
            translation: translation.to_array(),
            rotation: Some(rotation.to_array()),
            scale: scale.to_array(),
        }
    }

    fn chain(count: usize) -> Vec<Transform> {
        (0..count)
            .map(|i| trs(if i == 0 { Vec3::ZERO } else { Vec3::X }, Quat::IDENTITY, Vec3::ONE))
            .collect()
    }

    fn rests(input: &[Transform]) -> Vec<Quat> {
        input.iter().map(|t| Quat::from_array(t.resolved_rotation())).collect()
    }

    /// The tip's world matrix by ordinary matrix FK, independent of the solver.
    fn fk(parent: Mat4, input: &[Transform], locals: &[Quat]) -> Mat4 {
        input.iter().zip(locals).fold(parent, |world, (t, q)| {
            let mut t = t.clone();
            t.rotation = Some(q.to_array());
            world * t.matrix()
        })
    }

    #[test]
    fn two_bone_clamps_both_radii_keeps_pole_side_and_tip_orientation() {
        let mut input = chain(3);
        input[2] = trs(Vec3::X * 2., Quat::from_rotation_x(0.4), Vec3::ONE);
        for (target, expected) in [
            (Vec3::X * 2., Vec3::X * 2.),
            (Vec3::ZERO, Vec3::X),
            (Vec3::X * 10., Vec3::X * 3.),
        ] {
            let q = solve(
                Mat4::IDENTITY,
                &input,
                &rests(&input),
                target,
                Some(Vec3::Y),
                &[None, None, None],
                1.,
            )
            .unwrap();
            let tip = fk(Mat4::IDENTITY, &input, &q);
            assert!(tip.w_axis.truncate().distance(expected) < 1e-4, "{tip:?}");
            let rotation = Quat::from_mat4(&tip);
            assert!(rotation.angle_between(Quat::from_rotation_x(0.4)) < 0.001);
            assert!((q[0] * Vec3::X).y >= -1e-5);
        }
    }

    #[test]
    fn tip_twist_limit_projects_preserved_rotation_before_blending() {
        let rest = chain(3);
        let mut incoming = rest.clone();
        incoming[2].rotation = Some(Quat::from_rotation_x(0.8).to_array());
        let limits = [
            None,
            None,
            Some(JointLimit {
                axis: Vec3::X.to_array(),
                swing: 0.,
                twist: [-0.2, 0.2],
            }),
        ];
        for (weight, expected) in [(1., 0.2), (0.5, 0.5)] {
            let locals = solve(
                Mat4::IDENTITY,
                &incoming,
                &rests(&rest),
                Vec3::X * 2.,
                None,
                &limits,
                weight,
            )
            .unwrap();
            let tip = fk(Mat4::IDENTITY, &incoming, &locals);
            assert!(tip.w_axis.truncate().distance(Vec3::X * 2.) < 1e-5);
            assert!(Quat::from_mat4(&tip).angle_between(Quat::from_rotation_x(expected)) < 0.001);
        }
    }

    #[test]
    fn straight_fabrik_chain_bends_toward_the_pole_for_an_interior_goal() {
        let input = chain(5);
        let goal = Vec3::X * 2.3;
        let locals = solve(
            Mat4::IDENTITY,
            &input,
            &rests(&input),
            goal,
            Some(Vec3::NEG_Y),
            &[None, None, None, None, None],
            1.,
        )
        .unwrap();
        assert!(fk(Mat4::IDENTITY, &input, &locals).w_axis.truncate().distance(goal) < 1e-4);
        assert!((locals[0] * Vec3::X).y < 0.);
    }

    #[test]
    fn fabrik_reaches_and_projects_rest_relative_limits() {
        let input = chain(5);
        let goal = Vec3::new(2., 1., 0.);
        let mut limits = vec![None; 5];
        for constrained in [false, true] {
            if constrained {
                limits[0] = Some(JointLimit {
                    axis: Vec3::X.to_array(),
                    swing: 0.,
                    twist: [0., 0.],
                });
            }
            let q = solve(Mat4::IDENTITY, &input, &rests(&input), goal, None, &limits, 1.)
                .unwrap();
            assert!(fk(Mat4::IDENTITY, &input, &q).w_axis.truncate().distance(goal) < 1e-4);
            if constrained {
                assert!(q[0].angle_between(Quat::IDENTITY) < 0.001);
            }
        }
    }

    #[test]
    fn nonuniform_and_sheared_ancestors_reach_exactly_by_matrix_fk() {
        let shear = Mat4::from_cols(
            glam::vec4(1., 0., 0., 0.),
            glam::vec4(0.4, 1., 0., 0.),
            glam::vec4(0., 0.3, 1., 0.),
            glam::Vec4::W,
        );
        let parents = [
            Mat4::from_scale(Vec3::new(2., 1., 1.)),
            Mat4::from_scale_rotation_translation(
                Vec3::new(0.5, 1.7, 1.2),
                Quat::from_euler(glam::EulerRot::XYZ, 0.4, -0.3, 0.8),
                Vec3::new(1., 2., 3.),
            ) * shear,
        ];
        for parent in parents {
            for count in [3, 5] {
                let input = chain(count);
                // A goal inside the chain's reach as seen from the parent.
                let goal = parent.transform_point3(Vec3::new(0.9, 1.1, 0.4));
                let pole = parent.transform_point3(Vec3::new(0., 0., 3.));
                let q = solve(parent, &input, &rests(&input), goal, Some(pole), &vec![None; count], 1.)
                    .unwrap();
                let tip = fk(parent, &input, &q).w_axis.truncate();
                assert!(tip.distance(goal) < 1e-4 * goal.length().max(1.), "{count}: {tip} vs {goal}");
                if count == 3 {
                    // The parent-space bend plane holds the pole: the knee bends toward it.
                    let knee = fk(parent, &input[..2], &q[..2]).w_axis.truncate();
                    let local = parent.inverse().transform_point3(knee);
                    assert!(local.z > 0., "knee {local}");
                }
            }
        }
    }

    #[test]
    fn nonuniform_scale_inside_the_chain_is_solved_by_true_fk() {
        let mut input = chain(4);
        input[0].scale = [1., 1.8, 0.6];
        input[1].scale = [1.3, 0.7, 1.];
        let goal = Vec3::new(1.2, 1.4, 0.2);
        let q = solve(Mat4::IDENTITY, &input, &rests(&input), goal, None, &[None, None, None, None], 1.)
            .unwrap();
        let tip = fk(Mat4::IDENTITY, &input, &q).w_axis.truncate();
        assert!(tip.distance(goal) < 1e-3, "tip {tip}");
    }

    #[test]
    fn a_free_tip_keeps_its_incoming_orientation_frame_under_signed_anisotropic_stretch() {
        // Design witness (audit 330 item 4): free tip, full weight, matching
        // parity. Unequal and signed magnitudes inside the chain stretch and
        // shear its links; the tip's orientation frame (rotations and scale
        // signs alone) still matches the incoming one, where the polar factor
        // of the affine maps turned it. The first two chains keep their link
        // lengths (uniform scale above the tip's parent, unequal scale on the
        // tip's parent itself), so the goal is reached exactly; on the others
        // link lengths follow the pose, and the solve only has to get closer.
        let mut failures = Vec::new();
        for (scales, rigid) in [
            ([[1., 1., 1.], [1., 1., 1.], [1.6, 0.5, 1.2]], true),
            ([[-1.5, -1.5, -1.5], [0.8, 0.8, 0.8], [-1.6, 0.5, 1.2]], true),
            ([[1., 1.8, 0.6], [1.3, 0.7, 1.], [1., 1., 1.]], false),
            ([[-1., 1.8, 0.6], [1.3, -0.7, 1.], [2., 1., -1.]], false),
            ([[1., -2., -0.5], [-1.3, 0.7, 3.], [1., 1., 1.]], false),
        ] {
            let mut input = chain(4);
            for (joint, scale) in input.iter_mut().zip(scales) {
                joint.scale = scale;
            }
            input[1].rotation = Some(Quat::from_rotation_z(0.6).to_array());
            input[2].rotation = Some(Quat::from_rotation_y(-0.3).to_array());
            input[3].rotation = Some(Quat::from_euler(glam::EulerRot::XYZ, 0.3, 0.9, -0.4).to_array());
            let start = fk(Mat4::IDENTITY, &input, &rests(&input)).w_axis.truncate();
            let goal = start + Vec3::new(0.1, -0.1, 0.05);
            let Some(q) = solve(Mat4::IDENTITY, &input, &rests(&input), goal, None, &[None, None, None, None], 1.)
            else {
                failures.push(format!("{scales:?}: no solve"));
                continue;
            };
            let frame = |rotations: &[Quat]| {
                input.iter().zip(rotations).fold(Mat3::IDENTITY, |f, (t, r)| {
                    f * Mat3::from_quat(*r) * Mat3::from_diagonal(crate::animation::fk::signs(t.scale))
                })
            };
            let incoming = frame(&rests(&input));
            let solved = frame(&q);
            if !solved.abs_diff_eq(incoming, 1e-4) {
                failures.push(format!("{scales:?}: tip frame {solved} vs {incoming}"));
            }
            let tip = fk(Mat4::IDENTITY, &input, &q).w_axis.truncate();
            let reached = if rigid { tip.distance(goal) < 1e-3 } else { tip.distance(goal) < start.distance(goal) };
            if !reached {
                failures.push(format!("{scales:?}: tip {tip} vs goal {goal} from {start}"));
            }
        }
        assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
    }

    #[test]
    fn collapsed_frames_have_no_solve() {
        let input = chain(3);
        let goal = Vec3::new(1., 1., 0.);
        let none = [None, None, None];
        assert!(solve(Mat4::from_scale(Vec3::new(1., 0., 1.)), &input, &rests(&input), goal, None, &none, 1.).is_none());
        let mut collapsed = input.clone();
        collapsed[0].scale = [0., 0., 0.];
        assert!(solve(Mat4::IDENTITY, &collapsed, &rests(&input), goal, None, &none, 1.).is_none());
        // The tip's own scale moves no link.
        let mut tip = input.clone();
        tip[2].scale = [0., 0., 0.];
        let q = solve(Mat4::IDENTITY, &tip, &rests(&input), goal, None, &none, 1.).unwrap();
        assert!(fk(Mat4::IDENTITY, &tip, &q).w_axis.truncate().distance(goal) < 1e-4);
    }
}
