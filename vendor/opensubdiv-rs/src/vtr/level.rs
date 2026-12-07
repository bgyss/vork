//! Topology of a single refinement level (port of `opensubdiv/vtr/level.h`).

use std::collections::HashMap;
use vork_limits::host::{Entry, Error as HostError, Phase};

use crate::sdc::{Crease, SHARPNESS_INFINITE};
use crate::{Index, INDEX_INVALID};

/// Errors reported when constructing or validating topology.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TopologyError {
    /// An allocating phase could not obtain its host reservation or buffer.
    Host(vork_limits::host::Error),
    /// A face has fewer than three vertices.
    DegenerateFace {
        /// Index of the offending face.
        face: usize,
        /// Number of vertices the face was given.
        size: usize,
    },
    /// A face refers to a vertex index out of range.
    VertexIndexOutOfRange {
        /// Index of the offending face.
        face: usize,
        /// The out-of-range vertex index.
        vertex: Index,
    },
    /// A face uses the same vertex more than once.
    RepeatedVertexInFace {
        /// Index of the offending face.
        face: usize,
        /// The vertex index that appears more than once.
        vertex: Index,
    },
    /// The flattened face-vertex array does not match the per-face counts.
    FaceVertexCountMismatch {
        /// Total face-vertex count implied by the per-face vertex counts.
        expected: usize,
        /// Length of the flattened face-vertex array actually given.
        actual: usize,
    },
    /// The Loop scheme requires a purely triangular mesh.
    NonTriangularFaceForLoop {
        /// Index of the offending face.
        face: usize,
        /// Number of vertices of that face.
        size: usize,
    },
    /// A crease/corner/hole descriptor entry refers to an invalid component.
    InvalidDescriptorIndex {
        /// Name of the descriptor field holding the invalid index.
        what: &'static str,
        /// The invalid component index.
        index: Index,
    },
    /// A crease was specified between two vertices not connected by an edge.
    CreaseEdgeNotFound {
        /// The vertex pair for which no edge exists.
        vertices: [Index; 2],
    },
    /// A face-varying channel's value array does not have one entry per
    /// face-vertex.
    FVarValueCountMismatch {
        /// Index of the offending face-varying channel.
        channel: usize,
        /// Number of face-vertices in the mesh.
        expected: usize,
        /// Length of the channel's index array.
        actual: usize,
    },
    /// The split value topology cannot be addressed with 32-bit indices.
    FVarIndexOverflow,
    /// A face-varying channel refers to a value index out of range.
    FVarValueIndexOutOfRange {
        /// Index of the offending face-varying channel.
        channel: usize,
        /// The out-of-range face-varying value index.
        index: Index,
    },
    /// Building patches for a mesh with non-quad faces requires at least one
    /// level of refinement, and every non-quad face to be patched must have
    /// been refined: one left out of
    /// `TopologyRefiner::refine_adaptive_selected` has no patch.
    PatchesRequireRefinement,
    /// A patch would lie deeper below its ptex face than a patch table
    /// stores (`PatchParam::MAX_DEPTH`): uniform refinement past that
    /// depth cannot be patched.
    PatchDepthTooDeep {
        /// The depth of the offending patch.
        depth: usize,
        /// The deepest depth a patch table stores.
        max: usize,
    },
    /// Face-varying patches were requested for a channel the refiner does
    /// not have.
    FVarChannelOutOfRange {
        /// The offending channel index.
        channel: usize,
        /// The number of face-varying channels of the refiner.
        num_channels: usize,
    },
    /// A limit stencil was requested on a ptex face the patch table does
    /// not have.
    PtexFaceOutOfRange {
        /// The offending ptex face index.
        ptex_face: Index,
        /// The number of ptex faces of the patch table.
        num_faces: usize,
    },
    /// A selected face passed to
    /// `PatchTableFactory::create_with_options_selected` is not a face of
    /// the base level.
    SelectedFaceOutOfRange {
        /// The offending face index.
        face: Index,
        /// The number of faces of the base level.
        num_faces: usize,
    },
    /// A limit stencil was requested at a location lying in a hole, or on
    /// a face a selected-face patch table leaves out, where no patch
    /// covers the limit surface.
    LimitLocationInHole {
        /// The ptex face of the offending location.
        ptex_face: Index,
        /// Position of the location across all requested location arrays,
        /// i.e. the index its stencil would have had.
        location: usize,
    },
}

impl From<vork_limits::host::Error> for TopologyError {
    fn from(e: vork_limits::host::Error) -> Self { Self::Host(e) }
}

impl std::fmt::Display for TopologyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TopologyError::Host(e) => std::fmt::Display::fmt(e, f),
            TopologyError::FVarIndexOverflow => f.write_str("split face-varying indices exceed u32"),
            TopologyError::DegenerateFace { face, size } => {
                write!(f, "face {face} is degenerate ({size} vertices)")
            }
            TopologyError::VertexIndexOutOfRange { face, vertex } => {
                write!(f, "face {face} refers to out-of-range vertex {vertex}")
            }
            TopologyError::RepeatedVertexInFace { face, vertex } => {
                write!(f, "face {face} uses vertex {vertex} more than once")
            }
            TopologyError::FaceVertexCountMismatch { expected, actual } => {
                write!(
                    f,
                    "face-vertex array length {actual} does not match per-face counts (expected {expected})"
                )
            }
            TopologyError::NonTriangularFaceForLoop { face, size } => {
                write!(
                    f,
                    "Loop scheme requires triangles, but face {face} has {size} vertices"
                )
            }
            TopologyError::InvalidDescriptorIndex { what, index } => {
                write!(f, "descriptor {what} index {index} is out of range")
            }
            TopologyError::CreaseEdgeNotFound { vertices } => {
                write!(
                    f,
                    "no edge between vertices {} and {} for crease",
                    vertices[0], vertices[1]
                )
            }
            TopologyError::FVarValueCountMismatch {
                channel,
                expected,
                actual,
            } => {
                write!(
                    f,
                    "face-varying channel {channel} has {actual} value indices (expected {expected}, one per face-vertex)"
                )
            }
            TopologyError::FVarValueIndexOutOfRange { channel, index } => {
                write!(
                    f,
                    "face-varying channel {channel} refers to out-of-range value index {index}"
                )
            }
            TopologyError::PatchesRequireRefinement => {
                write!(
                    f,
                    "patches for meshes with non-quad faces require at least one refinement level"
                )
            }
            TopologyError::PatchDepthTooDeep { depth, max } => {
                write!(
                    f,
                    "a patch at depth {depth} is deeper than patch tables support ({max})"
                )
            }
            TopologyError::FVarChannelOutOfRange {
                channel,
                num_channels,
            } => {
                write!(
                    f,
                    "face-varying channel {channel} is out of range (the refiner has {num_channels})"
                )
            }
            TopologyError::PtexFaceOutOfRange {
                ptex_face,
                num_faces,
            } => {
                write!(
                    f,
                    "ptex face {ptex_face} is out of range (the patch table has {num_faces} ptex faces)"
                )
            }
            TopologyError::SelectedFaceOutOfRange { face, num_faces } => {
                write!(
                    f,
                    "selected face {face} is out of range (the base level has {num_faces} faces)"
                )
            }
            TopologyError::LimitLocationInHole {
                ptex_face,
                location,
            } => {
                write!(
                    f,
                    "limit location {location} lies in a hole of ptex face {ptex_face}"
                )
            }
        }
    }
}

impl std::error::Error for TopologyError {}

/// A complete specification of the topology of one level of refinement
/// (`Vtr::internal::Level`).
///
/// All neighborhood *relations* between the three component types (vertices,
/// edges, faces) are stored as flat arrays with companion offset arrays
/// ("CSR" layout), exactly as in OpenSubdiv:
///
/// * face-verts:  vertices incident each face, in winding order
/// * face-edges:  edges incident each face (edge `i` joins corners `i` and `i+1`)
/// * edge-verts:  the two vertices at the ends of each edge
/// * edge-faces:  faces incident each edge
/// * vert-faces:  faces incident each vertex
/// * vert-edges:  edges incident each vertex
///
/// Per-component *sharpness* is stored for edges and vertices; boundary
/// status is derived from the relations.
#[derive(Debug, Clone, Default)]
pub struct Level {
    num_vertices: usize,

    face_vert_offsets: Vec<u32>,
    face_verts: Vec<Index>,
    face_edges: Vec<Index>,

    edge_verts: Vec<[Index; 2]>,
    edge_face_offsets: Vec<u32>,
    edge_faces: Vec<Index>,

    vert_face_offsets: Vec<u32>,
    vert_faces: Vec<Index>,
    vert_edge_offsets: Vec<u32>,
    vert_edges: Vec<Index>,

    edge_sharpness: Vec<f32>,
    vert_sharpness: Vec<f32>,

    face_holes: Vec<bool>,
}

/// Typed destinations common to counting and filling. A stage may release
/// scratch before the following stage retains its output.
fn face_storage(faces: usize, corners: usize) -> Result<(Phase, [Entry<Index>; 3]), HostError> {
    let mut phase = Phase::default();
    let offsets = phase.array(faces.checked_add(1).ok_or(HostError::Layout)?)?;
    let vertices = phase.array(corners)?;
    let edges = phase.array(corners)?;
    Ok((phase, [offsets, vertices, edges]))
}

fn edge_lookup(corners: usize) -> Result<(Phase, Entry<Index>), HostError> {
    let mut phase = Phase::default();
    let lookup = phase.array(corners.checked_mul(2).ok_or(HostError::Layout)?)?;
    Ok((phase, lookup))
}

fn edge_pairs(count: usize) -> Result<(Phase, Entry<[Index; 2]>), HostError> {
    let mut phase = Phase::default();
    let pairs = phase.array(count)?;
    Ok((phase, pairs))
}

fn relation_storage(rows: usize, entries: usize) -> Result<(Phase, [Entry<Index>; 2]), HostError> {
    Index::try_from(entries).map_err(|_| HostError::Layout)?;
    let mut phase = Phase::default();
    let offsets = phase.array(rows.checked_add(1).ok_or(HostError::Layout)?)?;
    let values = phase.array(entries)?;
    Ok((phase, [offsets, values]))
}

fn component_storage(edges: usize, vertices: usize, faces: usize)
    -> Result<(Phase, Entry<f32>, Entry<f32>, Entry<bool>), HostError>
{
    let mut phase = Phase::default();
    let edge = phase.array(edges)?;
    let vertex = phase.array(vertices)?;
    let holes = phase.array(faces)?;
    Ok((phase, edge, vertex, holes))
}

impl Level {
    /// Exact peak and retained allocator bytes for building one level from
    /// validated counts. The caller owns the incoming corner arrays.
    pub fn allocation_sizes(vertices: usize, edges: usize, faces: usize, corners: usize)
        -> Result<(usize, usize), TopologyError>
    {
        Index::try_from(corners).map_err(|_| HostError::Layout)?;
        Index::try_from(faces).map_err(|_| HostError::Layout)?;
        let face = face_storage(faces, corners)?.0;
        let candidates = edge_pairs(corners)?.0;
        let lookup = edge_lookup(corners)?.0;
        let discovery = face.bytes().checked_add(candidates.bytes())
            .and_then(|n| n.checked_add(lookup.bytes())).ok_or(HostError::Layout)?;
        let endpoints = edges.checked_mul(2).ok_or(HostError::Layout)?;
        let retained_edges = face.and(edge_pairs(edges)?.0)?;
        let copy = retained_edges.bytes().checked_add(candidates.bytes()).ok_or(HostError::Layout)?;
        let retained = retained_edges
            .and(relation_storage(edges, corners)?.0)?
            .and(relation_storage(vertices, corners)?.0)?
            .and(relation_storage(vertices, endpoints)?.0)?
            .and(component_storage(edges, vertices, faces)?.0)?.bytes();
        Ok((discovery.max(copy).max(retained), retained))
    }

    /// Build a level from raw face-vertex topology (the core of
    /// `Vtr::internal::Level`'s construction from a descriptor): every other
    /// relation (edges and all adjacencies) is derived from it.
    pub fn from_face_vertices(
        num_vertices: usize,
        verts_per_face: &[usize],
        face_verts: &[Index],
    ) -> Result<Level, TopologyError> {
        crate::Storage::unbounded(|storage| Self::from_face_vertices_in(storage, num_vertices, verts_per_face, face_verts))
    }

    pub(crate) fn from_face_vertices_in(
        storage: &mut crate::Storage,
        num_vertices: usize,
        verts_per_face: &[usize],
        face_verts: &[Index],
    ) -> Result<Level, TopologyError> {
        let expected = verts_per_face.iter().try_fold(0usize, |a, &b| a.checked_add(b)).ok_or(vork_limits::host::Error::Layout)?;
        if expected != face_verts.len() {
            return Err(TopologyError::FaceVertexCountMismatch {
                expected,
                actual: face_verts.len(),
            });
        }

        let num_faces = verts_per_face.len();
        // Both face and corner indices have to be representable before making a level.
        u32::try_from(expected).map_err(|_| vork_limits::host::Error::Layout)?;
        u32::try_from(num_faces).map_err(|_| vork_limits::host::Error::Layout)?;
        let (phase, [offsets, vertices, edges]) = face_storage(num_faces, expected)?;
        let mut phase = phase.reserve(storage.room, "refiner face topology")?;
        let mut level = Level {
            num_vertices,
            face_vert_offsets: phase.buffer(offsets)?.retain(&mut storage.owned),
            face_verts: phase.fill(vertices, |i| face_verts[i])?.retain(&mut storage.owned),
            face_edges: phase.fill(edges, |_| INDEX_INVALID)?.retain(&mut storage.owned),
            ..Default::default()
        };

        // Face-vert offsets, with validation.
        let mut offset = 0u32;
        level.face_vert_offsets.push(0);
        for (f, &size) in verts_per_face.iter().enumerate() {
            if size < 3 {
                return Err(TopologyError::DegenerateFace { face: f, size });
            }
            let corners = &face_verts[offset as usize..offset as usize + size];
            for (i, &v) in corners.iter().enumerate() {
                if v as usize >= num_vertices {
                    return Err(TopologyError::VertexIndexOutOfRange { face: f, vertex: v });
                }
                if corners[..i].contains(&v) {
                    return Err(TopologyError::RepeatedVertexInFace { face: f, vertex: v });
                }
            }
            offset += size as u32;
            level.face_vert_offsets.push(offset);
        }

        // Derive edges: one per unique (unordered) vertex pair traversed
        // along face boundaries, numbered in order of first encounter.
        // (vork patch: every allocation here is sized exactly from the
        // corner count, so a caller can count what building a level holds.
        // An open-addressed table of two slots per corner holds edge ids;
        // the edges, at most one per corner, are then copied to exactly
        // their count. See PROVENANCE.md.)
        let (lookup_phase, lookup) = edge_lookup(expected)?;
        let (candidate_phase, candidates) = edge_pairs(expected)?;
        let mut phase = lookup_phase.and(candidate_phase)?.reserve(storage.room, "refiner edge discovery")?;
        let mut table = phase.fill(lookup, |_| INDEX_INVALID)?;
        let slots = table.len();
        let mut edge_verts = phase.buffer(candidates)?;
        for f in 0..num_faces {
            let (start, end) = level.face_vert_range(f);
            let n = end - start;
            for i in 0..n {
                let a = level.face_verts[start + i];
                let b = level.face_verts[start + (i + 1) % n];
                let key = (a.min(b), a.max(b));
                let mut slot = edge_slot(key, slots);
                let edge = loop {
                    let e = table[slot];
                    if e == INDEX_INVALID {
                        let e = edge_verts.len() as Index;
                        edge_verts.push([a, b]);
                        table[slot] = e;
                        break e;
                    }
                    let [x, y] = edge_verts[e as usize];
                    if (x.min(y), x.max(y)) == key {
                        break e;
                    }
                    slot = if slot + 1 == slots { 0 } else { slot + 1 };
                };
                level.face_edges[start + i] = edge;
            }
        }
        drop(table);
        let (phase, endpoints) = edge_pairs(edge_verts.len())?;
        level.edge_verts = phase.reserve(storage.room, "refiner edge vertices")?
            .fill(endpoints, |i| edge_verts[i])?.retain(&mut storage.owned);
        drop(edge_verts);

        let num_edges = level.edge_verts.len();

        // The face relations enumerate (row, face) in face order.
        (level.edge_face_offsets, level.edge_faces) = adjacency(storage, num_edges, expected,
            || face_pairs(&level.face_vert_offsets, &level.face_edges))?;
        (level.vert_face_offsets, level.vert_faces) = adjacency(storage, num_vertices, expected,
            || face_pairs(&level.face_vert_offsets, &level.face_verts))?;
        let endpoints = num_edges.checked_mul(2).ok_or(vork_limits::host::Error::Layout)?;
        (level.vert_edge_offsets, level.vert_edges) = adjacency(storage, num_vertices, endpoints,
            || level.edge_verts.iter().enumerate().flat_map(|(e, ends)| ends.map(|v| (v, e as Index))))?;

        let (phase, edges, vertices, holes) = component_storage(num_edges, num_vertices, num_faces)?;
        let mut phase = phase.reserve(storage.room, "refiner component tags")?;
        level.edge_sharpness = phase.fill(edges, |_| 0.)?.retain(&mut storage.owned);
        level.vert_sharpness = phase.fill(vertices, |_| 0.)?.retain(&mut storage.owned);
        level.face_holes = phase.fill(holes, |_| false)?.retain(&mut storage.owned);

        Ok(level)
    }

    // ------------------------------------------------------------------
    //  Sizes
    // ------------------------------------------------------------------

    /// Number of vertices in this level (`GetNumVertices`).
    pub fn num_vertices(&self) -> usize {
        self.num_vertices
    }

    /// Number of edges in this level (`GetNumEdges`).
    pub fn num_edges(&self) -> usize {
        self.edge_verts.len()
    }

    /// Number of faces in this level (`GetNumFaces`).
    pub fn num_faces(&self) -> usize {
        self.face_vert_offsets.len().saturating_sub(1)
    }

    /// Total number of face-vertex pairs (`GetNumFaceVerticesTotal`).
    pub fn num_face_vertices_total(&self) -> usize {
        self.face_verts.len()
    }

    // ------------------------------------------------------------------
    //  Relations
    // ------------------------------------------------------------------

    fn face_vert_range(&self, face: usize) -> (usize, usize) {
        (
            self.face_vert_offsets[face] as usize,
            self.face_vert_offsets[face + 1] as usize,
        )
    }

    pub(crate) fn corner_vertices(&self) -> &[Index] {
        &self.face_verts
    }

    /// The offset of the first corner of `face` in the level's
    /// face-vertex array (the corners of face `f` occupy
    /// `face_vertices_offset(f)..face_vertices_offset(f + 1)`).
    pub fn face_vertices_offset(&self, face: usize) -> usize {
        self.face_vert_offsets[face] as usize
    }

    /// The vertices of `face`, in winding order.
    pub fn face_vertices(&self, face: usize) -> &[Index] {
        let (s, e) = self.face_vert_range(face);
        &self.face_verts[s..e]
    }

    /// The edges of `face`: edge `i` connects corners `i` and `(i+1) % n`.
    pub fn face_edges(&self, face: usize) -> &[Index] {
        let (s, e) = self.face_vert_range(face);
        &self.face_edges[s..e]
    }

    /// The two end vertices of `edge`, in the winding order of the first
    /// face that introduced the edge.
    pub fn edge_vertices(&self, edge: usize) -> [Index; 2] {
        self.edge_verts[edge]
    }

    /// The faces incident `edge`.
    pub fn edge_faces(&self, edge: usize) -> &[Index] {
        let s = self.edge_face_offsets[edge] as usize;
        let e = self.edge_face_offsets[edge + 1] as usize;
        &self.edge_faces[s..e]
    }

    /// The faces incident `vertex`.
    pub fn vertex_faces(&self, vertex: usize) -> &[Index] {
        let s = self.vert_face_offsets[vertex] as usize;
        let e = self.vert_face_offsets[vertex + 1] as usize;
        &self.vert_faces[s..e]
    }

    /// The edges incident `vertex`.
    pub fn vertex_edges(&self, vertex: usize) -> &[Index] {
        let s = self.vert_edge_offsets[vertex] as usize;
        let e = self.vert_edge_offsets[vertex + 1] as usize;
        &self.vert_edges[s..e]
    }

    /// Find the edge connecting `v0` and `v1` (`Level::findEdge`).
    pub fn find_edge(&self, v0: Index, v1: Index) -> Option<Index> {
        self.vertex_edges(v0 as usize).iter().copied().find(|&e| {
            let ev = self.edge_verts[e as usize];
            (ev[0] == v0 && ev[1] == v1) || (ev[0] == v1 && ev[1] == v0)
        })
    }

    /// The vertex at the end of `edge` opposite `vertex`.
    pub fn edge_opposite_vertex(&self, edge: usize, vertex: Index) -> Index {
        let ev = self.edge_verts[edge];
        if ev[0] == vertex {
            ev[1]
        } else {
            debug_assert_eq!(ev[1], vertex);
            ev[0]
        }
    }

    // ------------------------------------------------------------------
    //  Boundary queries
    // ------------------------------------------------------------------

    /// Is `edge` on a boundary (incident exactly one face)?
    pub fn is_edge_boundary(&self, edge: usize) -> bool {
        self.edge_faces(edge).len() == 1
    }

    /// Is `edge` non-manifold (incident more than two faces)?
    pub fn is_edge_non_manifold(&self, edge: usize) -> bool {
        self.edge_faces(edge).len() > 2
    }

    /// Is `vertex` non-manifold: incident a non-manifold edge, or whose
    /// incident faces do not form a single fan — a closed ring (as many
    /// edges as faces, none on a boundary) or one open fan bounded by two
    /// boundary edges? Vertices shared by otherwise separate fans ("bow
    /// ties") and dangling edges are non-manifold.
    pub fn is_vertex_non_manifold(&self, vertex: usize) -> bool {
        let edges = self.vertex_edges(vertex);
        let faces = self.vertex_faces(vertex);
        let mut boundary_edges = 0;
        for &e in edges {
            match self.edge_faces(e as usize).len() {
                0 => return true,
                1 => boundary_edges += 1,
                2 => {}
                _ => return true,
            }
        }
        if faces.is_empty() {
            return false; // an isolated vertex
        }
        let counts_ok = (boundary_edges == 0 && edges.len() == faces.len())
            || (boundary_edges == 2 && edges.len() == faces.len() + 1);
        !counts_ok || self.vertex_fans(vertex).1 > 1
    }

    /// The edges of `face` incident `vertex` (two per occurrence of the
    /// vertex in the face).
    fn face_edges_at_vertex(&self, face: usize, vertex: Index) -> impl Iterator<Item = Index> + '_ {
        let fv = self.face_vertices(face);
        let fe = self.face_edges(face);
        let n = fv.len();
        (0..n)
            .filter(move |&i| fv[i] == vertex)
            .flat_map(move |i| [fe[i], fe[(i + n - 1) % n]])
    }

    /// Partition the faces incident `vertex` into *fans*: sets of faces
    /// connected across manifold (two-face) edges incident the vertex.
    /// Returns the fan of each entry of [`Self::vertex_faces`] and the
    /// number of fans. Linear in the size of the vertex's neighborhood.
    fn vertex_fans(&self, vertex: usize) -> (Vec<usize>, usize) {
        let faces = self.vertex_faces(vertex);
        let slot: HashMap<Index, usize> = faces.iter().enumerate().map(|(i, &f)| (f, i)).collect();
        let mut fan = vec![usize::MAX; faces.len()];
        let mut num_fans = 0;
        let mut stack = Vec::new();
        for seed in 0..faces.len() {
            if fan[seed] != usize::MAX {
                continue;
            }
            fan[seed] = num_fans;
            stack.push(seed);
            while let Some(i) = stack.pop() {
                for e in self.face_edges_at_vertex(faces[i] as usize, vertex as Index) {
                    let edge_faces = self.edge_faces(e as usize);
                    if edge_faces.len() != 2 {
                        continue;
                    }
                    for &other in edge_faces {
                        if let Some(&j) = slot.get(&other) {
                            if fan[j] == usize::MAX {
                                fan[j] = num_fans;
                                stack.push(j);
                            }
                        }
                    }
                }
            }
            num_fans += 1;
        }
        (fan, num_fans)
    }

    /// Does non-manifold `vertex` lie on a *non-manifold crease*: exactly
    /// two non-manifold edges, no boundary edges, and every fan of faces
    /// around it bounded by those two edges? Only then do the crease rules
    /// along the two edges describe the limit of every fan; a vertex also
    /// shared by a fan away from the crease must be pinned instead.
    fn is_vertex_non_manifold_crease(&self, vertex: usize) -> bool {
        let mut crease = Vec::with_capacity(2);
        for &e in self.vertex_edges(vertex) {
            match self.edge_faces(e as usize).len() {
                2 => {}
                n if n > 2 => crease.push(e),
                _ => return false,
            }
        }
        if crease.len() != 2 {
            return false;
        }
        let (fan, num_fans) = self.vertex_fans(vertex);
        let mut touches = vec![[false; 2]; num_fans];
        for (i, &f) in self.vertex_faces(vertex).iter().enumerate() {
            for e in self.face_edges_at_vertex(f as usize, vertex as Index) {
                if let Some(k) = crease.iter().position(|&c| c == e) {
                    touches[fan[i]][k] = true;
                }
            }
        }
        touches.iter().all(|&[a, b]| a && b)
    }

    /// Is `vertex` on a boundary (incident a boundary edge)?
    pub fn is_vertex_boundary(&self, vertex: usize) -> bool {
        self.vertex_edges(vertex)
            .iter()
            .any(|&e| self.is_edge_boundary(e as usize))
    }

    /// Is `vertex` a boundary corner (incident exactly one face)?
    pub fn is_vertex_corner(&self, vertex: usize) -> bool {
        self.vertex_faces(vertex).len() == 1 && self.is_vertex_boundary(vertex)
    }

    // ------------------------------------------------------------------
    //  Sharpness and holes
    // ------------------------------------------------------------------

    /// Sharpness assigned to `edge` ([`SHARPNESS_SMOOTH`](crate::sdc::SHARPNESS_SMOOTH)
    /// = smooth, [`SHARPNESS_INFINITE`](crate::sdc::SHARPNESS_INFINITE) = fully
    /// sharp).
    pub fn edge_sharpness(&self, edge: usize) -> f32 {
        self.edge_sharpness[edge]
    }

    /// Sharpness assigned to `vertex` (a corner weight).
    pub fn vertex_sharpness(&self, vertex: usize) -> f32 {
        self.vert_sharpness[vertex]
    }

    /// Assign `edge`'s sharpness, clamped to the valid range by
    /// [`Crease::clamp`].
    pub fn set_edge_sharpness(&mut self, edge: usize, sharpness: f32) {
        self.edge_sharpness[edge] = Crease::clamp(sharpness);
    }

    /// Assign `vertex`'s corner sharpness, clamped to the valid range by
    /// [`Crease::clamp`].
    pub fn set_vertex_sharpness(&mut self, vertex: usize, sharpness: f32) {
        self.vert_sharpness[vertex] = Crease::clamp(sharpness);
    }

    /// Is `face` tagged as a hole? Holes are subdivided but not rendered.
    pub fn is_face_hole(&self, face: usize) -> bool {
        self.face_holes[face]
    }

    /// Tag (or untag) `face` as a hole.
    pub fn set_face_hole(&mut self, face: usize, hole: bool) {
        self.face_holes[face] = hole;
    }

    /// Apply the boundary-interpolation rules by sharpening boundary edges
    /// (and, for `EdgeAndCorner`, pinning boundary corner vertices), and
    /// sharpen non-manifold features. Called once on the base level after
    /// construction, mirroring how Far applies
    /// `Sdc::Options::VtxBoundaryInterpolation`
    /// (`applyComponentTagsAndBoundarySharpness`).
    ///
    /// As in OpenSubdiv, non-manifold edges are made infinitely sharp —
    /// the surface is split along them like along a boundary — and every
    /// non-manifold vertex is made infinitely sharp too, except one lying
    /// on a non-manifold crease (exactly two non-manifold edges bounding
    /// every fan of faces around it), which follows the crease rule along
    /// them. Refinement propagates both to
    /// the children, so every level stays consistent.
    pub fn sharpen_boundaries(&mut self, crease: &Crease) {
        for e in 0..self.num_edges() {
            if self.is_edge_boundary(e) {
                self.edge_sharpness[e] = crease.sharpen_boundary_edge(self.edge_sharpness[e]);
            } else if self.is_edge_non_manifold(e) {
                self.edge_sharpness[e] = SHARPNESS_INFINITE;
            }
        }
        for v in 0..self.num_vertices() {
            if self.is_vertex_corner(v) {
                self.vert_sharpness[v] =
                    crease.sharpen_boundary_corner_vertex(self.vert_sharpness[v]);
            } else if self.is_vertex_non_manifold(v) && !self.is_vertex_non_manifold_crease(v) {
                self.vert_sharpness[v] = SHARPNESS_INFINITE;
            }
        }
    }

    /// The number of sharp edges incident `vertex`, and the sharpness values
    /// of all its incident edges gathered into `sharpness_out`.
    pub fn gather_vertex_edge_sharpness<'a>(
        &self,
        vertex: usize,
        sharpness_out: &'a mut Vec<f32>,
    ) -> &'a [f32] {
        sharpness_out.clear();
        for &e in self.vertex_edges(vertex) {
            sharpness_out.push(self.edge_sharpness[e as usize]);
        }
        sharpness_out
    }
}

/// The first table slot of edge `key` among `slots` (vork patch): a
/// multiplicative hash of the vertex pair, scaled to the table.
fn edge_slot(key: (Index, Index), slots: usize) -> usize {
    let h = ((key.0 as u64) << 32 | key.1 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    ((h as u128 * slots as u128) >> 64) as usize
}

fn face_pairs<'a>(offsets: &'a [Index], corners: &'a [Index]) -> impl Iterator<Item = (Index, Index)> + 'a {
    offsets.windows(2).enumerate().flat_map(move |(f, range)| {
        corners[range[0] as usize..range[1] as usize].iter().map(move |&v| (v, f as Index))
    })
}

/// Count and fill a CSR relation using its offsets as the insertion cursors.
fn adjacency<I: Iterator<Item = (Index, Index)>>(
    storage: &mut crate::Storage, rows: usize, entries: usize, pairs: impl Fn() -> I,
) -> Result<(Vec<Index>, Vec<Index>), TopologyError> {
    let (phase, [offsets, values]) = relation_storage(rows, entries)?;
    let mut reservation = phase.reserve(storage.room, "refiner adjacency")?;
    let mut offsets = reservation.fill(offsets, |_| 0u32)?;
    for (row, _) in pairs() {
        offsets[row as usize + 1] += 1;
    }
    for row in 0..rows {
        offsets[row + 1] += offsets[row];
    }
    debug_assert_eq!(offsets[rows] as usize, entries);
    let mut values = reservation.fill(values, |_| INDEX_INVALID)?;
    for (row, value) in pairs() {
        let cursor = &mut offsets[row as usize];
        values[*cursor as usize] = value;
        *cursor += 1;
    }
    offsets.rotate_right(1);
    offsets[0] = 0;
    Ok((offsets.retain(&mut storage.owned), values.retain(&mut storage.owned)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unit quad and a single triangle sharing an edge:
    ///
    /// ```text
    ///   3 ---- 2
    ///   |      | \
    ///   |      |  4
    ///   |      | /
    ///   0 ---- 1
    /// ```
    fn quad_and_tri() -> Level {
        Level::from_face_vertices(5, &[4, 3], &[0, 1, 2, 3, 1, 4, 2]).unwrap()
    }

    #[test]
    fn non_manifold_features_are_sharpened() {
        // Three quads sharing edge 0-1 (a "T" fin), and a fourth quad
        // touching the fin only at vertex 3 (a bow tie).
        let mut level = Level::from_face_vertices(
            11,
            &[4, 4, 4, 4],
            &[0, 1, 2, 3, 1, 0, 4, 5, 0, 1, 6, 7, 3, 8, 9, 10],
        )
        .unwrap();
        let seam = level.find_edge(0, 1).unwrap() as usize;
        assert!(level.is_edge_non_manifold(seam));
        for v in [0, 1, 3] {
            assert!(level.is_vertex_non_manifold(v), "vertex {v}");
        }
        for v in [2, 4, 5, 6, 7, 8] {
            assert!(!level.is_vertex_non_manifold(v), "vertex {v}");
        }
        // The quad and triangle of the helper mesh are manifold throughout.
        let manifold = quad_and_tri();
        assert!((0..5).all(|v| !manifold.is_vertex_non_manifold(v)));

        level.sharpen_boundaries(&Crease::new(crate::sdc::Options::default()));
        assert!(Crease::is_infinite(level.edge_sharpness(seam)));
        for v in [0, 1, 3] {
            assert!(Crease::is_infinite(level.vertex_sharpness(v)), "vertex {v}");
        }
        assert_eq!(level.vertex_sharpness(2), 0.0);
    }

    #[test]
    fn non_manifold_crease_vertex_is_not_pinned() {
        // Three 2x1 fins sharing a seam 0-1-2: the middle seam vertex lies
        // on a crease of exactly two non-manifold edges and keeps its
        // sharpness; the seam ends are pinned.
        let mut face_verts = Vec::new();
        for k in 0..3 {
            let b = 3 + 3 * k;
            face_verts.extend_from_slice(&[0, 1, b + 1, b, 1, 2, b + 2, b + 1]);
        }
        let mut level = Level::from_face_vertices(12, &[4; 6], &face_verts).unwrap();
        assert!(level.is_vertex_non_manifold(1));
        level.sharpen_boundaries(&Crease::new(crate::sdc::Options::default()));
        assert_eq!(level.vertex_sharpness(1), 0.0);
        assert!(Crease::is_infinite(level.vertex_sharpness(0)));
        assert!(Crease::is_infinite(level.vertex_sharpness(2)));
    }

    #[test]
    fn non_manifold_crease_vertex_with_a_separate_fan_is_pinned() {
        // The three-fin seam, plus a closed tetrahedron touching only the
        // middle seam vertex: that vertex's two non-manifold edges do not
        // bound the tetrahedron's fan, so it is pinned.
        let mut face_verts = Vec::new();
        let mut verts_per_face = vec![4usize; 6];
        for k in 0..3 {
            let b = 3 + 3 * k;
            face_verts.extend_from_slice(&[0, 1, b + 1, b, 1, 2, b + 2, b + 1]);
        }
        face_verts.extend_from_slice(&[1, 12, 13, 1, 13, 14, 1, 14, 12, 12, 14, 13]);
        verts_per_face.extend_from_slice(&[3; 4]);
        let mut level = Level::from_face_vertices(15, &verts_per_face, &face_verts).unwrap();
        assert!(level.is_vertex_non_manifold(1));
        assert!(!level.is_vertex_non_manifold(12));
        level.sharpen_boundaries(&Crease::new(crate::sdc::Options::default()));
        assert!(Crease::is_infinite(level.vertex_sharpness(1)));
        assert_eq!(level.vertex_sharpness(12), 0.0);
    }

    #[test]
    fn high_valence_vertices_are_classified() {
        // A closed fan of 4000 triangles around vertex 0 (a flattened
        // double cone), and the same fan split into two halves sharing only
        // the pole: fan detection stays linear in the valence.
        let n = 4000u32;
        let mut face_verts = Vec::new();
        for i in 0..n {
            face_verts.extend_from_slice(&[0, 1 + i, 1 + (i + 1) % n]);
        }
        let level =
            Level::from_face_vertices(1 + n as usize, &vec![3; n as usize], &face_verts).unwrap();
        assert!(!level.is_vertex_non_manifold(0));

        // Two open fans sharing the pole: a bow tie.
        let mut face_verts = Vec::new();
        for half in 0..2 {
            let b = 1 + half * (n + 1);
            for i in 0..n {
                face_verts.extend_from_slice(&[0, b + i, b + i + 1]);
            }
        }
        let level = Level::from_face_vertices(
            1 + 2 * (n as usize + 1),
            &vec![3; 2 * n as usize],
            &face_verts,
        )
        .unwrap();
        assert!(level.is_vertex_non_manifold(0));
    }

    #[test]
    fn build_relations() {
        let level = quad_and_tri();
        assert_eq!(level.num_vertices(), 5);
        assert_eq!(level.num_faces(), 2);
        assert_eq!(level.num_edges(), 6);

        assert_eq!(level.face_vertices(0), &[0, 1, 2, 3]);
        assert_eq!(level.face_vertices(1), &[1, 4, 2]);

        let shared = level.find_edge(1, 2).unwrap();
        assert_eq!(level.edge_faces(shared as usize), &[0, 1]);
        assert!(!level.is_edge_boundary(shared as usize));

        let boundary = level.find_edge(0, 1).unwrap();
        assert!(level.is_edge_boundary(boundary as usize));

        assert_eq!(level.vertex_faces(1), &[0, 1]);
        assert_eq!(level.vertex_edges(1).len(), 3);
        assert!(level.is_vertex_boundary(0));
        assert!(level.is_vertex_corner(0));
        assert!(!level.is_vertex_corner(1));
    }

    #[test]
    fn count_only_level_matches_build_capacity_and_retention() {
        let corners = [0, 1, 2, 3, 1, 4, 2];
        let (peak, retained) = Level::allocation_sizes(5, 6, 2, corners.len()).unwrap();
        for budget in [peak - 1, peak] {
            let room = vork_limits::host::Budget::new(budget);
            {
                let mut storage = crate::Storage::new(&room);
                let result = Level::from_face_vertices_in(&mut storage, 5, &[4, 3], &corners);
                if budget == peak {
                    result.unwrap();
                    assert_eq!(budget - room.available(), retained);
                } else {
                    assert!(matches!(result, Err(TopologyError::Host(HostError::Capacity { .. }))));
                }
            }
            assert_eq!(room.available(), budget);
        }
    }

    #[test]
    fn level_refuses_the_whole_face_phase_before_copying_corners() {
        let bytes = (2 + 3 + 3) * size_of::<Index>();
        let room = vork_limits::host::Budget::new(bytes - 1);
        let mut storage = crate::Storage::new(&room);
        let result = Level::from_face_vertices_in(&mut storage, 3, &[3], &[0, 1, 2]);
        assert!(matches!(result, Err(TopologyError::Host(vork_limits::host::Error::Capacity {
            phase: "refiner face topology", requested, available,
        })) if requested == bytes && available == bytes - 1));
        assert_eq!(room.available(), bytes - 1);
    }

    #[test]
    fn adjacency_admits_both_arrays_before_visiting_incidence() {
        let bytes = 8 * size_of::<Index>(); // Five offsets and three entries.
        let short = vork_limits::host::Budget::new(bytes - 1);
        let mut storage = crate::Storage::new(&short);
        let result = adjacency(&mut storage, 4, 3, || -> std::iter::Empty<(Index, Index)> {
            panic!("incidence visited before admission")
        });
        assert!(matches!(result, Err(TopologyError::Host(vork_limits::host::Error::Capacity {
            phase: "refiner adjacency", requested, available,
        })) if requested == bytes && available == bytes - 1));
        assert_eq!(short.available(), bytes - 1);

        let room = vork_limits::host::Budget::new(bytes);
        let mut storage = crate::Storage::new(&room);
        let relation = adjacency(&mut storage, 4, 3, || [(2, 8), (0, 3), (2, 5)].into_iter()).unwrap();
        assert_eq!(relation, (vec![0, 1, 1, 3, 3], vec![3, 8, 5]));
        assert_eq!(room.available(), 0);
        drop(relation);
        drop(storage);
        assert_eq!(room.available(), bytes);
    }

    #[test]
    fn rejects_bad_topology() {
        assert!(matches!(
            Level::from_face_vertices(3, &[2], &[0, 1]),
            Err(TopologyError::DegenerateFace { .. })
        ));
        assert!(matches!(
            Level::from_face_vertices(2, &[3], &[0, 1, 2]),
            Err(TopologyError::VertexIndexOutOfRange { .. })
        ));
        assert!(matches!(
            Level::from_face_vertices(3, &[3], &[0, 1, 1]),
            Err(TopologyError::RepeatedVertexInFace { .. })
        ));
        assert!(matches!(
            Level::from_face_vertices(3, &[3], &[0, 1]),
            Err(TopologyError::FaceVertexCountMismatch { .. })
        ));
    }
}
