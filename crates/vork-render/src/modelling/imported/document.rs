//! Keep the binary payload of a placed GLB in its verified source stream.
use super::*;

pub(super) enum Blob {
    Converted(Vec<u8>),
    Source { offset: u64, size: u64 },
}

pub(super) fn open(
    path: &Path,
    files: &SourceFiles,
    room: &Budget,
) -> Result<(gltf::Document, Option<Blob>)> {
    if import::fbx::is_file(path) || import::usd::is_file(path) {
        let gltf = import::open_published(path, Some(files))?;
        return Ok((gltf.document, gltf.blob.map(Blob::Converted)));
    }
    import::check_extension(path)?;
    let snapshot = files.export.as_ref().context("missing operand snapshot")?;
    let mut scratch = room.array("imported operand receipt", 8192, |_| 0u8)?;
    let parsed = snapshot.stream_with_buffer(path, &mut scratch, |reader, length, scratch| -> Result<_> {
        let mut magic = [0; 4];
        let initial = usize::try_from(length.min(4))?;
        reader.read_exact(&mut magic[..initial])?;
        let (json, blob) = if magic == *b"glTF" {
            let mut header = [0; 16];
            reader
                .read_exact(&mut header)
                .context("truncated GLB header")?;
            let word =
                |offset: usize| u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap());
            ensure!(
                word(0) == 2 && u64::from(word(4)) == length,
                "invalid GLB version or declared length"
            );
            let size = u64::from(word(8));
            ensure!(
                &header[12..] == b"JSON" && size <= length - 20,
                "invalid GLB JSON chunk"
            );
            let mut json =
                room.array("imported operand document", usize::try_from(size)?, |_| 0u8)?;
            reader.read_exact(&mut json)?;
            let first = 20 + size;
            let mut offset = first;
            let mut blob = None;
            while offset < length {
                let mut chunk = [0; 8];
                reader.read_exact(&mut chunk).context("truncated GLB chunk header")?;
                let size = u64::from(u32::from_le_bytes(chunk[..4].try_into()?));
                let payload = offset + 8;
                ensure!(payload + size <= length, "invalid GLB chunk length");
                match &chunk[4..] {
                    b"BIN\0" => {
                        ensure!(offset == first, "GLB binary chunk must follow JSON");
                        blob = Some(Blob::Source { offset: payload, size });
                    }
                    b"JSON" => anyhow::bail!("duplicate GLB JSON chunk"),
                    _ => {}
                }
                offset = payload + size;
                if offset < length {
                    skip_operand_bytes(reader, size, scratch)?;
                }
            }
            (json, blob)
        } else {
            let mut json = room.array(
                "imported operand document",
                usize::try_from(length)?,
                |_| 0u8,
            )?;
            json[..initial].copy_from_slice(&magic[..initial]);
            reader.read_exact(&mut json[initial..])?;
            (json, None)
        };
        let gltf = crate::failure::contain("the glTF parser", || import::from_slice(&json))?;
        Ok((gltf.document, blob))
    })?;
    snapshot.admit_reopenable(path)?;
    import::warn_source_features(&parsed.value.0, path);
    Ok(parsed.value)
}
