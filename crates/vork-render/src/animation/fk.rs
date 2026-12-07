//! The one forward-kinematics pass (docs/design/rig-transforms.md).
//!
//! A pose owns each joint's parent-local translation T, unit quaternion R and
//! signed scale, split into the diagonal of its signs D and of its magnitudes
//! M. One parent-first walk derives two quantities from those same locals:
//!
//! - the affine world W = Wp·T·R·D·M, read for points, the directions of actual
//!   links, displacements, geometry and skin palettes;
//! - the signed orientation frame F = Fp·R·D, read for joint axes, reference
//!   rotations and orientation constraints.
//!
//! Magnitudes stay in the ordered affine product, so stretch followed by a
//! child turn shears W exactly. F is orthogonal and can be left-handed. No
//! rotation is ever read back from W: its columns stretch and shear, and two
//! negative scales pass for a half-turn.
//!
//! An imported local whose matrix no translation, rotation and signed scale
//! can express (irreducible shear, or a collapsed axis) keeps that matrix for
//! W exactly; its canonical channels give F, and edits that would rewrite
//! those channels are refused by the caller, naming the joint.
use glam::{Mat3, Mat4, Quat, Vec3};
use vork_scene::Transform;

/// The diagonal D of a scale's signs. Zero counts as positive: a collapsed
/// axis collapses W, never F.
pub(crate) fn signs(scale: [f32; 3]) -> Vec3 {
    Vec3::from_array(scale.map(|s| if s < 0. { -1. } else { 1. }))
}

/// A local's orientation step R·D. Magnitudes stretch; they never turn.
pub(crate) fn local_frame(local: &Transform) -> Mat3 {
    Mat3::from_quat(Quat::from_array(local.resolved_rotation()).normalize())
        * Mat3::from_diagonal(signs(local.scale))
}

/// A local's affine step T·R·D·M, or the imported matrix it cannot express.
pub(crate) fn local_world(local: &Transform, exact: Option<&Mat4>) -> Mat4 {
    exact.copied().unwrap_or_else(|| local.matrix())
}

/// One joint below `parent` (the identity at a root).
pub(crate) fn child(parent: Option<(Mat4, Mat3)>, local: &Transform, exact: Option<&Mat4>) -> (Mat4, Mat3) {
    let (world, frame) = parent.unwrap_or((Mat4::IDENTITY, Mat3::IDENTITY));
    (world * local_world(local, exact), frame * local_frame(local))
}

/// Worlds W and orientation frames F of every joint, parents first. The
/// hierarchy has already been checked for cycles.
pub(crate) fn walk(
    parents: &[Option<usize>],
    locals: &[Transform],
    exact: impl Fn(usize) -> Option<Mat4>,
) -> (Vec<Mat4>, Vec<Mat3>) {
    let n = locals.len();
    let mut worlds = vec![Mat4::IDENTITY; n];
    let mut frames = vec![Mat3::IDENTITY; n];
    let mut visited = vec![false; n];
    let mut pending = Vec::new();
    for index in 0..n {
        let mut next = Some(index);
        while let Some(node) = next.filter(|&node| !visited[node]) {
            pending.push(node);
            next = parents[node];
        }
        while let Some(node) = pending.pop() {
            (worlds[node], frames[node]) = child(
                parents[node].map(|p| (worlds[p], frames[p])),
                &locals[node],
                exact(node).as_ref(),
            );
            visited[node] = true;
        }
    }
    (worlds, frames)
}

/// A linear map that keeps a measurable volume: finite and nonsingular. Zero
/// or vanishing scale collapses it, and no direction inside it survives.
pub(crate) fn valid(m: Mat3) -> bool {
    let volume = m.x_axis.length() * m.y_axis.length() * m.z_axis.length();
    m.is_finite() && volume > 0. && volume.is_finite() && m.determinant().abs() > 1e-6 * volume
}

/// The rotation of an orthogonal frame, or `None` for a reflection: a parity
/// mismatch that only a scale edit, never a rotation, can satisfy.
pub(crate) fn proper(frame: Mat3) -> Option<Quat> {
    (frame.is_finite() && frame.determinant() > 0.).then(|| Quat::from_mat3(&frame).normalize())
}

/// The local rotation Q = Fpᵀ·G·D that gives a joint with local `scale` the
/// orientation frame `desired` below the orientation frame `parent`; `None`
/// on a parity mismatch.
pub(crate) fn rotation_for(parent: Mat3, desired: Mat3, scale: [f32; 3]) -> Option<Quat> {
    proper(parent.transpose() * desired * Mat3::from_diagonal(signs(scale)))
}

/// An imported local: canonical channels, and the exact matrix when the
/// channels cannot express it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Imported {
    pub local: Transform,
    pub exact: Option<Mat4>,
}

/// A glTF node's local. Explicit TRS is kept verbatim; a matrix is
/// canonicalized once, here, for binding, playback and ask alike.
pub(crate) fn gltf_local(node: &gltf::Node) -> Imported {
    match node.transform() {
        gltf::scene::Transform::Decomposed { translation, rotation, scale } => Imported {
            local: Transform { translation, rotation: Some(rotation), scale },
            exact: None,
        },
        gltf::scene::Transform::Matrix { matrix } => canonical(Mat4::from_cols_array_2d(&matrix)),
    }
}

/// Canonical channels of a matrix-only local: column lengths for magnitudes,
/// odd parity on X, and the rotation that reconstructs the matrix. A local
/// that does not reconstruct (shear, a collapsed or non-finite axis) keeps
/// its matrix exactly; its channels then carry the nearest orientation, by
/// Gram–Schmidt from X, for F alone.
pub(crate) fn canonical(m: Mat4) -> Imported {
    let linear = Mat3::from_mat4(m);
    let mut scale = Vec3::new(linear.x_axis.length(), linear.y_axis.length(), linear.z_axis.length());
    if linear.determinant() < 0. {
        scale.x = -scale.x;
    }
    let columns = [linear.x_axis, linear.y_axis, linear.z_axis];
    let units: Vec<Vec3> = (0..3).map(|i| columns[i] / scale[i]).collect();
    let x = units[0].try_normalize();
    let y = x.and_then(|x| (units[1] - x * x.dot(units[1])).try_normalize());
    let rotation = match (x, y) {
        (Some(x), Some(y)) => Quat::from_mat3(&Mat3::from_cols(x, y, x.cross(y))).normalize(),
        _ => Quat::IDENTITY,
    };
    let local = Transform {
        translation: m.w_axis.truncate().to_array(),
        rotation: Some(rotation.to_array()),
        scale: scale.to_array(),
    };
    let exact = !(m.is_finite()
        && valid(linear)
        && reconstructs(local.matrix(), m)
        && m.row(3).abs_diff_eq(glam::Vec4::W, 0.));
    Imported { local, exact: exact.then_some(m) }
}

/// Whether `rebuilt` reproduces the affine `source`, each basis column and
/// the translation measured at its own scale. One tolerance from the longest
/// column would pass a unit shear beside a large stretch on another axis.
fn reconstructs(rebuilt: Mat4, source: Mat4) -> bool {
    (0..4).all(|i| {
        let (a, b) = (rebuilt.col(i).truncate(), source.col(i).truncate());
        let length = if i == 3 { b.length().max(1.) } else { b.length() };
        (a - b).abs().max_element() <= 8e-5 * length
    })
}

/// The refusal for an edit of a joint whose imported local only a matrix can
/// express: the edit would rewrite its channels and silently drop the shear.
pub(crate) fn exact_edit(joint: &str, edit: &str) -> String {
    format!(
        "{edit}: imported joint {joint:?} has a local matrix with shear or a collapsed axis that translation, rotation and scale cannot express, so editing it would drop that shear; bake the joint's transform into the asset, or edit a joint above or below it"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trs(t: [f32; 3], r: Quat, s: [f32; 3]) -> Transform {
        Transform { translation: t, rotation: Some(r.to_array()), scale: s }
    }

    #[test]
    fn worlds_and_frames_come_from_the_same_locals() {
        // Root mirrored and stretched, a turned child, a grandchild: W is the
        // ordered affine product (sheared), F the product of R·D alone.
        let locals = [
            trs([1., 0., 0.], Quat::from_rotation_y(0.3), [-4., 1., 0.5]),
            trs([0., 2., 0.], Quat::from_rotation_z(0.5), [1., -2., 1.]),
            trs([0.3, 0., 1.], Quat::from_rotation_x(0.2), [1., 1., 1.]),
        ];
        let parents = [None, Some(0), Some(1)];
        let (worlds, frames) = walk(&parents, &locals, |_| None);
        let w = locals[0].matrix() * locals[1].matrix() * locals[2].matrix();
        assert!(worlds[2].abs_diff_eq(w, 1e-5));
        let f = local_frame(&locals[0]) * local_frame(&locals[1]) * local_frame(&locals[2]);
        assert!(frames[2].abs_diff_eq(f, 1e-6));
        // F is orthogonal and carries the parity of W.
        assert!((frames[2] * frames[2].transpose()).abs_diff_eq(Mat3::IDENTITY, 1e-5));
        assert_eq!(frames[2].determinant().signum(), worlds[2].determinant().signum());
        // W is sheared: no rotation times scale reproduces it.
        let linear = Mat3::from_mat4(worlds[2]);
        assert!(linear.x_axis.normalize().dot(linear.y_axis.normalize()).abs() > 1e-3);
    }

    #[test]
    fn a_frame_writes_back_only_with_matching_parity() {
        let parent = Mat3::from_quat(Quat::from_rotation_x(0.4)) * Mat3::from_diagonal(Vec3::new(-1., 1., 1.));
        let q = Quat::from_rotation_z(0.7);
        for scale in [[1., 1., 1.], [-2., 1., 1.], [1., -0.5, -3.]] {
            let desired = parent * Mat3::from_quat(q) * Mat3::from_diagonal(signs(scale));
            let got = rotation_for(parent, desired, scale).expect("same parity");
            assert!(got.angle_between(q) < 1e-5, "{scale:?}: {got}");
            // A mirror of the desired frame is no rotation.
            let mirrored = desired * Mat3::from_diagonal(Vec3::new(1., -1., 1.));
            assert!(rotation_for(parent, mirrored, scale).is_none(), "{scale:?}");
        }
    }

    #[test]
    fn matrix_locals_canonicalize_with_odd_parity_on_x_and_keep_shear_exactly() {
        let q = Quat::from_euler(glam::EulerRot::XYZ, 0.3, -0.2, 0.9);
        for scale in [[1., 1., 1.], [2., 0.5, 3.], [1., -1., 1.], [-2., -1., -0.5], [1., 1., -4.]] {
            let m = Mat4::from_scale_rotation_translation(scale.into(), q, Vec3::new(1., 2., 3.));
            let imported = canonical(m);
            assert!(imported.exact.is_none(), "{scale:?}");
            assert!(imported.local.matrix().abs_diff_eq(m, 1e-5), "{scale:?}");
            let s = imported.local.scale;
            let negative = scale.iter().filter(|v| **v < 0.).count() % 2 == 1;
            assert_eq!(s[0] < 0., negative, "{scale:?} -> {s:?}");
            assert!(s[1] > 0. && s[2] > 0., "{scale:?} -> {s:?}");
        }
        // Shear and collapse keep the matrix; the walk reproduces it exactly.
        let shear = Mat4::from_cols(
            glam::vec4(1., 0., 0., 0.),
            glam::vec4(0.5, 1., 0., 0.),
            glam::vec4(0., 0., 1., 0.),
            glam::vec4(0., 1., 0., 1.),
        );
        // Audit 366-8: a unit shear on Y beside a large stretch on X.
        let stretched = Mat4::from_cols(
            glam::vec4(100000., 0., 0., 0.),
            glam::vec4(1., 1., 0., 0.),
            glam::vec4(0., 0., 1., 0.),
            glam::Vec4::W,
        );
        for m in [shear, stretched, Mat4::from_scale(Vec3::new(1., 0., 1.))] {
            let imported = canonical(m);
            assert_eq!(imported.exact, Some(m));
            let (worlds, frames) = walk(&[None], std::slice::from_ref(&imported.local), |_| imported.exact);
            assert_eq!(worlds[0], m);
            assert!((frames[0] * frames[0].transpose()).abs_diff_eq(Mat3::IDENTITY, 1e-5));
        }
    }
}
