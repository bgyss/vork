//! Count distinct controls by visiting the same masks as interpolation.
//! Only membership is needed, including a contribution that numerically cancels.
use super::{Counts, Result};
use opensubdiv_rs::{Storage, far};
use vork_limits::host::{Array, Budget, Error, Phase, Reservation};

struct SupportRows<'a> {
    room: &'a Budget,
    seen: Array<'a, bool>,
    ids: Array<'a, u32>,
    owner: Reservation<'a>,
}

impl far::RowBuilder<Vec<u32>> for SupportRows<'_> {
    type Error = Error;

    fn weighted(&mut self, _: &Vec<u32>, terms: impl FnOnce(&mut dyn FnMut(&Vec<u32>, f32))) -> Result<Vec<u32>, Error> {
        self.ids.clear();
        terms(&mut |row, _| {
            for &id in row {
                if !std::mem::replace(&mut self.seen[id as usize], true) { self.ids.push(id); }
            }
        });
        let row = self.room.array("subdivision stencil support", self.ids.len(), |i| {
            let id = self.ids[i];
            self.seen[id as usize] = false;
            id
        })?;
        Ok(row.retain(&mut self.owner))
    }

    fn copy(&mut self, row: &Vec<u32>) -> Result<Vec<u32>, Error> {
        Ok(self.room.array("subdivision copied support", row.len(), |i| row[i])?.retain(&mut self.owner))
    }
}

/// Slot zero describes the identity rows. The optional limit pass occupies
/// the last slot. Return the weight count across all split output rows.
fn count(room: &Budget, storage: &mut Storage, refiner: &mut far::TopologyRefiner,
    levels: usize, limit: bool, weights: &mut [u64], copies: &[u32],
) -> Result<u64> {
    assert_eq!(weights.len(), levels + 1 + usize::from(limit));
    let cage = refiner.level(0);
    let count = cage.num_vertices();
    let mut shape = Counts { v: count as u64, e: cage.num_edges() as u64,
        f: cage.num_faces() as u64, c: cage.num_face_vertices_total() as u64 };
    weights[0] = shape.v;
    let last = weights.len() - 1;
    let mut builder = SupportRows {
        room,
        ids: room.buffer("subdivision contributing controls", count)?,
        seen: room.array("subdivision visited controls", count, |_| false)?,
        owner: Phase::default().reserve(room, "subdivision support weights")?,
    };
    let mut rows = room.buffer("subdivision control support", count)?;
    for i in 0..count {
        rows.push(room.array("subdivision identity support", 1, |_| i as u32)?.retain(&mut builder.owner));
    }
    let mut previous = std::mem::replace(&mut builder.owner, Phase::default().reserve(room, "subdivision support weights")?);
    let mut split = 0;
    let mut saturated = count == 1;
    for (level, total) in weights.iter_mut().enumerate().skip(1) {
        if level <= levels { shape = shape.child()?; }
        // Every mask copies one row or visits at least one contributor.
        // Once every row contains every control this remains true at all
        // subsequent levels, including the limit pass.
        if saturated {
            *total = shape.v.checked_mul(count as u64).ok_or(Error::Layout)?;
            if level == last {
                split = copies.iter().map(|&n| u64::from(n)).sum::<u64>().checked_mul(count as u64).ok_or(Error::Layout)?;
            }
            continue;
        }
        if level <= levels && refiner.max_level() < level {
            refiner.refine_uniform_in(storage, far::UniformOptions::new(level))
                .map_err(|error| match error {
                    far::Error::Host(error) => anyhow::Error::new(error),
                    error => anyhow::anyhow!("subdivision support topology: {error}"),
                })?;
        }
        let mut next = room.array("subdivision refined support", usize::try_from(shape.v)?, |_| Vec::new())?;
        let primvars = far::PrimvarRefiner::new(refiner);
        if level <= levels {
            primvars.interpolate_with(level, &rows, &mut next, &mut builder, room)?;
        } else {
            primvars.limit_with(&rows, &mut next, &mut builder, room)?;
        }
        *total = next.iter().map(|row| row.len() as u64).sum();
        saturated = next.iter().all(|row| row.len() == count);
        if level == last && !copies.is_empty() {
            assert_eq!(copies.len(), next.len());
            split = next.iter().zip(copies).map(|(row, &n)| row.len() as u64 * u64::from(n)).sum();
        }
        rows = next;
        drop(previous);
        previous = std::mem::replace(&mut builder.owner, Phase::default().reserve(room, "subdivision support weights")?);
    }
    drop(rows);
    drop(previous);
    Ok(split)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opensubdiv_rs::sdc;

    #[test]
    fn counting_distinct_controls_reuses_uniform_support() -> Result<()> {
        let tet = [0, 1, 2, 0, 3, 1, 0, 2, 3, 1, 3, 2];
        let room = Budget::new(64 << 10);
        let mut storage = Storage::new(&room);
        let mut refiner = far::TopologyRefinerFactory::create_in(&mut storage,
            far::TopologyDescriptor::new(4, &[3; 4], &tet), sdc::SchemeType::Catmark,
            sdc::Options::default()).unwrap();
        let mut counts = [0; 12];
        count(&room, &mut storage, &mut refiner, 10, true, &mut counts, &[])?;
        assert!(refiner.max_level() < 4);
        let (vertices, _) = crate::Plan::refined_counts(4, &tet, None, 10)?;
        assert_eq!(counts[10], vertices * 4);
        assert_eq!(counts[11], counts[10]);
        for level in 0..=3 {
            let plan = crate::Plan::new(4, &tet, None, &[], level, false, false)?;
            assert_eq!(counts[level as usize], plan.stencils.iter().map(|row| row.len() as u64).sum::<u64>());
        }
        Ok(())
    }

    #[test]
    fn support_counts_boundary_and_limit_masks() -> Result<()> {
        let indices: Vec<_> = (0u32..67).collect();
        let room = Budget::new(16 << 20);
        let mut storage = Storage::new(&room);
        let mut refiner = far::TopologyRefinerFactory::create_in(&mut storage,
            far::TopologyDescriptor::new(67, &[67], &indices), sdc::SchemeType::Catmark,
            sdc::Options { vtx_boundary_interpolation: sdc::VtxBoundaryInterpolation::EdgeOnly,
                ..Default::default() }).unwrap();
        let mut counts = [0; 5];
        count(&room, &mut storage, &mut refiner, 3, true, &mut counts, &[])?;
        for (slot, &weights) in counts.iter().enumerate() {
            let plan = crate::Plan::new(67, &indices, Some(&[67]), &[], slot.min(3) as u32, false, slot == 4)?;
            assert_eq!(weights, plan.stencils.iter().map(|row| row.len() as u64).sum::<u64>());
        }
        Ok(())
    }
}

impl crate::Layout {
    /// Run the subdivision plan through its allocation phases without
    /// constructing weights, triangles or bake outputs. Return a reservation
    /// for the arrays a completed plan would retain.
    pub fn count_in<'a>(&self, room: &'a Budget, indices: &[u32], sizes: Option<&[u32]>,
        creases: &[([u32; 2], f32)], uv: &[(&[u32], &[[f32; 2]])]) -> Result<vork_limits::host::Reservation<'a>> {
        use vork_limits::host::Phase;
        anyhow::ensure!(self.channels == uv.len(), "subdivision UV channel count differs from layout");
        let mut storage = Storage::new(room);
        let mut refiner = super::base_refiner(room, &mut storage, self, indices, sizes, creases, uv)?;
        let levels = self.levels as usize;
        let limit = self.limit && !self.simple && levels > 0;
        let host = |error| match error {
            far::Error::Host(error) => anyhow::Error::new(error),
            error => anyhow::anyhow!("subdivision topology: {error}"),
        };
        refiner.reserve_uniform_levels(&mut storage, levels).map_err(host)?;
        let (peak, _) = refiner.uniform_quad_storage(levels).map_err(host)?;
        let reserve = |bytes, phase| {
            let mut size = Phase::default();
            size.array::<u8>(bytes)?;
            size.reserve(room, phase)
        };
        drop(reserve(peak, "subdivision geometry levels")?);

        let cage = refiner.level(0);
        let mut shape = Counts { v: cage.num_vertices() as u64, e: cage.num_edges() as u64,
            f: cage.num_faces() as u64, c: cage.num_face_vertices_total() as u64 };
        let mut edges = (0..cage.num_vertices()).map(|v| cage.vertex_edges(v).len()).max().unwrap_or(0);
        let mut faces = (0..cage.num_vertices()).map(|v| cage.vertex_faces(v).len()).max().unwrap_or(0);
        let mut face_size = (0..cage.num_faces()).map(|f| cage.face_vertices(f).len()).max().unwrap_or(0);
        let mut edge_faces = (0..cage.num_edges()).map(|e| cage.edge_faces(e).len()).max().unwrap_or(0);

        // Every nonempty uniform cage crosses the draw limit before level 17.
        let mut totals = [0; 18];
        let totals = totals.get_mut(..levels + 1 + usize::from(limit)).ok_or(Error::Layout)?;
        let split_weights = if uv.is_empty() {
            count(room, &mut storage, &mut refiner, levels, limit, totals, &[])?
        } else {
            refiner.refine_uniform_in(&mut storage, far::UniformOptions::new(levels)).map_err(host)?;
            let end = refiner.level(levels);
            let most = (0..end.num_vertices()).map(|v| end.vertex_faces(v).len()).max().unwrap_or(0);
            let mut values = room.buffer("subdivision incident UV pairs", most)?;
            let copies = room.array("subdivision seam multiplicities", end.num_vertices(), |v| {
                values.clear();
                for &face in end.vertex_faces(v) {
                    let face = face as usize;
                    let corner = end.face_vertices(face).iter().position(|&id| id as usize == v)
                        .expect("incident quad contains vertex");
                    values.push(super::corner_values(super::face_channels(end, face), corner));
                }
                values.sort_unstable();
                values.dedup();
                values.len() as u32
            })?;
            drop(values);
            debug_assert_eq!(copies.iter().map(|&n| u64::from(n)).sum::<u64>(), self.vertices);
            count(room, &mut storage, &mut refiner, levels, limit, totals, &copies)?
        };
        let (_, missing) = refiner.uniform_quad_storage(levels).map_err(host)?;
        let _remaining = reserve(missing, "subdivision geometry levels")?;
        let rows = |count, weights| -> Result<_> {
            let mut phase = Phase::default();
            phase.array::<super::Stencil>(usize::try_from(count)?)?;
            phase.array::<(u32, f32)>(usize::try_from(weights)?)?;
            Ok(phase.reserve(room, "subdivision stencil rows")?)
        };
        let mut previous = rows(shape.v, totals[0])?;
        if levels > 0 {
            let _workspace = super::stencil_workspace(self.count)?.0.reserve(room, "subdivision stencil workspace")?;
            for (level, &weights) in totals.iter().enumerate().skip(1) {
                let limiting = level > levels;
                let masks = far::PrimvarRefiner::vertex_mask_storage(edges, faces, limiting)?;
                if !limiting { shape = shape.child()?; }
                // The final vertex is written with every row live. On a
                // manifold its vertex mask also covers the earlier edge mask.
                let next = rows(shape.v, weights)?;
                drop(masks.reserve(room, "subdivision vertex masks")?);
                previous = next;
                if !limiting {
                    // Vertex children inherit their fan, face children have
                    // one spoke per corner, and edge children have two half
                    // edges plus one spoke per incident face.
                    edges = edges.max(face_size).max(2 + edge_faces);
                    faces = faces.max(face_size).max(2 * edge_faces);
                    face_size = 4;
                    edge_faces = 2;
                }
            }
        }
        let mut channels = Phase::default();
        channels.array::<vork_limits::host::Array<[f32; 2]>>(uv.len())?;
        let mut refined = channels.reserve(room, "subdivision UV channels")?;
        let uv_rows = |rows| {
            let mut phase = Phase::default();
            phase.array::<[f32; 2]>(rows)?;
            phase.reserve(room, "subdivision UV values")
        };
        let primvars = far::PrimvarRefiner::new(&refiner);
        for (channel, (_, values)) in uv.iter().enumerate() {
            let mut source = uv_rows(values.len())?;
            for pass in 1..=levels + usize::from(limit) {
                let level = pass.min(levels);
                let next = uv_rows(refiner.level(level).num_fvar_values(channel))?;
                drop(primvars.face_varying_workspace::<[f32; 2]>(level, channel, pass > levels)?
                    .reserve(room, "subdivision UV masks")?);
                source = next;
            }
            source.transfer(&mut refined);
        }
        let emission = super::Emission::new(self, usize::try_from(shape.v)?)?;
        let _scratch = emission.scratch.reserve(room, "subdivision seam lookup")?;
        let mut output = emission.retained.reserve(room, "subdivision output topology and channels")?;
        if uv.is_empty() {
            previous.transfer(&mut output);
        } else {
            let mut phase = Phase::default();
            phase.array::<(u32, f32)>(usize::try_from(split_weights)?)?;
            phase.reserve(room, "subdivision split stencil weights")?.transfer(&mut output);
        }
        Ok(output)
    }
}
