//! Subdivision cache streams decode directly from the verified mapping into
//! their retained arrays. Each variable-length stream carries its element count.
use super::*;
use std::io::{self, Write};

pub(super) fn encode(result: &Baked, mut dst: impl Write) -> io::Result<()> {
    fn count(dst: &mut impl Write, n: usize) -> io::Result<()> {
        dst.write_all(&(n as u64).to_le_bytes())
    }
    fn array<T: bytemuck::Pod>(dst: &mut impl Write, v: &[T]) -> io::Result<()> {
        count(dst, v.len())?;
        dst.write_all(bytemuck::cast_slice(v))
    }
    let r = &result.refinement;
    let p = &r.plan;
    count(&mut dst, p.stencils.len())?;
    for row in &p.stencils {
        count(&mut dst, row.len())?;
        for &(id, weight) in row {
            dst.write_all(&id.to_le_bytes())?;
            dst.write_all(&weight.to_le_bytes())?;
        }
    }
    array(&mut dst, &p.indices)?;
    array(&mut dst, &p.primitive_ids)?;
    array(&mut dst, &p.normal_vertices)?;
    array(&mut dst, &r.positions)?;
    array(&mut dst, &r.input_indices)?;
    dst.write_all(&[u8::from(r.input_faces.is_some())])?;
    if let Some(faces) = r.input_faces.as_ref() {
        array(&mut dst, faces)?;
    }
    array(&mut dst, &r.input_vertex_ids)?;
    array(&mut dst, &r.uv)?;
    array(&mut dst, &r.tangent_faces)?;
    let g = &result.geometry;
    array(&mut dst, &g.vertices)?;
    array(&mut dst, &g.vertex_ids)?;
    array(&mut dst, &g.indices)?;
    array(&mut dst, &g.primitive_ids)?;
    dst.write_all(bytemuck::bytes_of(&[
        g.bounds.0.to_array(),
        g.bounds.1.to_array(),
    ]))?;
    dst.write_all(&[g.uv_sets])?;
    count(&mut dst, g.attributes.len())?;
    for (name, rows) in &g.attributes {
        array(&mut dst, name.as_bytes())?;
        array(&mut dst, rows)?;
    }
    Ok(())
}

pub(super) fn write(path: &Path, baked: &Baked, budget: &Budget) -> Result<()> {
    struct Size(usize);
    impl Write for Size {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len())
                .ok_or_else(|| io::Error::other("subdivision cache overflow"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut size = Size(0);
    encode(baked, &mut size)?;
    let mut bytes = budget.array("subdivision cache publication", size.0, |_| 0u8)?;
    encode(baked, &mut bytes[..])?;
    Ok(disk_cache::write(path, &bytes)?)
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, size: usize) -> Result<&'a [u8]> {
        let (used, rest) = self
            .0
            .split_at_checked(size)
            .context("short subdivision cache entry")?;
        self.0 = rest;
        Ok(used)
    }
    fn count(&mut self) -> Result<usize> {
        Ok(usize::try_from(u64::from_le_bytes(
            self.take(8)?.try_into()?,
        ))?)
    }
    fn stream<'b, T>(
        &mut self,
        room: &'b Budget,
        owner: &mut Reservation<'b>,
        width: usize,
        decode: impl Fn(&[u8]) -> T,
    ) -> Result<Vec<T>> {
        let n = self.count()?;
        let bytes = self.take(n.checked_mul(width).context("subdivision cache overflow")?)?;
        Ok(room
            .array("subdivision cache stream", n, |i| {
                decode(&bytes[i * width..][..width])
            })?
            .retain(owner))
    }
    fn array<'b, T: bytemuck::Pod>(
        &mut self,
        room: &'b Budget,
        owner: &mut Reservation<'b>,
    ) -> Result<Vec<T>> {
        self.stream(room, owner, size_of::<T>(), bytemuck::pod_read_unaligned)
    }
}

pub(super) fn decode<'a>(
    bytes: &[u8],
    room: &'a Budget,
    output: &mut Reservation<'a>,
) -> Result<Baked> {
    let mut src = Reader(bytes);
    let mut owner = Phase::default().reserve(room, "subdivision cache result")?;
    let n = src.count()?;
    ensure!(n <= src.0.len() / 8, "short stencil table");
    let mut rows = room.buffer("subdivision cache stencil descriptors", n)?;
    for _ in 0..n {
        rows.push(src.stream(room, &mut owner, 8, |b| {
            (
                u32::from_le_bytes(b[..4].try_into().unwrap()),
                f32::from_le_bytes(b[4..].try_into().unwrap()),
            )
        })?);
    }
    let plan = Plan {
        stencils: rows.retain(&mut owner),
        indices: src.array(room, &mut owner)?,
        primitive_ids: src.array(room, &mut owner)?,
        normal_vertices: src.array(room, &mut owner)?,
    };
    let positions = src.array(room, &mut owner)?;
    let input_indices = src.array(room, &mut owner)?;
    let input_faces = match src.take(1)?[0] {
        0 => None,
        1 => Some(src.array(room, &mut owner)?),
        _ => anyhow::bail!("invalid subdivision face tag"),
    };
    let refinement = Refinement {
        plan,
        positions,
        input_indices,
        input_faces,
        input_vertex_ids: src.array(room, &mut owner)?,
        uv: src.array(room, &mut owner)?,
        tangent_faces: src.array(room, &mut owner)?,
    };
    let vertices = src.array(room, &mut owner)?;
    let vertex_ids = src.array(room, &mut owner)?;
    let indices = src.array(room, &mut owner)?;
    let primitive_ids = src.array(room, &mut owner)?;
    let bounds: [[f32; 3]; 2] = bytemuck::pod_read_unaligned(src.take(24)?);
    let uv_sets = src.take(1)?[0];
    let n = src.count()?;
    ensure!(n <= src.0.len() / 16, "short subdivision attribute table");
    let mut entries = room.buffer("subdivision cache attribute descriptors", n)?;
    for _ in 0..n {
        let name = String::from_utf8(src.array(room, &mut owner)?)?;
        entries.push((name, src.array(room, &mut owner)?));
    }
    ensure!(
        src.0.is_empty() && entries.windows(2).all(|p| p[0].0 < p[1].0),
        "invalid subdivision attribute table"
    );
    let geometry = crate::geometry::Geometry {
        point_centers: vec![],
        point_widths: vec![],
        point_normals: Vec::new(),
        shared_point_shape: false,
        refinement: None,
        vertices,
        vertex_ids,
        indices,
        primitive_ids,
        bounds: (bounds[0].into(), bounds[1].into()),
        uv_sets,
        attributes: vork_std::modelling::Named::from_unique_entries(entries.retain(&mut owner)),
    };
    refinement.validate_topology()?;
    let count = refinement.plan.stencils.len();
    ensure!(
        (refinement.plan.normal_vertices.is_empty()
            || refinement.plan.normal_vertices.len() == count)
            && refinement
                .plan
                .normal_vertices
                .iter()
                .all(|&i| (i as usize) < count),
        "invalid subdivision normal correspondence"
    );
    ensure!(
        (refinement.tangent_faces.is_empty() || refinement.tangent_faces.len() == count)
            && refinement.tangent_faces.iter().enumerate().all(|(row, &face)| {
                matches!(face, NO_AUTHORED_FRAME | TRANSPORT_WITH_NORMAL)
                    || refinement.plan.indices.chunks_exact(3).nth(face as usize)
                        .is_some_and(|corners| corners.contains(&(row as u32)))
            }),
        "invalid subdivision tangent correspondence"
    );
    ensure!(
        geometry.vertices.len() == count
            && refinement.uv.len() == count
            && geometry.attributes.values().all(|rows| rows.len() == count)
            && geometry.indices == refinement.plan.indices,
        "cached subdivision output violates its topology/domain contract"
    );
    owner.transfer(output);
    Ok(Baked {
        refinement,
        geometry,
    })
}
