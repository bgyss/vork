//! A bounded CPU check at the initial scene pose, while decoded triangles
//! are still available. A room's inward walls or cavity do not contain solid
//! material: an oriented ray crossing counts entrances against exits.
use crate::{
    Object,
    animation::Plan,
    constants::RAY_CAMERA,
    geometry,
    install::{Draw, EvalNode, MeshRoot},
    materials::Material,
};
use glam::{DVec3, Vec3};
use serde_json::json;
use std::collections::BTreeMap;

// Bound triangle work, including the edge map, on heavy imported scenes.
const TRIANGLE_BUDGET: usize = 250_000;
// Limit placement tests even when every local bounding box misses.
const PLACEMENT_BUDGET: usize = 16_384;
const DIRECTIONS: [DVec3; 3] = [
    DVec3::new(1., 0.31, -0.47),
    DVec3::new(-0.37, 1., 0.19),
    DVec3::new(0.23, -0.41, 1.),
];

#[derive(Clone)]
pub(crate) struct Obstruction {
    pub(crate) request: vork_time::Request,
    camera: String,
    mesh: String,
}

impl Obstruction {
    pub(crate) fn warn_inside(&self) {
        crate::warnings::dropped(
            "camera_inside_mesh",
            json!({"camera":self.camera,"mesh":self.mesh}),
            format!(
                "Camera {:?} appears to be inside solid mesh {:?}. Move the camera outside the mesh if the view is obstructed.",
                self.camera, self.mesh
            ),
        );
    }
}

struct Mesh<'a> {
    lo: Vec3,
    hi: Vec3,
    draws: Vec<&'a Draw>,
}

#[derive(Default)]
pub(crate) struct Obstructions {
    time: Option<vork_time::Request>,
    hits: BTreeMap<usize, Option<Obstruction>>,
}

impl Obstructions {
    pub(crate) fn covers(&self, camera: usize, request: &vork_time::Request) -> bool {
        self.hits.contains_key(&camera) && self.time.as_ref().is_none_or(|time| time == request)
    }

    pub(crate) fn get(&self, camera: usize, request: &vork_time::Request) -> Option<Obstruction> {
        if !self.covers(camera, request) { return None; }
        let mut hit = self.hits[&camera].clone()?;
        hit.request = request.clone();
        Some(hit)
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn detect_views(
    scene: &vork_scene::Scene,
    nodes: &[EvalNode],
    cameras: impl IntoIterator<Item = usize>,
    draws: &[Draw],
    roots: &[MeshRoot],
    objects: &[Object],
    materials: &[Material],
    included: Option<&[bool]>,
    animation: &Plan,
    request: &vork_time::Request,
    fixed_visibility: bool,
) -> Obstructions {
    let moving = animation.has_clocks() || !scene.animation.is_empty()
        || roots.iter().any(|root| root.imported_pose.is_some());
    let mut meshes = BTreeMap::new();
    for draw in draws.iter().filter(|_| fixed_visibility) {
        if draw.instances.is_empty() {
            continue;
        }
        let root = &roots[draw.instances.start as usize];
        if included.is_some_and(|included| !included[root.node]) {
            continue;
        }
        let mesh = meshes
            .entry((root.node, draw.gltf_path.as_slice()))
            .or_insert_with(|| Mesh {
                lo: Vec3::splat(f32::INFINITY),
                hi: Vec3::splat(f32::NEG_INFINITY),
                draws: Vec::new(),
            });
        mesh.lo = mesh.lo.min(draw.bounds.0);
        mesh.hi = mesh.hi.max(draw.bounds.1);
        mesh.draws.push(draw);
    }
    let mut remaining = TRIANGLE_BUDGET;
    let mut placements = PLACEMENT_BUDGET;
    let mut hits = BTreeMap::new();
    for (index, camera) in cameras.into_iter().enumerate() {
        let mut complete = true;
        let hit = detect(scene, nodes, camera, &meshes, roots, objects, materials, animation,
            request, &mut remaining, &mut placements, &mut complete);
        // The selected view received the full bounded check. An alternative
        // skipped through exhaustion must get that check when selected.
        if index == 0 || complete || hit.is_some() {
            hits.insert(camera, hit);
        }
    }
    Obstructions { time: (moving && fixed_visibility).then(|| request.clone()), hits }
}

#[allow(clippy::too_many_arguments)]
fn detect(
    scene: &vork_scene::Scene,
    nodes: &[EvalNode],
    camera: usize,
    meshes: &BTreeMap<(usize, &[(usize, String)]), Mesh<'_>>,
    roots: &[MeshRoot],
    objects: &[Object],
    materials: &[Material],
    animation: &Plan,
    request: &vork_time::Request,
    remaining: &mut usize,
    placements: &mut usize,
    complete: &mut bool,
) -> Option<Obstruction> {
    // A programmed camera can place its rays away from the node's origin.
    if !nodes[camera].camera.as_ref().is_some_and(|camera| camera.standard_camera) {
        return None;
    }
    let eye = nodes[camera].world.w_axis.truncate();
    for (&(node, imported), mesh) in meshes {
        if crate::compute::places_instances(scene, &nodes[node].node) {
            continue;
        }
        let ranges = mesh
            .draws
            .iter()
            .map(|&draw| {
                let material = &materials[draw.material];
                if draw.evaluated() || material.may_filter_connection() || material.medium_boundary {
                    return None;
                }
                let geometry = draw
                    .exit_geometry
                    .as_ref()
                    .filter(|g| g.point_centers.is_empty())?;
                let start = draw.primitive_start as usize * 3;
                Some((
                    geometry,
                    geometry.indices.get(start..start + draw.count as usize)?,
                ))
            })
            .collect::<Option<Vec<_>>>();
        let Some(ranges) = ranges else { continue };
        let count: usize = ranges.iter().map(|(_, indices)| indices.len() / 3).sum();
        if count > *remaining && count <= TRIANGLE_BUDGET { *complete = false; }
        if count == 0 || count > *remaining {
            continue;
        }
        let triangles = || {
            ranges.iter().flat_map(|(geometry, indices)| {
                indices
                    .chunks_exact(3)
                    .map(|t| [t[0], t[1], t[2]].map(|i| geometry.vertices[i as usize].POSITION))
            })
        };
        // Draws for a mesh share instance order. Confirm the matching rows
        // before treating their triangle ranges as one shell.
        for (offset, row) in mesh.draws[0].instances.clone().enumerate() {
            if *placements == 0 {
                *complete = false;
                return None;
            }
            *placements -= 1;
            let row = row as usize;
            let model = objects[row].model;
            let local_eye = model.inverse().transform_point3(eye);
            if !local_eye.cmpgt(mesh.lo).all() || !local_eye.cmplt(mesh.hi).all() {
                continue;
            }
            let instance = roots[row].instance_index;
            if !mesh.draws.iter().all(|draw| {
                let Some(row) = draw.instances.clone().nth(offset).map(|row| row as usize) else {
                    return false;
                };
                roots[row].instance_index == instance
                    && objects[row].model == model
                    && objects[row].metadata[1] & RAY_CAMERA != 0
            }) {
                continue;
            }
            if count > *remaining {
                *complete = false;
                break;
            }
            *remaining -= count;
            if !inside(local_eye.as_dvec3(), triangles) {
                continue;
            }
            // Static object masks do not include rule 1 node presence.
            if !animation
                .node_present_at_offset(request, node, roots[row].time_offset)
                .unwrap_or(false)
            {
                continue;
            }
            let mut name = nodes[node].node.name.clone();
            if let Some((index, imported_name)) = imported.last() {
                if imported_name.is_empty() {
                    name.push_str(&format!("/node {index}"));
                } else {
                    name.push_str(&format!("/{imported_name}"));
                }
            }
            if let Some(index) = instance {
                name.push_str(&format!(" (instance {index})"));
            }
            return Some(Obstruction {
                camera: nodes[camera].node.name.clone(),
                mesh: name,
                request: request.clone(),
            });
        }
    }
    None
}

fn inside<I: Iterator<Item = [[f32; 3]; 3]>>(eye: DVec3, triangles: impl Fn() -> I) -> bool {
    let mut winding = [0i64; DIRECTIONS.len()];
    for triangle in triangles() {
        let [a, b, c] = triangle.map(|p| Vec3::from(p).as_dvec3());
        let ab = b - a;
        let ac = c - a;
        let offset = eye - a;
        for (direction, winding) in DIRECTIONS.into_iter().zip(&mut winding) {
            let cross = direction.cross(ac);
            let det = ab.dot(cross);
            if det == 0. {
                continue;
            }
            let u = offset.dot(cross) / det;
            let q = offset.cross(ab);
            let v = direction.dot(q) / det;
            let w = 1. - u - v;
            let distance = ac.dot(q) / det;
            if u < 0. || v < 0. || w < 0. || distance < 0. {
                continue;
            }
            // Ambiguous edge hits are insufficient evidence for a warning.
            if u.min(v).min(w) < 1e-9 || distance == 0. {
                return false;
            }
            *winding += if det < 0. { 1 } else { -1 };
        }
    }
    if winding.iter().any(|&crossings| crossings != 1) {
        return false;
    }
    let (edges, collapsed) =
        geometry::triangle_edge_uses(triangles().map(|t| t.map(geometry::weld_key)));
    !collapsed && edges.values().all(|&uses| uses == (2, 0))
}

/// Uses the existing final-colour reduction. Alpha weighting alone could
/// mistake a tiny covered region of an otherwise transparent frame for black.
pub(crate) fn warn_frame(
    exposure: Option<crate::Exposure>,
    frame: u32,
    request: &vork_time::Request,
    obstruction: Option<&Obstruction>,
) -> bool {
    let obstruction = obstruction.filter(|hit| hit.request == *request);
    let Some(exposure) = exposure else {
        // Float-only colour output has no display reduction. Report a proven
        // obstruction without treating scene-linear values as display luma.
        if let Some(hit) = obstruction {
            hit.warn_inside();
            return true;
        }
        return false;
    };
    let black_area = exposure.coverage * exposure.near_black;
    if !black_area.is_finite() || black_area < 0.99 {
        return false;
    }
    let share = black_area * 100.;
    let (mesh, cause) = if let Some(hit) = obstruction {
        (
            Some(hit.mesh.as_str()),
            format!(
                "Camera {:?} appears to be inside solid mesh {:?}. Try moving the camera outside the mesh.",
                hit.camera, hit.mesh
            ),
        )
    } else {
        (
            None,
            "Check the camera view, lighting, and exposure.".into(),
        )
    };
    crate::warnings::dropped(
        "near_black_frame",
        json!({"frame":frame,"near_black":exposure.near_black,"coverage":exposure.coverage,"mesh":mesh}),
        format!("Frame {frame} is almost entirely black ({share:.1}% near-black). {cause}"),
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_closed_outward_shells_contain_solid_material() {
        let vertices = [[0., 0., 0.], [4., 0., 0.], [0., 4., 0.], [0., 0., 4.]];
        let shell = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]]
            .map(|face| face.map(|index| vertices[index]));
        let eye = DVec3::new(0.74, 0.81, 0.85);
        assert!(inside(eye, || shell.into_iter()));
        assert!(!inside(eye, || shell.into_iter().skip(1)));

        let inward = shell.map(|[a, b, c]| [a, c, b]);
        assert!(!inside(eye, || inward.into_iter()));
        let cavity = inward.map(|face| face.map(|p| p.map(|v| (v + 2.) * 0.25)));
        assert!(!inside(eye, || shell.into_iter().chain(cavity)));
    }
}
