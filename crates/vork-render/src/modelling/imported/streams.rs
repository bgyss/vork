//! Final output ranges for selected glTF primitives. A primitive without
//! authored normals expands its indexed corners into flat-shaded vertices.
use super::*;
use gltf::mesh::Semantic;
use vork_std::modelling::{Channels, MissingChannels};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Normal,
    Tangent,
    TexCoord(u32),
    Color(u32),
}
impl Key {
    fn semantic(self) -> Semantic {
        match self {
            Self::Normal => Semantic::Normals,
            Self::Tangent => Semantic::Tangents,
            Self::TexCoord(s) => Semantic::TexCoords(s),
            Self::Color(s) => Semantic::Colors(s),
        }
    }
    fn width(self) -> usize {
        match self {
            Self::Normal => 3,
            Self::TexCoord(_) => 2,
            _ => 4,
        }
    }
    fn missing(self, p: &gltf::Primitive<'_>) -> bool {
        self != Self::Normal
            && p.get(&self.semantic()).is_none()
            && !(self == Self::Tangent && p.get(&Semantic::TexCoords(0)).is_some())
    }
}

fn keys<'a>(p: &'a gltf::Primitive<'_>) -> impl Iterator<Item = Key> + 'a {
    p.attributes().filter_map(|(key, _)| match key {
        Semantic::Tangents => Some(Key::Tangent),
        Semantic::TexCoords(s) => Some(Key::TexCoord(s)),
        Semantic::Colors(s) => Some(Key::Color(s)),
        _ => None,
    })
}

struct Range {
    positions: usize,
    vertices: usize,
    indices: usize,
    faces: usize,
    flat: bool,
}
impl Range {
    fn for_primitive(p: &gltf::Primitive<'_>) -> Result<Self> {
        let positions = p
            .get(&Semantic::Positions)
            .context("mesh missing POSITION")?
            .count();
        let indices = p.indices().map_or(positions, |accessor| accessor.count());
        let flat = p.get(&Semantic::Normals).is_none();
        let faces = import::triangle_count(p.mode(), indices)?;
        let vertices = if flat {
            faces.checked_mul(3).context("imported vertex count overflow")?
        } else {
            positions
        };
        Ok(Self {
            positions,
            indices,
            faces,
            vertices,
            flat,
        })
    }
}

pub(super) fn mesh<'a>(
    source: gltf::Mesh<'_>,
    matrix: DMat4,
    buffers: &[gltf::buffer::Data],
    room: &'a Budget,
) -> Result<OwnedMesh<'a>> {
    let triangles = || source.primitives().filter(import::is_triangle_primitive);
    let mut materials = room.buffer("imported operand materials", triangles().count())?;
    let mut vertices = 0usize;
    let mut faces = 0usize;
    let mut key_count = 1usize;
    for primitive in triangles() {
        let range = Range::for_primitive(&primitive)?;
        vertices = vertices
            .checked_add(range.vertices)
            .context("imported vertex count overflow")?;
        faces = faces
            .checked_add(range.faces)
            .context("imported face count overflow")?;
        key_count = key_count
            .checked_add(keys(&primitive).count())
            .context("imported channel count overflow")?;
        materials.push(material_slot(&primitive));
    }
    u32::try_from(vertices).context("imported operand exceeds the index limit")?;
    materials.sort_unstable();
    materials.dedup();
    let slot = |p: &gltf::Primitive<'_>| materials.binary_search(&material_slot(p)).unwrap();
    let mut all = room.buffer("imported operand channel selection", key_count)?;
    all.push(Key::Normal);
    for p in triangles() {
        all.extend(keys(&p));
    }
    all.sort_unstable();
    all.dedup();
    let mut phase = Phase::default();
    let p = phase.array(vertices)?;
    let ids = phase.array(vertices)?;
    let f = phase.array(faces)?;
    let slots = phase.array(faces)?;
    let headers = phase.array(all.len())?;
    let values = phase.arrays::<[f32; 4]>(vertices, all.len())?;
    let mut reserve = phase.reserve(room, "imported operand mesh streams")?;
    let mut owner = Phase::default().reserve(room, "imported operand mesh")?;
    let mut channels = reserve
        .fill(headers, |_| {
            (
                String::new(),
                Channel {
                    width: 0,
                    values: Vec::new(),
                },
            )
        })?
        .retain(&mut owner);
    for ((dst, &key), entry) in channels.iter_mut().zip(all.iter()).zip(values) {
        let label = key.semantic().to_string();
        let name = room.array("imported channel name", label.len(), |i| {
            label.as_bytes()[i]
        })?;
        let default = if matches!(key, Key::Color(_)) {
            [1.; 4]
        } else {
            [0.; 4]
        };
        *dst = (
            String::from_utf8(name.retain(&mut owner))?,
            Channel {
                width: key.width(),
                values: reserve.fill(entry, |_| default)?.retain(&mut owner),
            },
        );
    }
    // Some primitives can lack tangent frames even if none authored a tangent channel.
    let missing_keys = || {
        all.iter()
            .copied()
            .chain((!all.contains(&Key::Tangent)).then_some(Key::Tangent))
            .filter(|key| triangles().any(|p| key.missing(&p)))
    };
    let mut missing = room.buffer(
        "imported missing channel descriptors",
        missing_keys().count(),
    )?;
    {
        let mut flags = room.array("imported missing material slots", materials.len(), |_| {
            false
        })?;
        for key in missing_keys() {
            flags.fill(false);
            for p in triangles().filter(|p| key.missing(p)) {
                flags[slot(&p)] = true;
            }
            let mut slots = flags
                .iter()
                .enumerate()
                .filter_map(|(i, &set)| set.then_some(i as u32));
            let values = room.array(
                "imported missing material slots",
                slots.clone().count(),
                |_| slots.next().unwrap(),
            )?;
            let label = key.semantic().to_string();
            let name = room.array("imported missing channel name", label.len(), |i| {
                label.as_bytes()[i]
            })?;
            missing.push((
                String::from_utf8(name.retain(&mut owner))?,
                values.retain(&mut owner),
            ));
        }
    }
    let mut output = Mesh {
        positions: reserve.fill(p, |_| [0.; 3])?.retain(&mut owner),
        vertex_ids: reserve.fill(ids, |_| 0)?.retain(&mut owner),
        faces: reserve.fill(f, |_| [0; 3])?.retain(&mut owner),
        slots: reserve.fill(slots, |_| 0)?.retain(&mut owner),
        slot_count: u32::try_from(materials.len())?,
        channels: Channels::from_unique_entries(channels),
        missing: MissingChannels::from_unique_entries(missing.retain(&mut owner)),
    };
    let mut first = 0usize;
    let mut first_face = 0usize;
    for p in triangles() {
        let layout = Range::for_primitive(&p)?;
        let reader = p.reader(|b| Some(&buffers[b.index()]));
        let mut read_indices = reader.read_indices().map(|r| r.into_u32());
        let indices = room.array("imported primitive indices", layout.indices, |i| {
            read_indices
                .as_mut()
                .map_or(i as u32, |r| r.next().unwrap_or(u32::MAX))
        })?;
        ensure!(
            indices.iter().all(|&i| (i as usize) < layout.positions),
            "invalid triangle indices"
        );
        let mut src = reader.read_positions().context("mesh missing POSITION")?;
        ensure!(src.len() == layout.positions, "invalid POSITION count");
        let positions = room.array("imported primitive positions", layout.positions, |_| {
            src.next().unwrap()
        })?;
        let triangle = |i| import::triangle_corners(p.mode(), i).map(|corner| indices[corner]);
        let original = |i: usize| if layout.flat { triangle(i / 3)[i % 3] as usize } else { i };
        let accessor = p.get(&Semantic::Positions).unwrap().index() as u64;
        for i in 0..layout.vertices {
            output.positions[first + i] = positions[original(i)];
            output.vertex_ids[first + i] = (accessor << 32) | original(i) as u64;
        }
        for (i, face) in output.faces[first_face..][..layout.faces].iter_mut().enumerate() {
            let corners = if layout.flat {
                std::array::from_fn(|k| (3 * i + k) as u32)
            } else {
                triangle(i)
            };
            *face = corners.map(|corner| first as u32 + corner);
        }
        output.slots[first_face..][..layout.faces].fill(slot(&p) as u32);
        for &key in &all[..] {
            let label = key.semantic().to_string();
            let dst =
                &mut output.channels.get_mut(&label).unwrap().values[first..][..layout.vertices];
            if key == Key::Normal && layout.flat {
                for (i, dst) in dst.chunks_exact_mut(3).enumerate() {
                    let [a, b, c] = triangle(i).map(|j| Vec3::from(positions[j as usize]));
                    dst.fill(
                        (b - a)
                            .cross(c - a)
                            .normalize_or_zero()
                            .extend(0.)
                            .to_array(),
                    );
                }
                continue;
            }
            let mut fill = |rows: &mut dyn ExactSizeIterator<Item = [f32; 4]>| -> Result<()> {
                ensure!(
                    rows.len() == layout.positions,
                    "{label} count differs from POSITION"
                );
                if layout.flat {
                    let values = room.array("imported primitive attribute", rows.len(), |_| {
                        rows.next().unwrap()
                    })?;
                    for (i, value) in dst.iter_mut().enumerate() {
                        *value = values[original(i)];
                    }
                } else {
                    for (value, row) in dst.iter_mut().zip(rows) {
                        *value = row;
                    }
                }
                Ok(())
            };
            match key {
                Key::Normal => {
                    if let Some(rows) = reader.read_normals() {
                        fill(&mut rows.map(|[x, y, z]| [x, y, z, 0.]))?;
                    }
                }
                Key::Tangent => {
                    if let Some(mut rows) = reader.read_tangents() {
                        fill(&mut rows)?;
                    }
                }
                Key::TexCoord(set) => {
                    if let Some(rows) = reader.read_tex_coords(set) {
                        fill(&mut rows.into_f32().map(|[u, v]| [u, v, 0., 0.]))?;
                    }
                }
                Key::Color(set) => {
                    if let Some(rows) = reader.read_colors(set) {
                        fill(&mut rows.into_rgba_f32())?;
                    }
                }
            }
        }
        first += layout.vertices;
        first_face += layout.faces;
    }
    output.apply_matrix(matrix)?;
    Ok((output, owner))
}
