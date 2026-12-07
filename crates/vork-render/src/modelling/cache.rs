//! The modelling cache carries lengths alongside each packed stream. An entry
//! is mapped and verified by the store. Decoding allocates only final arrays.
use super::*;
use std::io::Write;
use vork_limits::host::Array;
use vork_std::modelling::{Channels, MissingChannels};

fn encode(mesh: &Mesh, mut dst: impl Write) -> std::io::Result<()> {
    fn array<T: bytemuck::Pod>(dst: &mut impl Write, values: &[T]) -> std::io::Result<()> {
        dst.write_all(&(values.len() as u64).to_le_bytes())?;
        dst.write_all(bytemuck::cast_slice(values))
    }
    dst.write_all(&mesh.slot_count.to_le_bytes())?;
    array(&mut dst, &mesh.positions)?;
    array(&mut dst, &mesh.vertex_ids)?;
    array(&mut dst, &mesh.faces)?;
    array(&mut dst, &mesh.slots)?;
    dst.write_all(&(mesh.channels.len() as u64).to_le_bytes())?;
    for (name, channel) in mesh.channels.iter() {
        array(&mut dst, name.as_bytes())?;
        dst.write_all(&(channel.width as u64).to_le_bytes())?;
        array(&mut dst, &channel.values)?;
    }
    dst.write_all(&(mesh.missing.len() as u64).to_le_bytes())?;
    for (name, slots) in mesh.missing.iter() {
        array(&mut dst, name.as_bytes())?;
        array(&mut dst, slots)?;
    }
    Ok(())
}

struct Size(usize);
impl Write for Size {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len())
            .ok_or_else(|| std::io::Error::other("mesh cache overflow"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(super) fn write(path: &Path, mesh: &Mesh, budget: &Budget) -> Result<()> {
    let mut size = Size(0);
    encode(mesh, &mut size)?;
    let mut bytes = budget.array("modelling cache publication", size.0, |_| 0u8)?;
    encode(mesh, &mut bytes[..])?;
    Ok(disk_cache::write(path, &bytes)?)
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        let (bytes, rest) = self
            .0
            .split_at_checked(len)
            .context("short modelling cache entry")?;
        self.0 = rest;
        Ok(bytes)
    }
    fn count(&mut self) -> Result<usize> {
        Ok(usize::try_from(u64::from_le_bytes(
            self.bytes(8)?.try_into()?,
        ))?)
    }
    fn array<'b, T: bytemuck::Pod>(&mut self, budget: &'b Budget) -> Result<Array<'b, T>> {
        let count = self.count()?;
        let width = size_of::<T>();
        let bytes = self.bytes(
            count
                .checked_mul(width)
                .context("mesh cache stream overflow")?,
        )?;
        Ok(budget.array("cached modelling stream", count, |i| {
            bytemuck::pod_read_unaligned(&bytes[i * width..][..width])
        })?)
    }
    fn name<'b>(&mut self, budget: &'b Budget, owner: &mut Reservation<'b>) -> Result<String> {
        let len = self.count()?;
        let text = std::str::from_utf8(self.bytes(len)?)?;
        let bytes = budget.array("cached modelling channel name", len, |i| text.as_bytes()[i])?;
        Ok(String::from_utf8(bytes.retain(owner))?)
    }
}

fn decode<'a>(bytes: &[u8], budget: &'a Budget) -> Result<OwnedMesh<'a>> {
    let mut src = Reader(bytes);
    let mut owner = Phase::default().reserve(budget, "cached modelling result")?;
    let slot_count = u32::from_le_bytes(src.bytes(4)?.try_into()?);
    let positions = src.array(budget)?.retain(&mut owner);
    let vertex_ids = src.array(budget)?.retain(&mut owner);
    let faces = src.array(budget)?.retain(&mut owner);
    let slots = src.array(budget)?.retain(&mut owner);
    ensure!(
        faces.len() == slots.len()
            && (vertex_ids.is_empty() || vertex_ids.len() == positions.len()),
        "invalid cached mesh domains"
    );
    let count = src.count()?;
    ensure!(count <= src.0.len() / 24, "short cached channel table");
    let mut channels = budget.buffer("cached modelling channel descriptors", count)?;
    for _ in 0..count {
        let name = src.name(budget, &mut owner)?;
        let width = src.count()?;
        ensure!((1..=4).contains(&width), "invalid cached channel width");
        let values = src.array(budget)?.retain(&mut owner);
        ensure!(
            values.len() == positions.len(),
            "invalid cached channel length"
        );
        channels.push((name, Channel { width, values }));
    }
    let count = src.count()?;
    ensure!(count <= src.0.len() / 16, "short cached slot table");
    let mut missing = budget.buffer("cached modelling missing channels", count)?;
    for _ in 0..count {
        let name = src.name(budget, &mut owner)?;
        let slots = src.array(budget)?.retain(&mut owner);
        missing.push((name, slots));
    }
    ensure!(src.0.is_empty(), "trailing cached mesh data");
    ensure!(
        channels.windows(2).all(|w| w[0].0 < w[1].0) && missing.windows(2).all(|w| w[0].0 < w[1].0),
        "unordered cached channel names"
    );
    let channels = Channels::from_unique_entries(channels.retain(&mut owner));
    let missing = MissingChannels::from_unique_entries(missing.retain(&mut owner));
    Ok((
        Mesh {
            positions,
            vertex_ids,
            faces,
            slots,
            slot_count,
            channels,
            missing,
        },
        owner,
    ))
}

pub(super) fn read<'a>(path: &Path, budget: &'a Budget) -> Result<Option<OwnedMesh<'a>>> {
    let Some(bytes) = disk_cache::read_mapped(path) else {
        return Ok(None);
    };
    match decode(&bytes, budget) {
        Ok(hit) => Ok(Some(hit)),
        Err(error) if error.is::<vork_limits::host::Error>() => Err(error),
        Err(_) => Ok(None),
    }
}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod tests {
    use super::*;
    mod heap {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../vork-mesh/tests/support/host-allocation/measure.rs"
        ));
    }

    #[test]
    fn cached_mesh_restores_only_admitted_arrays() {
        heap::isolated(
            "modelling::cache::tests::cached_mesh_restores_only_admitted_arrays",
            |heap| {
                let mesh = Mesh {
                    positions: vec![[1., 2., 3.]; 8192],
                    vertex_ids: Vec::new(),
                    faces: vec![[0, 1, 2]],
                    slots: vec![0],
                    slot_count: 1,
                    channels: [(
                        "NORMAL".to_owned(),
                        Channel {
                            width: 3,
                            values: vec![[0., 0., 1., 0.]; 8192],
                        },
                    )]
                    .into(),
                    missing: Default::default(),
                };
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("mesh.entry");
                write(&path, &mesh, &Budget::new(usize::MAX)).unwrap();
                let limit = Budget::new(usize::MAX);
                let baseline = heap.baseline();
                let (cached, charge) = read(&path, &limit).unwrap().unwrap();
                let retained = heap.read().0 - baseline;
                assert_eq!(usize::MAX - limit.available(), retained);
                assert_eq!(cached.channels.get("NORMAL").unwrap().values.len(), 8192);
                drop((cached, charge));
                assert_eq!(heap.read().0, baseline);
                let fits = Budget::new(retained);
                drop(read(&path, &fits).unwrap().unwrap());
                let small = Budget::new(retained - 1);
                assert!(
                    read(&path, &small)
                        .err()
                        .unwrap()
                        .is::<vork_limits::host::Error>()
                );
                assert_eq!(small.available(), retained - 1);
                let tiny = Budget::new(4096);
                let baseline = heap.baseline();
                let error = read(&path, &tiny).err().unwrap();
                assert!(error.is::<vork_limits::host::Error>());
                assert!(heap.read().1 - baseline < 4096);
                drop(error);
                assert_eq!(heap.read().0, baseline);
            },
        );
    }
}
