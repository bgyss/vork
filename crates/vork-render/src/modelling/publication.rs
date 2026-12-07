//! Serialize bevel output while its mesh and other operation results are live.
//! Scene-load parsing consumes the published bytes after modelling finishes.
use super::*;
use std::io::{self, Write};
use vork_limits::host::Array;

struct Count(usize);

impl Write for Count {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.checked_add(bytes.len()).ok_or_else(|| {
            io::Error::other("serialized bevel geometry exceeds addressable size")
        })?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// These values are scalars, ordered arrays, or structs with fields in key order.
fn write_value(writer: &mut impl Write, value: &(impl serde::Serialize + ?Sized)) -> Result<()> {
    serde_json::to_writer_ordered(writer, value)?;
    Ok(())
}

fn encode(mesh: &Mesh, mut dst: impl Write) -> Result<()> {
    write_geometry(mesh, &mut dst, &[], "")
}

#[derive(Clone, Copy)]
enum Column<'a> {
    Positions(&'a [[f32; 3]]),
    Attribute(&'a Channel),
    Indices(&'a [[u32; 3]]),
}

impl Column<'_> {
    fn shape(self) -> (&'static str, usize, usize) {
        match self {
            Self::Positions(rows) => ("vec3", rows.len(), 3),
            Self::Attribute(c) => (
                ["", "f32", "vec2", "vec3", "vec4"][c.width],
                c.values.len(),
                c.width,
            ),
            Self::Indices(faces) => ("u32", faces.as_flattened().len(), 1),
        }
    }
    fn word(self, i: usize) -> u32 {
        match self {
            Self::Positions(rows) => rows.as_flattened()[i].to_bits(),
            Self::Attribute(c) => c.values[i / c.width][i % c.width].to_bits(),
            Self::Indices(faces) => faces.as_flattened()[i],
        }
    }
    fn inline(self, dst: &mut impl Write) -> Result<()> {
        match self {
            Self::Positions(rows) => write_value(dst, rows),
            Self::Indices(faces) => write_value(dst, faces.as_flattened()),
            Self::Attribute(c) => {
                dst.write_all(b"[")?;
                for (i, row) in c.values.iter().enumerate() {
                    if i != 0 {
                        dst.write_all(b",")?;
                    }
                    if c.width == 1 {
                        write_value(dst, &row[0])?;
                    } else {
                        write_value(dst, &row[..c.width])?;
                    }
                }
                dst.write_all(b"]")?;
                Ok(())
            }
        }
    }
}

fn attributes(mesh: &Mesh) -> impl Iterator<Item = (&str, Column<'_>)> {
    let channels = mesh.channels.iter().as_slice();
    let before = channels.partition_point(|(name, _)| name.as_str() < "POSITION");
    fn attr(item: &(String, Channel)) -> (&str, Column<'_>) {
        (&item.0, Column::Attribute(&item.1))
    }
    channels[..before]
        .iter()
        .map(attr)
        .chain(std::iter::once((
            "POSITION",
            Column::Positions(&mesh.positions),
        )))
        .chain(channels[before..].iter().map(attr))
}

struct View<'a> {
    name: Option<&'a str>,
    column: Column<'a>,
    offset: usize,
    words: usize,
}

fn write_geometry<W: Write>(
    mesh: &Mesh,
    mut dst: W,
    views: &[View<'_>],
    filename: &str,
) -> Result<()> {
    let column = |dst: &mut W, name: Option<&str>, col: Column<'_>| -> Result<()> {
        let (kind, count, _) = col.shape();
        if let Some(view) = views.iter().find(|v| v.name == name) {
            #[derive(serde::Serialize)]
            struct FileView<'a> {
                count: usize,
                file: &'a str,
                offset: usize,
                #[serde(rename = "type")]
                kind: &'a str,
            }
            write_value(
                dst,
                &FileView {
                    count,
                    file: filename,
                    offset: view.offset,
                    kind,
                },
            )?;
        } else {
            dst.write_all(br#"{"data":"#)?;
            col.inline(dst)?;
            dst.write_all(br#","type":"#)?;
            write_value(dst, kind)?;
            dst.write_all(b"}")?;
        }
        Ok(())
    };
    dst.write_all(br#"{"attributes":{"#)?;
    for (i, (name, col)) in attributes(mesh).enumerate() {
        if i > 0 {
            dst.write_all(b",")?
        }
        write_value(&mut dst, name)?;
        dst.write_all(b":")?;
        column(&mut dst, Some(name), col)?;
    }
    dst.write_all(br#"},"indices":"#)?;
    column(&mut dst, None, Column::Indices(&mesh.faces))?;
    dst.write_all(br#","material_ranges":["#)?;
    #[derive(serde::Serialize)]
    struct Range {
        count: usize,
        material_index: u32,
        start: usize,
    }
    let mut start = 0usize;
    let mut range = |len: usize, slot| -> Result<()> {
        if start != 0 {
            dst.write_all(b",")?;
        }
        write_value(
            &mut dst,
            &Range {
                start: start
                    .checked_mul(3)
                    .context("material range offset overflow")?,
                count: len
                    .checked_mul(3)
                    .context("material range length overflow")?,
                material_index: slot,
            },
        )?;
        start += len;
        Ok(())
    };
    for run in mesh.slots.chunk_by(|a, b| a == b) {
        range(run.len(), run[0])?;
    }
    if mesh.slot_count > 1 && !mesh.slots.contains(&(mesh.slot_count - 1)) {
        range(0, mesh.slot_count - 1)?;
    }
    dst.write_all(b"]}")?;
    Ok(())
}

pub(super) fn serialize<'a>(mesh: &Mesh, room: &'a Budget) -> Result<Array<'a, u8>> {
    let mut count = Count(0);
    encode(mesh, &mut count)?;
    let mut bytes = room.array("bevel result publication", count.0, |_| 0u8)?;
    let mut remaining = &mut bytes[..];
    encode(mesh, &mut remaining)?;
    ensure!(
        remaining.is_empty(),
        "bevel publication size changed during serialization"
    );
    Ok(bytes)
}

/// A fragment's JSON and binary sidecar are both filled in admitted storage.
pub(crate) fn fragment(
    key: &str,
    mesh: &Mesh,
    room: &Budget,
    sidecar: Option<(&str, usize)>,
    write: &mut dyn FnMut(&[u8], Option<(&str, &[u8])>) -> Result<()>,
) -> Result<()> {
    use sha2::{Digest, Sha256};
    let mut views = room.empty();
    let mut total = 0usize;

    if let Some((_, minimum)) = sidecar {
        for (name, col) in attributes(mesh)
            .map(|(n, c)| (Some(n), c))
            .chain(std::iter::once((None, Column::Indices(&mesh.faces))))
        {
            let (_, count, width) = col.shape();
            let words = count
                .checked_mul(width)
                .context("bevel column size overflows")?;
            let bytes = words
                .checked_mul(4)
                .context("bevel column size overflows")?;
            if bytes < minimum {
                continue;
            }
            u32::try_from(count).context("bevel column count exceeds u32")?;
            let offset = if let Some(v) = views.iter().find(|v: &&View<'_>| {
                v.words == words && (0..words).all(|i| v.column.word(i) == col.word(i))
            }) {
                v.offset
            } else {
                let offset = total;
                total = total
                    .checked_add(bytes)
                    .context("bevel sidecar size overflows")?;
                offset
            };
            views.try_push(
                "bevel sidecar views",
                View {
                    name,
                    column: col,
                    offset,
                    words,
                },
            )?;
        }
    }
    let mut packed = room.buffer::<u8>("bevel binary publication", total)?;
    for v in &views {
        if v.offset == packed.len() {
            for i in 0..v.words {
                packed.extend(v.column.word(i).to_le_bytes());
            }
        }
    }
    let filename = if let Some((prefix, _)) = sidecar.filter(|_| !packed.is_empty()) {
        let size = prefix
            .len()
            .checked_add(64 + 4)
            .context("bevel sidecar name overflows")?;
        let mut bytes = room.array("bevel sidecar name", size, |_| 0u8)?;
        write!(&mut bytes[..], "{prefix}{:x}.bin", Sha256::digest(&*packed))?;
        bytes
    } else {
        room.empty()
    };
    let filename = std::str::from_utf8(&filename)?;
    let encode = |mut out: &mut dyn Write| -> Result<()> {
        out.write_all(br#"{"geometry":{"#)?;
        write_value(&mut out, key)?;
        out.write_all(b":")?;
        write_geometry(mesh, &mut out, &views, &filename)?;
        out.write_all(b"}}")?;
        Ok(())
    };
    let mut count = Count(0);
    encode(&mut count)?;
    let mut json = room.array("bevel fragment publication", count.0, |_| 0u8)?;
    let mut remaining = &mut json[..];
    encode(&mut remaining)?;
    ensure!(
        remaining.is_empty(),
        "bevel fragment size changed during publication"
    );
    write(&json, (!packed.is_empty()).then_some((filename, &*packed)))
}

#[cfg(all(test, vork_private_tests))]
mod tests {
    use super::*;
    use vork_std::modelling::{Channels, MissingChannels};

    #[test]
    fn bevel_publication_fits_its_measured_size() -> Result<()> {
        let mesh = Mesh {
            positions: vec![[0., 0., 0.], [2., 0., 0.], [0., 3., 0.]],
            vertex_ids: vec![],
            faces: vec![[0, 1, 2]],
            slots: vec![1],
            slot_count: 3,
            channels: Channels::from_unique_entries(vec![(
                "custom\"attribute".into(),
                Channel {
                    width: 1,
                    values: vec![[0.5; 4]; 3],
                },
            )]),
            missing: MissingChannels::default(),
        };
        let room = Budget::new(usize::MAX);
        // The packed fragment shares its exact boundary with the allocator, including
        // file views and the filename retained while encoding the geometry.
        let run = |budget: &Budget| {
            fragment(
                "pièce😀",
                &mesh,
                budget,
                Some(("part.buffers.", 1)),
                &mut |json, packed| {
                    assert!(json.is_ascii());
                    assert!(json.windows(6).any(|part| part == br"\u00e8"));
                    assert!(packed.is_some());
                    Ok(())
                },
            )
        };
        let (built, peak) = crate::test_heap::peak(|| run(&room));
        built?;
        run(&Budget::new(peak as usize))?;
        let error = run(&Budget::new(peak as usize - 1)).unwrap_err();
        assert!(error.is::<vork_limits::host::Error>(), "{error:#}");
        fragment("pièce😀", &mesh, &room, Some(("côté.", 1)), &mut |json, packed| {
            assert!(json.is_ascii());
            let value: Value = serde_json::from_slice(json)?;
            let geometry = &value["geometry"]["pièce😀"];
            let (filename, _) = packed.context("expected packed sidecar")?;
            assert!(filename.starts_with("côté."));
            assert_eq!(geometry["attributes"]["POSITION"]["file"].as_str(), Some(filename));
            Ok(())
        })?;
        let expected = mesh.geometry();
        let (bytes, peak) = crate::test_heap::peak(|| serialize(&mesh, &room));
        let bytes = bytes?;
        assert_eq!(serde_json::from_slice::<Value>(&bytes)?, expected);
        assert_eq!(peak as usize, bytes.len());
        let limit = bytes.len();
        drop(bytes);
        let exact = Budget::new(limit);
        assert_eq!(serialize(&mesh, &exact)?.len(), limit);
        let below = Budget::new(limit - 1);
        let error = serialize(&mesh, &below)
            .err()
            .context("publication exceeded budget")?;
        assert!(
            error.to_string().contains("bevel result publication"),
            "{error}"
        );
        assert_eq!(below.available(), limit - 1);
        Ok(())
    }
}
