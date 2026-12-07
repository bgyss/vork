//! Static imported parts at the boundary between asset loading and modelling.
use super::*;
mod document;
use crate::{asset_revision::SourceFiles, import};
use glam::DMat4;
use std::io;

pub(super) struct OperandFile(pub(super) PathBuf);

impl vork_inputs::Query for OperandFile {
    type Value = blake3::Hash;

    fn key(&self) -> &Path {
        &self.0
    }

    fn signal(&self) -> Option<vork_inputs::FileSignal> {
        vork_inputs::FileSignal::open(&self.0)
    }

    fn read(&self) -> io::Result<Self::Value> {
        asset_revision::content(&self.0)
    }

    fn read_bound(&self, signal: Option<&vork_inputs::FileSignal>) -> io::Result<Self::Value> {
        let Some(signal) = signal else {
            return self.read();
        };
        Ok(blake3::Hasher::new()
            .update_reader(signal.file())?
            .finalize())
    }
}

struct Asset<'b> {
    sources: Vec<gltf::json::Buffer>,
    views: vork_limits::host::Array<'b, (usize, u64)>,
    _headers: Reservation<'b>,
    document: gltf::Document,
    blob: Option<document::Blob>,
    nodes: import::identity::Identities,
    _identities: Reservation<'b>,
    digest: blake3::Hash,
}

pub(super) struct Sources<'a, 'b> {
    scene: &'a Scene,
    base: &'a Path,
    files: SourceFiles,
    assets: vork_limits::host::Array<'b, (&'a str, Asset<'b>)>,
}

/// Resolve the longest named asset prefix and retain only its ancestors.
fn selected_placement<'s, 'n, 'b>(nodes: &'s [Node], name: &'n str, room: &'b Budget)
    -> Result<(vork_limits::host::Array<'b, &'s Node>, &'n str)>
{
    fn ancestors<'s>(nodes: &'s [Node], key: &str, visit: &mut impl FnMut(&'s Node)) -> bool {
        // The previous name index kept the last match in preorder.
        for node in nodes.iter().rev() {
            if ancestors(&node.children, key, visit)
                || (!key.is_empty() && node.name == key && matches!(node.kind, NodeKind::Asset { .. })) {
                visit(node);
                return true;
            }
        }
        false
    }
    let mut depth = 0;
    let (owner, selector) = vork_std::operation_graph::asset_selector(name, |key|
        ancestors(nodes, key, &mut |_| depth += 1))
        .context("supply a geometry-table operand or a named asset and node selector")?;
    let mut path = room.buffer("imported operand placement", depth)?;
    ancestors(nodes, owner, &mut |node| path.push(node));
    path.reverse();
    Ok((path, selector))
}

impl<'a, 'b> Sources<'a, 'b> {
    pub(super) fn new(scene: &'a Scene, base: &'a Path, room: &'b Budget) -> Self {
        // Use one byte snapshot for import and dependency digests, including on
        // normal scene opens where there is no export-wide snapshot.
        let mut files = SourceFiles::default();
        files.export.get_or_insert_with(Default::default);
        Self {
            scene,
            base,
            files,
            assets: room.empty(),
        }
    }

    /// Select a placed static mesh node and identify what its mesh is built
    /// from: the bytes the importer consumed, the selector and the placement.
    /// The mesh itself is built only when an operation misses the cache.
    pub(super) fn select(&mut self, name: &str, files: &mut FileInputs, room: &'b Budget) -> Result<Selection<'b>> {
        let (placement, selector) = selected_placement(&self.scene.nodes, name, room)?;
        let NodeKind::Asset { file, .. } = &placement.last().unwrap().kind else {
            unreachable!()
        };
        let path = self.base.join(file);
        let asset_index = match self.assets.iter().position(|(key, _)| Path::new(key) == Path::new(file)) {
            Some(i) => i,
            None => {
                let asset = Asset::load(&path, &self.files, file, name, files, room)
                    .with_context(|| format!("asset {file:?}"))?;
                self.assets.try_push("imported operand assets", (file, asset))?;
                self.assets.len()-1
            }
        };
        let asset = &self.assets[asset_index].1;
        let index = asset.nodes.resolve(selector)?;
        let chain = selected_chain(&asset.document, index, room)?;
        let node = chain.last().expect("selected node");
        let mesh = node
            .mesh()
            .context("selected asset node has no mesh; select a mesh-bearing node")?;
        ensure!(
            node.skin().is_none()
                && mesh.primitives().filter(import::is_triangle_primitive).all(|p| p.morph_targets().len() == 0),
            "selected asset node is skinned or morphed; bake it to a static mesh before modelling"
        );
        asset.require_static(self.scene, &placement, &chain)?;
        let placement = placement.iter().fold(DMat4::IDENTITY, |world, n| {
            world * n.transform.matrix().as_dmat4()
        });
        let matrix = chain.iter().fold(placement, |world, n| {
            world * Mat4::from_cols_array_2d(&n.transform().matrix()).as_dmat4()
        });
        let mut identity = blake3::Hasher::new();
        identity.update(asset.digest.as_bytes());
        let buffers = asset.buffers(&mesh, &path, &self.files, room, |sidecar, uri, digest| {
            record_source(sidecar, uri, name, digest, files)?;
            identity.update(digest.as_bytes());
            Ok(())
        })?;
        identity.update(&(index as u64).to_le_bytes());
        identity.update(bytemuck::cast_slice(&matrix.to_cols_array()[..]));
        Ok(Selection {
            buffers,
            asset_index,
            mesh: mesh.index(),
            matrix,
            identity: identity.finalize(),
        })
    }

    pub(super) fn mesh<'c>(&self, selection: &Selection<'_>, room: &'c Budget) -> Result<OwnedMesh<'c>> {
        let asset = &self.assets[selection.asset_index].1;
        let source = asset
            .document
            .meshes()
            .nth(selection.mesh)
            .context("selected asset mesh is missing")?;
        #[cfg(test)]
        super::RESOLVED.with(|count| count.set(count.get() + 1));
        streams::mesh(source, selection.matrix, &selection.buffers.0, room)
    }
}

/// Preorder lookup in the placed glTF scene. Store only unfinished ancestor
/// frames. Unvisited siblings stay in the document's borrowed index slices.
fn selected_chain<'d, 'b>(doc: &'d gltf::Document, target: usize, room: &'b Budget)
    -> Result<vork_limits::host::Array<'b, gltf::Node<'d>>>
{
    use vork_limits::host::Growth;
    let scene = doc.default_scene().or_else(|| doc.scenes().next()).context("glTF has no scene")?;
    let root = doc.as_json();
    let mut siblings = &root.scenes[scene.index()].nodes[..];
    let mut owner = Phase::default().reserve(room, "imported node traversal")?;
    let mut parents = Vec::new();
    loop {
        let Some((node, rest)) = siblings.split_first() else {
            let Some((_, resume)) = parents.pop() else { break };
            siblings = resume;
            continue;
        };
        let id = node.value();
        if id == target {
            return Ok(room.array("imported operand transform chain", parents.len() + 1, |i| {
                let index = parents.get(i).map_or(id, |&(parent, _)| parent);
                doc.nodes().nth(index).expect("validated glTF node index")
            })?);
        }
        siblings = rest;
        if let Some(children) = root.nodes[id].children.as_deref().filter(|c| !c.is_empty()) {
            ensure!(parents.len() < root.nodes.len(), "cycle in imported node hierarchy");
            if parents.len() == parents.capacity() {
                let capacity = parents.len().saturating_mul(2).max(1).min(root.nodes.len());
                let mut phase = Phase::default();
                let growth = phase.include(Growth::to(&parents, capacity)?)?;
                phase.reserve(room, "imported node traversal")?.grow(&mut parents, growth, &mut owner)?;
            }
            parents.push((id, rest));
            siblings = children;
        }
    }
    anyhow::bail!("selected asset node is outside the imported scene; select a placed mesh-bearing node")
}

/// A selected imported mesh and the identity of everything it is built from.
type ViewBuffers<'a> = (vork_limits::host::Array<'a, gltf::buffer::Data>, Reservation<'a>);

pub(super) struct Selection<'a> {
    buffers: ViewBuffers<'a>,
    asset_index: usize,
    mesh: usize,
    matrix: DMat4,
    pub(super) identity: blake3::Hash,
}

impl<'b> Asset<'b> {
    fn load(
        path: &Path,
        sources: &SourceFiles,
        authored: &str,
        name: &str,
        files: &mut FileInputs,
        room: &'b Budget,
    ) -> Result<Self> {
        let (document, blob) = document::open(path, sources, room)?;
        let digest = sources.source(path).digest()?;
        record_source(path, authored, name, digest, files)?;
        let (nodes, identities) = import::identity::nodes_in(&document, import::fbx::is_file(path), room)?;
        // gltf's accessor readers take a slice indexed by the parent buffer.
        // Give each view its own zero-based buffer, preserving accessor offsets,
        // strides and sparse references without allocating the unselected gaps.
        let mut root = document.into_json();
        let sources = std::mem::take(&mut root.buffers);
        let mut views = room.buffer("imported source views", root.buffer_views.len())?;
        let mut headers = room.buffer("imported view headers", root.buffer_views.len())?;
        for (index, view) in root.buffer_views.iter_mut().enumerate() {
            let original = view.buffer.value();
            let offset = view.byte_offset.take().map_or(0, |n| n.0);
            let length = view.byte_length.0;
            ensure!(offset.checked_add(length).is_some_and(|end| end <= sources[original].byte_length.0),
                "imported view exceeds declared buffer length");
            views.push((original, offset));
            headers.push(gltf::json::Buffer {
                byte_length: view.byte_length, name: None, uri: None, extensions: None, extras: Default::default(),
            });
            view.buffer = gltf::json::Index::new(u32::try_from(index)?);
        }
        let mut charge = Phase::default().reserve(room, "imported view headers")?;
        root.buffers = headers.retain(&mut charge);
        Ok(Self {
            sources, views, _headers: charge,
            document: gltf::Document::from_json_without_validation(root),
            blob,
            nodes, _identities: identities,
            digest,
        })
    }

    fn require_static(
        &self,
        scene: &Scene,
        placement: &[&Node],
        chain: &[gltf::Node<'_>],
    ) -> Result<()> {
        let owner = &placement.last().unwrap().name;
        let contains = |index| chain.iter().any(|node| node.index() == index);
        let remedy = "selected asset node or its transform chain is animated; bake it to a static mesh before modelling";
        ensure!(
            !self
                .document
                .animations()
                .flat_map(|a| a.channels())
                .any(|channel| contains(channel.target().node().index())),
            "{remedy}"
        );
        ensure!(
            placement
                .iter()
                .all(|n| n.target.is_none() && n.rig.is_empty()),
            "selected asset placement has a transform constraint; bake it to a static mesh before modelling"
        );
        scene.visit_pose_sources(|node, selector, clip| {
            let relevant = if clip { node == owner }
                else if let Some(selector) = selector { node == owner && contains(self.nodes.resolve(selector)?) }
                else { placement.iter().any(|n| n.name == node) };
            ensure!(!relevant, "{remedy}");
            Ok(())
        })
    }

    fn buffers<'a>(
        &self, mesh: &gltf::Mesh<'_>, path: &Path, sources: &SourceFiles, room: &'a Budget,
        mut record: impl FnMut(&Path, &str, blake3::Hash) -> Result<()>,
    ) -> Result<ViewBuffers<'a>> {
        let count = self.document.buffers().len();
        let used = selected_buffers(&self.document, mesh, room)?;
        let mut entries = room.buffer("imported operand buffer layouts", count)?;
        let mut phase = Phase::default();
        let headers = phase.array(count)?;
        for buffer in self.document.buffers() {
            entries.push(if used[buffer.index()] { Some(phase.array::<u8>(buffer.length())?) } else { None });
        }
        let mut order = room.buffer("imported selected view order", used.iter().filter(|&&selected| selected).count())?;
        order.extend((0..count).filter(|&index| used[index]));
        drop(used);
        order.sort_unstable_by_key(|&i| self.views[i]);
        let scratch = phase.array::<u8>(if order.is_empty() { 0 } else { 8192 })?;
        let mut reservation = phase.reserve(room, "imported operand buffers")?;
        let mut owner = Phase::default().reserve(room, "imported buffer data")?;
        let mut buffers = reservation.fill(headers, |_| gltf::buffer::Data(Vec::new()))?;
        for (index, entry) in entries.drain().enumerate() {
            if let Some(entry) = entry {
                let bytes = reservation.fill(entry, |_| 0)?;
                buffers[index] = gltf::buffer::Data(bytes.retain(&mut owner));
            }
        }
        drop(entries);
        let mut scratch = reservation.fill(scratch, |_| 0)?;
        for group in order.chunk_by(|&a, &b| self.views[a].0 == self.views[b].0) {
            let source = &self.sources[self.views[group[0]].0];
            let mut read = |reader: &mut dyn io::Read, scratch: &mut [u8]| {
                read_views(reader, source.byte_length.0, group, &self.views, &mut buffers, scratch)
            };
            match source.uri.as_deref() {
                None => match self.blob.as_ref().context("missing GLB binary chunk")? {
                    document::Blob::Converted(blob) => {
                        check_buffer_length(blob.len() as u64, source.byte_length.0)?;
                        read(&mut &blob[..], &mut scratch)?;
                    }
                    document::Blob::Source { offset, size } => {
                        use std::io::Read;
                        check_buffer_length(*size, source.byte_length.0)?;
                        sources.export.as_ref().context("missing operand snapshot")?.stream_with_buffer(path, &mut scratch, |reader, _, scratch| {
                            skip_operand_bytes(reader, *offset, scratch).context("truncated GLB header")?;
                            read(&mut reader.take(*size), scratch)
                        })?;
                    }
                },
                Some(uri) if uri.starts_with("data:") => {
                    let data = &uri["data:".len()..];
                    let encoded = data.split_once(";base64,").map_or(data, |(_, body)| body);
                    let engine = base64::engine::general_purpose::GeneralPurpose::new(
                        &base64::alphabet::STANDARD,
                        base64::engine::general_purpose::GeneralPurposeConfig::new()
                            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
                    );
                    let mut reader = base64::read::DecoderReader::new(encoded.as_bytes(), &engine);
                    let consumed = read(&mut reader, &mut scratch)?;
                    let tail = io::copy(&mut reader, &mut io::sink())?;
                    check_buffer_length(consumed + tail, source.byte_length.0)?;
                }
                Some(uri) => {
                    let path = import::external(uri, path.parent().unwrap_or(Path::new(".")))?
                        .context("external glTF buffer requires a path")?;
                    let snapshot = sources.export.as_ref().context("missing operand snapshot")?;
                    let captured = snapshot.stream_with_buffer(&path, &mut scratch, |reader, size, scratch| {
                        check_buffer_length(size, source.byte_length.0)?;
                        read(reader, scratch)
                    })?;
                    snapshot.admit_reopenable(&path)?;
                    record(&path, uri, captured.digest)?;
                }
            }
        }
        Ok((buffers, owner))
    }


}

fn record_source(path: &Path, authored: &str, operand: &str, digest: blake3::Hash, files: &mut FileInputs) -> Result<()> {
    if vork_inputs::Receipt::is_recording() && vork_inputs::ExportBytes::current().is_none() {
        vork_inputs::Receipt::active().record(OperandFile(path.to_owned()), Ok(digest))?;
    }
    let source = v2::ExpansionFile {
        digest: *digest.as_bytes(),
        owner: format!("operand {operand}"),
        authored: authored.to_owned(),
    };
    if let Some(previous) = files.insert(path.to_owned(), source) {
        check_expansion_digest(&previous, digest)?;
    }
    Ok(())
}

fn selected_buffers<'a>(document: &gltf::Document, mesh: &gltf::Mesh<'_>, room: &'a Budget) -> Result<vork_limits::host::Array<'a, bool>> {
    let mut used = room.array("imported operand buffer selection", document.buffers().len(), |_| false)?;
    let mut mark = |accessor: gltf::Accessor<'_>| {
        if let Some(view) = accessor.view() {
            used[view.buffer().index()] = true;
        }
        if let Some(sparse) = accessor.sparse() {
            used[sparse.indices().view().buffer().index()] = true;
            used[sparse.values().view().buffer().index()] = true;
        }
    };
    for primitive in mesh.primitives().filter(import::is_triangle_primitive) {
        for (semantic, accessor) in primitive.attributes() {
            use gltf::mesh::Semantic::*;
            if matches!(semantic, Positions | Normals | Tangents | Colors(_) | TexCoords(_)) {
                mark(accessor);
            }
        }
        if let Some(accessor) = primitive.indices() { mark(accessor); }
    }
    Ok(used)
}

fn check_buffer_length(size: u64, declared: u64) -> Result<()> {
    ensure!(size >= declared, "short glTF buffer: expected {declared} bytes, found {size} (missing {} bytes)", declared - size);
    Ok(())
}

/// A single pass per source, including overlapping and interleaved views.
/// The snapshot reader verifies the file digest after the final selected view.
fn read_views(
    reader: &mut dyn io::Read, declared: u64, mut indices: &[usize], views: &[(usize, u64)],
    buffers: &mut [gltf::buffer::Data], chunk: &mut [u8],
) -> Result<u64> {
    let mut pos = 0u64;
    while !indices.is_empty() {
        let size = reader.read(chunk)?;
        if size == 0 {
            check_buffer_length(pos, declared)?;
            anyhow::bail!("incomplete selected glTF buffer view at byte {pos}");
        }
        let end = pos.checked_add(size as u64).context("glTF offset overflow")?;
        for &i in indices {
            let start = views[i].1;
            if start >= end { break; }
            let lo = pos.max(start);
            let hi = end.min(start + buffers[i].len() as u64);
            if lo < hi {
                buffers[i].0[(lo-start) as usize..(hi-start) as usize]
                    .copy_from_slice(&chunk[(lo-pos) as usize..(hi-pos) as usize]);
            }
        }
        pos = end;
        while indices.first().is_some_and(|&i| views[i].1 + buffers[i].len() as u64 <= pos) {
            indices = &indices[1..];
        }
    }
    Ok(pos)
}

fn material_slot(primitive: &gltf::Primitive<'_>) -> (bool, usize) {
    let material = primitive.material();
    let source = import::identity::source_slot(&material).or_else(|| material.index());
    (source.is_none(), source.unwrap_or_default())
}

mod streams;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Result<(tempfile::TempDir, Value, Vec<u8>)> {
        let dir = tempfile::tempdir()?;
        let mut document = json!({
            "asset": {"version":"2.0"},
            "scene": 0, "scenes": [{"nodes":[0]}],
            "nodes": [
                {"name":"A/%#", "children":[1,2], "translation":[1,0,0]},
                {"name":"Part", "mesh":0, "translation":[0,2,0]},
                {"name":"Part", "mesh":0, "translation":[0,80,0]}
            ],
            "materials": [{"name":"unused"}, {"name":"body"}, {"name":"trim"}],
            "meshes": [{"primitives":[
                {"attributes":{"POSITION":0,"TEXCOORD_0":1,"TANGENT":2}, "indices":3, "material":1},
                {"attributes":{"POSITION":0,"TEXCOORD_0":1,"TANGENT":2}, "indices":4, "material":2}
            ]}],
            "accessors":[], "bufferViews":[]
        });
        let mut positions = Vec::new();
        let mut uv = Vec::new();
        let mut tangents = Vec::new();
        let mut indices = Vec::new();
        for axis in 0..3 {
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            for sign in [-1., 1.] {
                let start = positions.len() as u32;
                for [s, t] in [[0., 0.], [1., 0.], [1., 1.], [0., 1.]] {
                    let mut p = [0f32; 3];
                    p[axis] = sign;
                    p[u] = 2. * s - 1.;
                    p[v] = 2. * t - 1.;
                    positions.push(p);
                    uv.push([s, t]);
                    let mut tangent = [0f32; 4];
                    tangent[v] = 1.;
                    tangent[3] = -1.;
                    tangents.push(tangent);
                }
                let winding = if sign > 0. {
                    [0, 1, 2, 0, 2, 3]
                } else {
                    [0, 2, 1, 0, 3, 2]
                };
                indices.extend(winding.map(|index| start + index));
            }
        }
        let mut bytes = Vec::new();
        let mut stream = |data: Vec<u8>, count, kind, component| {
            let index = document["accessors"].as_array().unwrap().len();
            document["accessors"].as_array_mut().unwrap().push(json!({
                "bufferView":index,"count":count,"type":kind,"componentType":component
            }));
            document["bufferViews"].as_array_mut().unwrap().push(json!({
                "buffer":0,"byteOffset":bytes.len(),"byteLength":data.len()
            }));
            bytes.extend(data);
        };
        stream(
            positions
                .into_iter()
                .flatten()
                .flat_map(f32::to_le_bytes)
                .collect(),
            24,
            "VEC3",
            5126,
        );
        stream(
            uv.into_iter()
                .flatten()
                .flat_map(f32::to_le_bytes)
                .collect(),
            24,
            "VEC2",
            5126,
        );
        stream(
            tangents
                .into_iter()
                .flatten()
                .flat_map(f32::to_le_bytes)
                .collect(),
            24,
            "VEC4",
            5126,
        );
        stream(
            indices[..24].iter().flat_map(|x| x.to_le_bytes()).collect(),
            24,
            "SCALAR",
            5125,
        );
        stream(
            indices[24..].iter().flat_map(|x| x.to_le_bytes()).collect(),
            12,
            "SCALAR",
            5125,
        );
        document["accessors"][0]["min"] = json!([-1, -1, -1]);
        document["accessors"][0]["max"] = json!([1, 1, 1]);
        document["buffers"] = json!([{"byteLength":bytes.len(),"uri":"part.bin"}]);
        std::fs::write(dir.path().join("part.bin"), &bytes)?;
        write_fixture(dir.path(), &document)?;
        Ok((dir, document, bytes))
    }

    fn write_fixture(base: &Path, document: &Value) -> Result<()> {
        std::fs::write(base.join("part.gltf"), serde_json::to_vec(document)?)?;
        Ok(())
    }

    fn scene(operation: Value) -> Value {
        json!({
            "version": 2,
            "geometry": {"result": operation, "tool": {"std":"box", "size":[1,1,1]}},
            "nodes": [
                {"name":"group","translation":[10,0,0],"children":[
                    {"name":"car","type":"asset","file":"part.gltf","visible":false,
                     "translation":[1,2,3],"scale":[2,3,4],"rotation":{"euler":[0,0,std::f32::consts::FRAC_PI_2]}}
                ]},
                {"name":"output","type":"mesh","geometry":"result","materials":[]}
            ]
        })
    }

    fn points(output: &Value) -> Result<Vec<[f32; 3]>> {
        Ok(serde_json::from_value(
            output["geometry"]["result"]["attributes"]["POSITION"]["data"].clone(),
        )?)
    }

    fn bounds(points: &[[f32; 3]]) -> [Vec3; 2] {
        points.iter().fold(
            [Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)],
            |[lo, hi], p| {
                let p = Vec3::from(*p);
                [lo.min(p), hi.max(p)]
            },
        )
    }

    #[test]
    fn imported_operand_transform_slots_uv_and_tangent() -> Result<()> {
        let (dir, _, _) = fixture()?;
        let mut document = scene(json!({
            "geo":"boolean","operation":"difference",
            "inputs":[{"geometry":"car//A%2F%25%23/Part#1","translation":[0,0,2]}, "tool"]
        }));
        expand_standard_geometry(&mut document, dir.path())?;
        let [lo, hi] = bounds(&points(&document)?);
        assert!(lo.abs_diff_eq(Vec3::new(2., 2., 1.), 2e-5), "{lo}");
        assert!(hi.abs_diff_eq(Vec3::new(8., 6., 9.), 2e-5), "{hi}");
        let result = &document["geometry"]["result"];
        let ranges: BTreeSet<_> = result["material_ranges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["material_index"].as_u64().unwrap(),
                    r["count"].as_u64().unwrap() > 0,
                )
            })
            .collect();
        assert_eq!(ranges, BTreeSet::from([(0, true), (1, true), (2, false)]));
        let uv: Vec<[f32; 2]> =
            serde_json::from_value(result["attributes"]["TEXCOORD_0"]["data"].clone())?;
        let tangent: Vec<[f32; 4]> =
            serde_json::from_value(result["attributes"]["TANGENT"]["data"].clone())?;
        let normals: Vec<[f32; 3]> =
            serde_json::from_value(result["attributes"]["NORMAL"]["data"].clone())?;
        let p = points(&document)?;
        let mut on_front = 0;
        for ((([x, y, z], uv), tangent), normal) in p.into_iter().zip(uv).zip(tangent).zip(normals)
        {
            if normal[1] > 0.99 {
                assert!((y - 6.).abs() < 2e-5);
                assert!((tangent[3] + 1.).abs() < 2e-5);
                assert!((tangent[2] - 1.).abs() < 2e-5);
                assert!((uv[0] - (8. - x) / 6.).abs() < 2e-5);
                assert!((uv[1] - (z - 1.) / 8.).abs() < 2e-5);
                on_front += 1;
            }
        }
        assert!(on_front >= 6);
        Ok(())
    }

    /// An authored tangent frame a quarter turn from the frame its UVs give
    /// survives a cut, from a geometry-table operand as from the same part
    /// imported.
    #[test]
    fn authored_tangents_survive_from_table_and_imported_operands() -> Result<()> {
        let (dir, mut gltf, _) = fixture()?;
        // Place the part at the asset origin, so both operands share one frame.
        for node in gltf["nodes"].as_array_mut().unwrap() {
            node.as_object_mut().unwrap().remove("translation");
        }
        write_fixture(dir.path(), &gltf)?;
        let view = |index: usize| gltf["bufferViews"][index]["byteOffset"].clone();
        let cut = |operand: &str| json!({"geo":"boolean","operation":"difference",
            "inputs":[operand, {"geometry":"tool","translation":[1,1,1]}]});
        // The part's views of part.bin; its two index views are adjacent.
        let table = json!({"version":2,
            "buffers":{
                "p":{"type":"vec3","file":"part.bin","offset":view(0),"count":24},
                "uv":{"type":"vec2","file":"part.bin","offset":view(1),"count":24},
                "t":{"type":"vec4","file":"part.bin","offset":view(2),"count":24},
                "i":{"type":"u32","file":"part.bin","offset":view(3),"count":36}},
            "geometry":{
                "part":{"attributes":{"POSITION":"p","TEXCOORD_0":"uv","TANGENT":"t"},"indices":"i"},
                "tool":{"std":"box","size":[1,1,1]},
                "result":cut("part")},
            "nodes":[{"name":"output","type":"mesh","geometry":"result","materials":[]}]});
        let imported = json!({"version":2,
            "geometry":{"tool":{"std":"box","size":[1,1,1]}, "result":cut("car/#1")},
            "nodes":[{"name":"car","type":"asset","file":"part.gltf","visible":false},
                {"name":"output","type":"mesh","geometry":"result","materials":[]}]});
        for (path, mut document) in [("table", table), ("imported", imported)] {
            expand_standard_geometry(&mut document, dir.path())?;
            let result = &document["geometry"]["result"]["attributes"];
            let normals: Vec<[f32; 3]> = serde_json::from_value(result["NORMAL"]["data"].clone())?;
            let tangents: Vec<[f32; 4]> = serde_json::from_value(result["TANGENT"]["data"].clone())?;
            let mut top = 0;
            for ((p, n), t) in points(&document)?.into_iter().zip(normals).zip(tangents) {
                // The part's +Y face: its UVs run along Z, its authored frame along X.
                if n[1] > 0.99 && (p[1] - 1.).abs() < 1e-5 {
                    assert!(glam::Vec4::from(t).abs_diff_eq(glam::Vec4::new(1., 0., 0., -1.), 1e-5),
                        "{path} operand: tangent {t:?} at {p:?}");
                    top += 1;
                }
            }
            assert!(top >= 6, "{path} operand: {top} top corners");
        }
        Ok(())
    }

    /// An identified export reads a file that a table operand and a glTF
    /// asset share: expansion captures it for the operand, and the asset is
    /// still admitted and read whole after the export is sealed, whichever
    /// reader comes first.
    #[test]
    fn an_identified_export_shares_a_file_between_an_operand_and_an_asset() -> Result<()> {
        let (dir, gltf, _) = fixture()?;
        let view = |index: usize| gltf["bufferViews"][index]["byteOffset"].clone();
        let document = json!({"version":2,
            "buffers":{
                "p":{"type":"vec3","file":"part.bin","offset":view(0),"count":24},
                "i":{"type":"u32","file":"part.bin","offset":view(3),"count":36}},
            "geometry":{
                "part":{"attributes":{"POSITION":"p"},"indices":"i"},
                "tool":{"std":"box","size":[1,1,1]},
                "result":{"geo":"boolean","operation":"difference",
                    "inputs":["part", {"geometry":"tool","translation":[1,1,1]}]}},
            "nodes":[{"name":"car","type":"asset","file":"part.gltf"},
                {"name":"output","type":"mesh","geometry":"result","materials":[]}]});
        let path = dir.path().join("scene.json");
        std::fs::write(&path, serde_json::to_vec(&document)?)?;
        let asset = std::path::absolute(dir.path().join("part.gltf"))?;
        let bin = std::path::absolute(dir.path().join("part.bin"))?;
        let bin_bytes = std::fs::read(&bin)?;
        for asset_first in [false, true] {
            let order = if asset_first { "asset first" } else { "operand first" };
            let inputs = vork_inputs::ExportBytes::default();
            let receipt = vork_inputs::Receipt::for_export(inputs.clone());
            let _scope = receipt.enter();
            // Source inspection admits the asset's files whole.
            let admit = || -> Result<()> {
                for file in [&asset, &bin] {
                    inputs.admit_asset(file, false).with_context(|| format!("{order}: admit {}", file.display()))?;
                }
                Ok(())
            };
            if asset_first { admit()?; }
            let scene = crate::load_scene_document(&path).with_context(|| format!("{order}: expansion"))?;
            if !asset_first { admit()?; }
            let mut scene = std::sync::Arc::new(scene);
            crate::capture_export_inputs(&mut scene, dir.path(), &inputs, &[asset.clone(), bin.clone()].into())
                .with_context(|| format!("{order}: admission"))?;
            let snapshot = scene.export_snapshot.as_ref().unwrap();
            assert!(snapshot.files[&bin].whole_asset, "{order}");
            assert_eq!(snapshot.files[&bin].digest, *blake3::hash(&bin_bytes).as_bytes(), "{order}");
            inputs.seal();
            // Installation reads the asset's buffer through the export.
            let files = crate::asset_revision::SourceFiles::for_scene(&scene);
            let opened = crate::import::open_for_install(&asset, Some(&files), false)?;
            let buffers = crate::import::buffers_in(&opened.document, Some(dir.path()), opened.blob.clone(), &files)
                .with_context(|| format!("{order}: asset buffers"))?;
            assert_eq!(&buffers[0][..bin_bytes.len()], &bin_bytes[..], "{order}");
        }
        Ok(())
    }

    #[test]
    fn imported_operand_bevel_and_cutter() -> Result<()> {
        let (dir, _, _) = fixture()?;
        let mut document = scene(json!({"geo":"bevel","input":"car/#1","width":0.125}));
        expand_standard_geometry(&mut document, dir.path())?;
        assert!(points(&document)?.len() > 36);

        let mut document =
            scene(json!({"geo":"boolean","operation":"difference","inputs":["tool","car/#1"]}));
        document["nodes"][0]["children"][0]["translation"] = json!([-10.15, -0.40, 0]);
        document["nodes"][0]["children"][0]["rotation"] = json!([0, 0, 0, 1]);
        document["nodes"][0]["children"][0]["scale"] = json!([0.25, 0.25, 1]);
        expand_standard_geometry(&mut document, dir.path())?;
        assert!(points(&document)?.len() > 36);
        let ranges = document["geometry"]["result"]["material_ranges"]
            .as_array()
            .unwrap();
        assert!(
            ranges
                .iter()
                .any(|r| r["material_index"] == 1 && r["count"].as_u64().unwrap() > 0)
        );
        Ok(())
    }

    #[test]
    fn imported_operand_diagnostics_use_asset_selectors_and_solid_validation() -> Result<()> {
        let (dir, mut asset, _) = fixture()?;
        let attempt = |selector| -> Result<String> {
            let mut document = scene(json!({"geo":"bevel","input":selector,"width":0.1}));
            Ok(format!(
                "{:#}",
                expand_standard_geometry(&mut document, dir.path()).unwrap_err()
            ))
        };
        let ambiguous = attempt("car/Part")?;
        for expected in [
            "operand car/Part",
            "ambiguous asset override",
            "/A%2F%25%23/Part#1",
            "/A%2F%25%23/Part#2",
        ] {
            assert!(ambiguous.contains(expected), "{ambiguous}");
        }
        let missing = attempt("car/Absent")?;
        assert!(
            missing.contains("unknown asset override \"Absent\""),
            "{missing}"
        );
        let empty = attempt("car/#0")?;
        assert!(empty.contains("selected asset node has no mesh"), "{empty}");
        asset["accessors"][4]["count"] = json!(6);
        write_fixture(dir.path(), &asset)?;
        let open = attempt("car/#1")?;
        assert!(
            open.contains("close the boundary and orient its two incident faces oppositely"),
            "{open}"
        );
        Ok(())
    }

    #[test]
    fn imported_operand_refuses_missing_bound_uv_and_authored_animation() -> Result<()> {
        let (dir, mut asset, _) = fixture()?;
        asset["meshes"][0]["primitives"][1]["attributes"]
            .as_object_mut()
            .unwrap()
            .remove("TEXCOORD_0");
        write_fixture(dir.path(), &asset)?;
        let authored = scene(json!({"geo":"bevel","input":"car/#1","width":0.1}));
        let mut document = authored.clone();
        document["materials"] = json!({
            "plain":{"program":"std/openpbr"},
            "paint":{"program":"std/openpbr","inputs":{"base_color":{"image":"albedo"}}}
        });
        document["images"] = json!({"albedo":{"file":"albedo.png"}});
        document["nodes"][1]["materials"] = json!(["plain", "paint"]);
        let missing = format!(
            "{:#}",
            expand_standard_geometry(&mut document, dir.path()).unwrap_err()
        );
        assert!(
            missing.contains("material paint, slot 1: missing TEXCOORD_0"),
            "{missing}"
        );

        let mut document = authored;
        document["animation"] = json!([{"tracks":[
            {"path":["nodes","car","nodes","#0","translation"],"keys":[[0,[0,0,0]],[1,[1,0,0]]]}
        ]}]);
        let animated = format!(
            "{:#}",
            expand_standard_geometry(&mut document, dir.path()).unwrap_err()
        );
        assert!(
            animated.contains("transform chain is animated"),
            "{animated}"
        );
        Ok(())
    }

    #[test]
    fn imported_operand_uses_fbx_source_ids_and_refuses_glb_skinning() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            dir.path().join("part.fbx"),
            r#"; FBX 7.4.0 project file
FBXHeaderExtension: { FBXHeaderVersion: 1003
 FBXVersion: 7400
}
Objects: {
 Model: 73,"Model::Tetrahedron","Mesh" { }
 Geometry: 42,"Geometry::Tetrahedron","Mesh" {
 Vertices: *12 { a: 0,0,0,100,0,0,0,100,0,0,0,100 }
 PolygonVertexIndex: *12 { a: 0,2,-2,0,1,-4,0,3,-3,1,2,-4 }
 }
}
Connections: {
 C: "OO",73,0
 C: "OO",42,73
}
"#,
        )?;
        let mut document =
            scene(json!({"geo":"boolean","operation":"union","inputs":["car/#73", "tool"]}));
        document["nodes"][0]["children"][0]["file"] = json!("part.fbx");
        expand_standard_geometry(&mut document, dir.path())?;
        assert!(points(&document)?.len() >= 12);

        let mut document = scene(json!({"geo":"bevel","input":"car/#2","width":0.1}));
        let (dir, mut asset, bytes) = fixture()?;
        asset["nodes"][2]["skin"] = json!(0);
        asset["skins"] = json!([{"joints": [0]}]);
        asset["buffers"][0].as_object_mut().unwrap().remove("uri");
        let glb = gltf::binary::Glb {
            header: gltf::binary::Header {
                magic: *b"glTF",
                version: 2,
                length: 0,
            },
            json: serde_json::to_vec(&asset)?.into(),
            bin: Some(bytes.into()),
        };
        glb.to_writer(std::fs::File::create(dir.path().join("part.glb"))?)?;
        document["nodes"][0]["children"][0]["file"] = json!("part.glb");
        let error = format!(
            "{:#}",
            expand_standard_geometry(&mut document, dir.path()).unwrap_err()
        );
        assert!(
            error.contains("selected asset node is skinned or morphed"),
            "{error}"
        );
        Ok(())
    }

    #[test]
    fn selected_sidecar_refuses_before_its_payload_is_allocated() -> Result<()> {
        let (dir, mut asset, _) = fixture()?;
        let count = 8 * 1024 * 1024;
        asset["buffers"][0]["byteLength"] = json!(count);
        asset["bufferViews"][0]["byteLength"] = json!(count);
        // A successful open would mask a late preflight. The declaration
        // alone must prove the view cannot fit, before probing the payload.
        asset["buffers"][0]["uri"] = json!("absent.bin");
        write_fixture(dir.path(), &asset)?;
        let mut doc = scene(json!({"geo":"bevel","input":"car/#1","width":0.05}));
        doc["geometry"].as_object_mut().unwrap().remove("tool");
        let budget = 512 * 1024;
        let (result, peak) = crate::test_heap::peak(|| {
            super::super::expand_with_budget(&mut doc, dir.path(), |_, _, _| Ok(Expansion::default()),
                || budget, || disk_cache::Store::for_test(dir.path().join("cache")))
        });
        let error = result.err().context("oversized imported buffer passed admission")?;
        assert!(format!("{error:#}").contains("imported operand buffers"), "{error:#}");
        assert!(peak <= budget, "imported operand allocated {peak} bytes");
        Ok(())
    }

    #[test]
    fn placement_admits_only_the_selected_ancestor_chain() -> Result<()> {
        let mut doc = scene(json!({"geo":"bevel","input":"car/#1","width":0.05}));
        doc["geometry"].as_object_mut().unwrap().clear();
        for i in 0..1000 {
            doc["nodes"].as_array_mut().unwrap().push(json!({
                "type":"asset","name":format!("unused-{i}"),"file":"unused.glb"
            }));
        }
        let scene: Scene = serde_json::from_value(doc)?;
        let bytes = 2 * size_of::<&Node>();
        let short = Budget::new(bytes - 1);
        assert!(selected_placement(&scene.nodes, "car/#1", &short).is_err());
        assert_eq!(short.available(), bytes - 1);
        let exact = Budget::new(bytes);
        let (chain, selector) = selected_placement(&scene.nodes, "car/#1", &exact)?;
        assert_eq!(exact.available(), 0);
        assert_eq!(chain.last().unwrap().name, "car");
        assert_eq!(selector, "#1");
        Ok(())
    }

    #[test]
    fn selected_gltf_chain_fits_its_measured_boundary() -> Result<()> {
        let (_, mut asset, _) = fixture()?;
        let nodes = asset["nodes"].as_array_mut().unwrap();
        nodes.extend((0..1000).map(|_| json!({})));
        let count = nodes.len();
        asset["scenes"][0]["nodes"] = json!((3..count).chain([0]).collect::<Vec<_>>());
        let document = import::from_slice(&serde_json::to_vec(&asset)?)?.document;
        let room = Budget::new(usize::MAX);
        let (chain, peak) = crate::test_heap::peak(|| selected_chain(&document, 2, &room));
        let chain = chain?;
        assert!(chain.iter().map(|n| n.index()).eq([0, 2]));
        drop(chain);
        let exact = Budget::new(usize::try_from(peak)?);
        drop(selected_chain(&document, 2, &exact)?);
        let short = Budget::new(usize::try_from(peak)? - 1);
        assert!(selected_chain(&document, 2, &short).is_err());
        assert_eq!(short.available(), peak as usize - 1);
        assert!(peak < 1024, "unrelated siblings consumed {peak} bytes");
        Ok(())
    }

    #[test]
    fn selecting_a_mesh_does_not_open_an_unused_sidecar() -> Result<()> {
        let (dir, mut asset, _) = fixture()?;
        asset["buffers"].as_array_mut().unwrap().push(json!({"uri":"unused.bin","byteLength":4096}));
        asset["buffers"][0]["byteLength"] = json!(8 << 20);
        std::fs::OpenOptions::new().write(true).open(dir.path().join("part.bin"))?.set_len(8 << 20)?;
        write_fixture(dir.path(), &asset)?;
        let mut doc = scene(json!({"geo":"bevel","input":"car/#1","width":0.05}));
        doc["geometry"].as_object_mut().unwrap().clear();
        let scene: Scene = serde_json::from_value(doc)?;
        let room = Budget::new(512 << 10);
        let mut imported = Sources::new(&scene, dir.path(), &room);
        let mut files = FileInputs::new();
        let selected = imported.select("car/#1", &mut files, &room)?;
        assert!(!files.contains_key(&dir.path().join("unused.bin")));
        assert!(!imported.mesh(&selected, &room)?.0.faces.is_empty());
        Ok(())
    }

    #[test]
    fn embedded_operand_checks_the_whole_declared_buffer() -> Result<()> {
        use base64::Engine;
        for (binary, missing) in [(false, 0), (false, 16), (true, 0), (true, 16)] {
            let (dir, mut asset, mut payload) = fixture()?;
            // The selected columns end in the first chunk. Most bytes are
            // consumed only by the receipt or the data-URI decoder drain.
            payload.resize(payload.len() + 24 * 1024, 0);
            asset["buffers"][0]["byteLength"] = json!(payload.len() + missing);
            let filename = if binary {
                asset["buffers"][0].as_object_mut().unwrap().remove("uri");
                let glb = gltf::binary::Glb {
                    header: gltf::binary::Header { magic: *b"glTF", version: 2, length: 0 },
                    json: serde_json::to_vec(&asset)?.into(), bin: Some(payload.into()),
                };
                glb.to_writer(std::fs::File::create(dir.path().join("part.glb"))?)?;
                "part.glb"
            } else {
                let encoded = base64::engine::general_purpose::STANDARD.encode(payload);
                asset["buffers"][0]["uri"] = json!(format!("data:application/octet-stream;base64,{encoded}"));
                write_fixture(dir.path(), &asset)?;
                "part.gltf"
            };
            let mut doc = scene(json!({"geo":"bevel","input":"car/#1","width":0.05}));
            doc["nodes"][0]["children"][0]["file"] = json!(filename);
            doc["geometry"].as_object_mut().unwrap().clear();
            let scene: Scene = serde_json::from_value(doc)?;
            let room = Budget::new(512 << 10);
            let mut imported = Sources::new(&scene, dir.path(), &room);
            let selected = imported.select("car/#1", &mut FileInputs::new(), &room);
            if missing == 0 {
                assert!(!imported.mesh(&selected?, &room)?.0.faces.is_empty());
            } else {
                let error = selected.err().context("accepted incomplete embedded buffer")?;
                assert!(format!("{error:#}").contains("short glTF buffer"), "{error:#}");
            }
        }
        Ok(())
    }

    #[test]
    fn data_uri_requires_every_declared_byte() -> Result<()> {
        use base64::Engine;
        for unused_tail in [0, 24 * 1024] {
            for missing in 1..=3 {
                let (dir, mut asset, mut bytes) = fixture()?;
                let declared = bytes.len() + unused_tail;
                bytes.resize(declared - missing, 0);
                asset["buffers"][0]["byteLength"] = json!(declared);
                let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
                asset["buffers"][0]["uri"] = json!(format!("data:application/octet-stream;base64,{encoded}"));
                write_fixture(dir.path(), &asset)?;
                let scene: Scene = serde_json::from_value(json!({"version":2,"nodes":[
                    {"type":"asset","name":"car","file":"part.gltf"}
                ]}))?;
                let room = Budget::new(512 << 10);
                let mut imported = Sources::new(&scene, dir.path(), &room);
                let error = imported.select("car/#1", &mut FileInputs::new(), &room)
                    .err().context("accepted truncated data URI")?;
                assert!(format!("{error:#}").contains(&format!("missing {missing} bytes")), "{error:#}");
            }
        }
        Ok(())
    }

    #[test]
    fn external_glb_operand_accepts_extensions_without_bin() -> Result<()> {
        for extensions in [&b"\x04\0\0\0TESTabcd"[..], &b"\0\0\0\0TEST\x04\0\0\0MOREabcd"[..]] {
            let (dir, asset, _) = fixture()?;
            let glb = gltf::binary::Glb {
                header: gltf::binary::Header { magic: *b"glTF", version: 2, length: 0 },
                json: serde_json::to_vec(&asset)?.into(), bin: None,
            };
            let mut bytes = glb.to_vec()?;
            bytes.extend_from_slice(extensions);
            let length = u32::try_from(bytes.len())?;
            bytes[8..12].copy_from_slice(&length.to_le_bytes());
            std::fs::write(dir.path().join("part.glb"), bytes)?;
            let scene: Scene = serde_json::from_value(json!({"version":2,"nodes":[
                {"type":"asset","name":"car","file":"part.glb"}
            ]}))?;
            let room = Budget::new(512 << 10);
            let mut imported = Sources::new(&scene, dir.path(), &room);
            let selected = imported.select("car/#1", &mut FileInputs::new(), &room)?;
            assert!(!imported.mesh(&selected, &room)?.0.faces.is_empty());
        }
        Ok(())
    }

    #[test]
    fn selection_streams_unrelated_glb_payload() -> Result<()> {
        let (dir, mut asset, _) = fixture()?;
        let payload = 8 << 20;
        // glTF permits external mesh buffers in a GLB. Its first buffer is
        // the binary chunk. The selected mesh refers only to buffer one.
        asset["buffers"].as_array_mut().unwrap().insert(0, json!({"byteLength":payload}));
        for view in asset["bufferViews"].as_array_mut().unwrap() { view["buffer"] = json!(1); }
        let glb = gltf::binary::Glb {
            header: gltf::binary::Header { magic: *b"glTF", version: 2, length: 0 },
            json: serde_json::to_vec(&asset)?.into(),
            bin: Some(vec![0; payload].into()),
        };
        glb.to_writer(std::fs::File::create(dir.path().join("part.glb"))?)?;
        drop(glb);
        let path = dir.path().join("part.glb");
        let mut bytes = std::fs::read(&path)?;
        bytes.extend_from_slice(b"\x04\0\0\0TESTabcd\0\0\0\0MORE");
        let length = u32::try_from(bytes.len())?;
        bytes[8..12].copy_from_slice(&length.to_le_bytes());
        std::fs::write(path, bytes)?;
        let mut source = scene(json!({"geo":"bevel","input":"car/#1","width":0.05}));
        source["geometry"].as_object_mut().unwrap().clear();
        source["nodes"][0]["children"][0]["file"] = json!("part.glb");
        let scene: Scene = serde_json::from_value(source)?;
        let room = Budget::new(512 << 10);
        let mut imported = Sources::new(&scene, dir.path(), &room);
        let (result, peak) = crate::test_heap::peak(|| -> Result<_> {
            let selected = imported.select("car/#1", &mut FileInputs::new(), &room)?;
            imported.mesh(&selected, &room)
        });
        let (mesh, _charge) = result?;
        assert!(!mesh.faces.is_empty());
        assert!(peak <= 512 << 10, "unrelated GLB binary data allocated {peak} bytes");
        Ok(())
    }

    #[test]
    fn a_cached_imported_operation_builds_no_operand_mesh() -> Result<()> {
        let (dir, _, _) = fixture()?;
        let authored =
            scene(json!({"geo":"boolean","operation":"difference","inputs":["car/#1","tool"]}));
        let expand = || -> Result<(Value, usize)> {
            let mut document = authored.clone();
            super::super::RESOLVED.with(|count| count.set(0));
            expand_standard_geometry(&mut document, dir.path())?;
            Ok((document, super::super::RESOLVED.with(std::cell::Cell::get)))
        };
        let (first, _) = expand()?;
        let (warm, built) = expand()?;
        assert_eq!(built, 0, "a cache hit must not build its operands");
        assert_eq!(first, warm);
        Ok(())
    }

    #[test]
    fn imported_operand_invalidation_tracks_model_and_buffer_bytes() -> Result<()> {
        let (dir, mut asset, mut bytes) = fixture()?;
        let authored =
            scene(json!({"geo":"boolean","operation":"difference","inputs":["car/#1","tool"]}));
        let expand = || -> Result<(Vec3, FileInputs, vork_inputs::Receipt)> {
            let receipt = vork_inputs::Receipt::default();
            let _capture = receipt.enter();
            let mut document = authored.clone();
            let sources = expand_standard_geometry(&mut document, dir.path())?;
            Ok((bounds(&points(&document)?)[0], sources, receipt))
        };
        let (lo, original, receipt) = expand()?;
        assert!(receipt.valid());
        asset["nodes"][1]["translation"] = json!([1, 2, 0]);
        write_fixture(dir.path(), &asset)?;
        assert!(!receipt.valid());
        let (shifted, changed, receipt) = expand()?;
        assert!(receipt.valid());
        let gltf = dir.path().join("part.gltf");
        let bin = dir.path().join("part.bin");
        assert_ne!(original[&gltf].digest, changed[&gltf].digest);
        assert!(shifted.abs_diff_eq(lo + Vec3::Y * 2., 2e-5));
        for position in bytes[..24 * 12].chunks_exact_mut(12) {
            let z = f32::from_le_bytes(position[8..12].try_into().unwrap());
            position[8..12].copy_from_slice(&(z * 0.5).to_le_bytes());
        }
        std::fs::write(&bin, bytes)?;
        assert!(!receipt.valid());
        let (edited, sidecar, _) = expand()?;
        assert_ne!(changed[&bin].digest, sidecar[&bin].digest);
        assert!(edited.abs_diff_eq(shifted + Vec3::Z * 2., 2e-5));
        Ok(())
    }
}
