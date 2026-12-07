//! Primvar interpolation between refinement levels and onto the limit
//! surface (port of `opensubdiv/far/primvarRefiner.h`).

use super::topology_refiner::TopologyRefiner;
use crate::sdc::{
    Crease, EdgeNeighborhood, EdgeVertexMask, Scheme, Split, VertexNeighborhood, VertexVertexMask,
};
use crate::vtr::{Level, Refinement};
use crate::{Index, INDEX_INVALID};
use vork_limits::host::{Budget, Phase};

/// Interface for primvar data interpolated by [`PrimvarRefiner`].
///
/// This is the Rust equivalent of the duck-typed `Clear()` /
/// `AddWithWeight()` protocol used throughout OpenSubdiv's Far layer.
pub trait Primvar: Clone {
    /// Reset the value to zero.
    fn clear(&mut self);
    /// Accumulate `src` scaled by `weight`.
    fn add_with_weight(&mut self, src: &Self, weight: f32);
}

/// Combine the contributing values for one destination row. The traversal
/// uses the same mask for scalar primvars and variable-length stencils.
pub trait RowBuilder<T> {
    /// Failure to construct the destination.
    type Error;
    /// Visit each weighted contribution in interpolation order.
    fn weighted(
        &mut self,
        seed: &T,
        terms: impl FnOnce(&mut dyn FnMut(&T, f32)),
    ) -> Result<T, Self::Error>;
    /// Copy an unchanged value for a linear or incomplete neighbourhood.
    fn copy(&mut self, source: &T) -> Result<T, Self::Error>;
}

struct PrimvarBuilder;
impl<T: Primvar> RowBuilder<T> for PrimvarBuilder {
    type Error = vork_limits::host::Error;
    fn weighted(
        &mut self,
        seed: &T,
        terms: impl FnOnce(&mut dyn FnMut(&T, f32)),
    ) -> Result<T, Self::Error> {
        let mut value = seed.clone();
        value.clear();
        terms(&mut |source, weight| value.add_with_weight(source, weight));
        Ok(value)
    }
    fn copy(&mut self, source: &T) -> Result<T, Self::Error> {
        Ok(source.clone())
    }
}

impl Primvar for f32 {
    fn clear(&mut self) {
        *self = 0.0;
    }
    fn add_with_weight(&mut self, src: &Self, weight: f32) {
        *self += src * weight;
    }
}

impl Primvar for f64 {
    fn clear(&mut self) {
        *self = 0.0;
    }
    fn add_with_weight(&mut self, src: &Self, weight: f32) {
        *self += src * weight as f64;
    }
}

impl<const N: usize> Primvar for [f32; N] {
    fn clear(&mut self) {
        *self = [0.0; N];
    }
    fn add_with_weight(&mut self, src: &Self, weight: f32) {
        for (d, s) in self.iter_mut().zip(src) {
            *d += s * weight;
        }
    }
}

impl<const N: usize> Primvar for [f64; N] {
    fn clear(&mut self) {
        *self = [0.0; N];
    }
    fn add_with_weight(&mut self, src: &Self, weight: f32) {
        for (d, s) in self.iter_mut().zip(src) {
            *d += s * weight as f64;
        }
    }
}

/// Applies refinement operations to generic primvar data
/// (`Far::PrimvarRefiner`).
pub struct PrimvarRefiner<'a> {
    refiner: &'a TopologyRefiner,
}

impl<'a> PrimvarRefiner<'a> {
    /// Create a primvar refiner driven by the topology of `refiner`.
    pub fn new(refiner: &'a TopologyRefiner) -> Self {
        Self { refiner }
    }

    /// The refiner this primvar refiner was created with
    /// (`GetTopologyRefiner`).
    pub fn topology_refiner(&self) -> &TopologyRefiner {
        self.refiner
    }

    /// Space for the vertex pass given the maximum incident edge and face
    /// counts. Its last vertex is emitted while all mask arrays are live.
    pub fn vertex_mask_storage(edges: usize, faces: usize, limit: bool) -> Result<Phase, vork_limits::host::Error> {
        Ok(VertexMaskStorage::new(edges, faces, limit)?.phase)
    }

    /// Apply vertex interpolation weights to a primvar buffer for a single
    /// level of refinement (`PrimvarRefiner::Interpolate`).
    ///
    /// `src` holds one value per vertex of level `level - 1`; `dst` receives
    /// one value per vertex of level `level`.
    ///
    /// # Panics
    /// Panics if `level` is zero or exceeds the refiner's
    /// [max level](TopologyRefiner::max_level), or if the buffers are too
    /// small.
    pub fn interpolate<T: Primvar>(&self, level: usize, src: &[T], dst: &mut [T]) {
        self.interpolate_with(level, src, dst, &mut PrimvarBuilder, &Budget::new(usize::MAX))
            .unwrap()
    }

    /// Interpolate vertex data with caller-owned row construction.
    pub fn interpolate_with<T, B: RowBuilder<T>>(
        &self,
        level: usize,
        src: &[T],
        dst: &mut [T],
        builder: &mut B,
        room: &Budget,
    ) -> Result<(), B::Error> where B::Error: From<vork_limits::host::Error> {
        assert!(
            level >= 1 && level <= self.refiner.max_level(),
            "level {level} out of range 1..={}",
            self.refiner.max_level()
        );
        interpolate_level(
            self.refiner.scheme(),
            false,
            self.refiner.level(level - 1).inner(),
            self.refiner.level(level).inner(),
            self.refiner.refinement(level),
            src,
            dst,
            builder,
            room,
        )
    }

    /// Apply face-varying interpolation weights to a primvar buffer for a
    /// single level of refinement
    /// (`PrimvarRefiner::InterpolateFaceVarying`).
    ///
    /// `src` holds one value per face-varying *value* of `channel` at level
    /// `level - 1`; `dst` receives one value per face-varying value at level
    /// `level` (see
    /// [`TopologyLevel::num_fvar_values`](super::TopologyLevel::num_fvar_values)).
    pub fn interpolate_face_varying<T: Primvar>(
        &self,
        level: usize,
        channel: usize,
        src: &[T],
        dst: &mut [T],
    ) {
        self.interpolate_face_varying_in(level, channel, src, dst, &Budget::new(usize::MAX)).unwrap()
    }

    /// Simultaneous mask and source-split scratch for one face-varying
    /// interpolation. The caller holds the source and destination values.
    pub fn face_varying_workspace<T>(&self, level: usize, channel: usize, limiting: bool)
        -> Result<Phase, vork_limits::host::Error> {
        let channel = self.refiner.fvar_channel(channel);
        let source = if limiting { level } else { level - 1 };
        let topology = channel.level(source);
        let (edges, faces) = if channel.is_linear() { (0, 0) } else {
            (0..topology.num_vertices()).fold((0, 0), |(e, f), v|
                (e.max(topology.vertex_edges(v).len()), f.max(topology.vertex_faces(v).len())))
        };
        let mut phase = Self::vertex_mask_storage(edges, faces, limiting)?;
        if source == 0 {
            phase.array::<T>(channel.base_value_sources().map_or(0, <[_]>::len))?;
        }
        Ok(phase)
    }

    /// Interpolate one UV channel with admitted source and mask scratch.
    pub fn interpolate_face_varying_in<T: Primvar>(&self, level: usize, channel: usize, src: &[T], dst: &mut [T], room: &Budget)
        -> Result<(), vork_limits::host::Error> {
        assert!(
            level >= 1 && level <= self.refiner.max_level(),
            "level {level} out of range 1..={}",
            self.refiner.max_level()
        );
        let fvar = self.refiner.fvar_channel(channel);
        // Base-level values are the caller's; the value mesh may split an
        // index reused at several vertices into several values.
        let split = if level == 1 {
            fvar.split_source_values(src, room)?
        } else { None };
        let src = split.as_deref().unwrap_or(src);
        interpolate_level(
            fvar.scheme(),
            fvar.is_linear(),
            fvar.level(level - 1),
            fvar.level(level),
            fvar.refinement(level),
            src,
            dst,
            &mut PrimvarBuilder,
            room,
        )
    }

    /// Interpolate the whole hierarchy in one call: `base` holds one value
    /// per base-level (level 0) vertex, and one buffer per refined level is
    /// returned. A convenience not present in OpenSubdiv, where clients loop
    /// over `Interpolate(level, src, dst)` themselves.
    pub fn interpolate_all<T: Primvar + Default>(&self, base: &[T]) -> Vec<Vec<T>> {
        let mut levels = Vec::with_capacity(self.refiner.max_level());
        let mut src = base.to_vec();
        for level in 1..=self.refiner.max_level() {
            let mut dst = vec![T::default(); self.refiner.level(level).num_vertices()];
            self.interpolate(level, &src, &mut dst);
            src.clone_from(&dst);
            levels.push(dst);
        }
        levels
    }

    /// Interpolate face-varying `channel` through the whole hierarchy in one
    /// call: `base` holds one value per base-level value of the channel, and
    /// one buffer per refined level is returned — the face-varying
    /// counterpart of [`interpolate_all`](Self::interpolate_all). Appended
    /// to `base`, they form the values
    /// [`PatchTable::evaluate_face_varying`](super::PatchTable::evaluate_face_varying)
    /// expects.
    pub fn interpolate_face_varying_all<T: Primvar + Default>(
        &self,
        channel: usize,
        base: &[T],
    ) -> Vec<Vec<T>> {
        let mut levels = Vec::with_capacity(self.refiner.max_level());
        let mut src = base.to_vec();
        for level in 1..=self.refiner.max_level() {
            let mut dst = vec![T::default(); self.refiner.level(level).num_fvar_values(channel)];
            self.interpolate_face_varying(level, channel, &src, &mut dst);
            src.clone_from(&dst);
            levels.push(dst);
        }
        levels
    }

    /// Apply *limit* weights to a primvar buffer (`PrimvarRefiner::Limit`):
    /// `src` holds one value per vertex of the refiner's last level, and
    /// `dst` receives the limit-surface position of each of those vertices.
    ///
    /// As in OpenSubdiv, evaluating the limit requires the neighborhood of
    /// every vertex to be "regularized" with respect to face size: for the
    /// Catmark scheme with non-quad base faces, refine at least once before
    /// calling this.
    pub fn limit<T: Primvar>(&self, src: &[T], dst: &mut [T]) {
        self.limit_with(src, dst, &mut PrimvarBuilder, &vork_limits::host::Budget::new(usize::MAX)).unwrap()
    }

    /// Apply limit masks with caller-owned row construction.
    pub fn limit_with<T, B: RowBuilder<T>>(
        &self,
        src: &[T],
        dst: &mut [T],
        builder: &mut B,
        room: &vork_limits::host::Budget,
    ) -> Result<(), B::Error> where B::Error: From<vork_limits::host::Error> {
        assert!(
            !self.refiner.is_adaptive(),
            "Limit requires uniform refinement; evaluate adaptive refiners through a PatchTable or LimitStencilTable"
        );
        limit_level(
            self.refiner.scheme(),
            false,
            self.refiner.level(self.refiner.max_level()).inner(),
            src,
            dst,
            builder,
            room,
        )
    }

    /// Apply face-varying *limit* weights to a primvar buffer
    /// (`PrimvarRefiner::LimitFaceVarying`): `src` holds one value per
    /// face-varying value of `channel` at the refiner's last level.
    pub fn limit_face_varying<T: Primvar>(&self, channel: usize, src: &[T], dst: &mut [T]) {
        self.limit_face_varying_in(channel, src, dst, &Budget::new(usize::MAX)).unwrap()
    }

    /// Apply the channel limit mask within its builder's budget.
    pub fn limit_face_varying_in<T: Primvar>(&self, channel: usize, src: &[T], dst: &mut [T], room: &Budget)
        -> Result<(), vork_limits::host::Error> {
        assert!(
            !self.refiner.is_adaptive(),
            "Limit requires uniform refinement; evaluate adaptive refiners through a PatchTable or LimitStencilTable"
        );
        let fvar = self.refiner.fvar_channel(channel);
        let max_level = self.refiner.max_level();
        let split = if max_level == 0 {
            fvar.split_source_values(src, room)?
        } else { None };
        let src = split.as_deref().unwrap_or(src);
        limit_level(
            fvar.scheme(),
            fvar.is_linear(),
            fvar.level(max_level),
            src,
            dst,
            &mut PrimvarBuilder,
            room,
        )
    }
}

// ----------------------------------------------------------------------
//  Level-to-level interpolation (PrimvarRefiner::interpChildVertsFrom*)
//
//  These are parameterized over the scheme and the level pair so that the
//  same passes serve both vertex data (the geometry levels) and
//  face-varying data (a channel's value-mesh levels). `linear` selects the
//  purely linear masks used for FVarLinearInterpolation::All.
// ----------------------------------------------------------------------

fn interpolate_level<T, B: RowBuilder<T>>(
    scheme: &Scheme,
    linear: bool,
    parent: &Level,
    child: &Level,
    refinement: &Refinement,
    src: &[T],
    dst: &mut [T],
    builder: &mut B,
    room: &Budget,
) -> Result<(), B::Error> where B::Error: From<vork_limits::host::Error> {
    assert!(src.len() >= parent.num_vertices(), "src buffer too small");
    assert!(dst.len() >= child.num_vertices(), "dst buffer too small");
    interpolate_child_verts_from_faces(scheme, refinement, parent, src, dst, builder)?;
    interpolate_child_verts_from_edges(scheme, linear, refinement, parent, src, dst, builder, room)?;
    interpolate_child_verts_from_verts(scheme, linear, refinement, parent, src, dst, builder, room)?;
    Ok(())
}

fn interpolate_child_verts_from_faces<T, B: RowBuilder<T>>(
    scheme: &Scheme,
    refinement: &Refinement,
    parent: &Level,
    src: &[T],
    dst: &mut [T],
    builder: &mut B,
) -> Result<(), B::Error> {
    if refinement.split() == Split::ToTris {
        return Ok(()); // Triangular splits generate no face child-vertices.
    }
    for f in 0..parent.num_faces() {
        let cv = refinement.face_child_vertex(f);
        if cv == INDEX_INVALID {
            continue; // not refined (sparse refinement)
        }
        let fv = parent.face_vertices(f);
        // The face mask is the centroid for linear and smooth schemes alike.
        let mask = scheme.compute_face_vertex_mask(fv.len());

        dst[cv as usize] = builder.weighted(&src[fv[0] as usize], |add| {
            for &v in fv {
                add(&src[v as usize], mask.vertex_weight);
            }
        })?;
    }
    Ok(())
}

fn interpolate_child_verts_from_edges<T, B: RowBuilder<T>>(
    scheme: &Scheme,
    linear: bool,
    refinement: &Refinement,
    parent: &Level,
    src: &[T],
    dst: &mut [T],
    builder: &mut B,
    room: &Budget,
) -> Result<(), B::Error> where B::Error: From<vork_limits::host::Error> {
    let mut owner = Phase::default().reserve(room, "subdivision edge mask")?;
    let faces = if linear { 0 } else { (0..parent.num_edges()).map(|e| parent.edge_faces(e).len()).max().unwrap_or(0) };
    let mut mask = EdgeVertexMask {
        face_weights: room.buffer("subdivision edge face weights", faces)?.retain(&mut owner),
        ..Default::default()
    };

    for e in 0..parent.num_edges() {
        let ecv = refinement.edge_child_vertex(e);
        if ecv == INDEX_INVALID {
            continue; // not refined (sparse refinement)
        }
        let [v0, v1] = parent.edge_vertices(e);

        let edge_faces = parent.edge_faces(e);
        // A fringe edge of a sparse refinement can be missing the face
        // child-vertices its smooth mask references; such vertices only
        // support the region and are never used by patches, so a crease
        // (midpoint) fallback suffices.
        let incomplete = edge_faces
            .iter()
            .any(|&f| refinement.face_child_vertex(f as usize) == INDEX_INVALID)
            && refinement.split() == Split::ToQuads;

        if linear || incomplete {
            dst[ecv as usize] = builder.weighted(&src[v0 as usize], |add| {
                add(&src[v0 as usize], 0.5);
                add(&src[v1 as usize], 0.5);
            })?;
            continue;
        }

        // The Catmark smooth-triangle rule (`TriangleSubdivision::Smooth`)
        // weights an edge differently when a triangle is on either side.
        let face_size = |i: usize| {
            edge_faces
                .get(i)
                .map_or(0, |&f| parent.face_vertices(f as usize).len())
        };
        scheme.compute_edge_vertex_mask(
            &EdgeNeighborhood {
                sharpness: parent.edge_sharpness(e),
                num_faces: edge_faces.len(),
                face_vertex_counts: [face_size(0), face_size(1)],
            },
            &mut mask,
        );

        dst[ecv as usize] = builder.weighted(&src[v0 as usize], |add| {
            add(&src[v0 as usize], mask.vertex_weights[0]);
            add(&src[v1 as usize], mask.vertex_weights[1]);

            for (&f, &w) in edge_faces.iter().zip(&mask.face_weights) {
                if w == 0.0 {
                    continue;
                }
                if mask.face_weights_for_face_centers {
                    // Catmark: weight the child vertex at the face center,
                    // already computed in the face pass.
                    let fcv = refinement.face_child_vertex(f as usize) as usize;
                    add(&dst[fcv], w);
                } else {
                    // Loop: weight the vertex of the face opposite the edge.
                    let opposite = tri_vertex_opposite_edge(parent, f as usize, [v0, v1]);
                    add(&src[opposite as usize], w);
                }
            }
        })?;
    }
    Ok(())
}

struct VertexMaskStorage {
    phase: Phase,
    edges: vork_limits::host::Entry<f32>,
    faces: vork_limits::host::Entry<f32>,
    sharpness: vork_limits::host::Entry<f32>,
    child: vork_limits::host::Entry<f32>,
}

impl VertexMaskStorage {
    fn new(edges: usize, faces: usize, limit: bool) -> Result<Self, vork_limits::host::Error> {
        let mut phase = Phase::default();
        let edge_weights = phase.array(edges)?;
        let face_weights = phase.array(faces)?;
        let sharpness = phase.array(edges)?;
        let child = phase.array(if limit { 0 } else { edges })?;
        Ok(Self { phase, edges: edge_weights, faces: face_weights, sharpness, child })
    }
}

fn interpolate_child_verts_from_verts<T, B: RowBuilder<T>>(
    scheme: &Scheme,
    linear: bool,
    refinement: &Refinement,
    parent: &Level,
    src: &[T],
    dst: &mut [T],
    builder: &mut B,
    room: &Budget,
) -> Result<(), B::Error> where B::Error: From<vork_limits::host::Error> {
    let crease = scheme.crease();
    let (edges, faces) = if linear { (0, 0) } else {
        (0..parent.num_vertices()).fold((0, 0), |(e, f), v| {
            (e.max(parent.vertex_edges(v).len()), f.max(parent.vertex_faces(v).len()))
        })
    };
    let VertexMaskStorage { phase, edges: edge_weights, faces: face_weights, sharpness: edge_sharpness, child: child_edge_sharpness } =
        VertexMaskStorage::new(edges, faces, false)?;
    let mut owner = phase.reserve(room, "subdivision vertex masks")?;
    let mut mask = VertexVertexMask {
        edge_weights: owner.buffer(edge_weights)?.retain(&mut owner),
        face_weights: owner.buffer(face_weights)?.retain(&mut owner),
        ..Default::default()
    };
    let mut edge_sharpness = owner.buffer(edge_sharpness)?.retain(&mut owner);
    let mut child_edge_sharpness = owner.buffer(child_edge_sharpness)?.retain(&mut owner);

    for v in 0..parent.num_vertices() {
        let cv = refinement.vertex_child_vertex(v);
        if cv == INDEX_INVALID {
            continue; // not refined (sparse refinement)
        }

        // A fringe vertex of a sparse quad refinement can be missing the
        // face child-vertices its smooth mask references; its child only
        // supports the region and is never used by patches, so carrying the
        // parent value suffices. Triangular masks reference parent vertices
        // only, so they are always complete.
        let incomplete = refinement.split() == Split::ToQuads
            && parent
                .vertex_faces(v)
                .iter()
                .any(|&f| refinement.face_child_vertex(f as usize) == INDEX_INVALID);

        if linear || incomplete {
            dst[cv as usize] = builder.copy(&src[v])?;
            continue;
        }

        // Gather the parent-level sharpness of the incident edges, and
        // derive the child-level sharpness directly through the creasing
        // rules — the same computation the refinement applied, valid even
        // when child topology is sparse.
        parent.gather_vertex_edge_sharpness(v, &mut edge_sharpness);
        child_edge_sharpness.clear();
        for &sharpness in edge_sharpness.iter() {
            child_edge_sharpness.push(if Crease::is_sharp(sharpness) {
                crease.subdivide_edge_sharpness_at_vertex(sharpness, &edge_sharpness)
            } else {
                0.0
            });
        }

        let neighborhood = VertexNeighborhood {
            sharpness: parent.vertex_sharpness(v),
            child_sharpness: crease.subdivide_vertex_sharpness(parent.vertex_sharpness(v)),
            edge_sharpness: &edge_sharpness,
            child_edge_sharpness: &child_edge_sharpness,
            num_faces: parent.vertex_faces(v).len(),
        };
        scheme.compute_vertex_vertex_mask(&neighborhood, &mut mask);

        dst[cv as usize] = builder.weighted(&src[v], |add| {
            add(&src[v], mask.vertex_weight);
            for (&e, &w) in parent.vertex_edges(v).iter().zip(&mask.edge_weights) {
                if w != 0.0 {
                    let opposite = parent.edge_opposite_vertex(e as usize, v as Index);
                    add(&src[opposite as usize], w);
                }
            }
            if !mask.face_weights.is_empty() {
                debug_assert!(mask.face_weights_for_face_centers);
                for (&f, &w) in parent.vertex_faces(v).iter().zip(&mask.face_weights) {
                    if w != 0.0 {
                        let fcv = refinement.face_child_vertex(f as usize) as usize;
                        add(&dst[fcv], w);
                    }
                }
            }
        })?;
    }
    Ok(())
}

// ----------------------------------------------------------------------
//  Limit evaluation
// ----------------------------------------------------------------------

fn limit_level<T, B: RowBuilder<T>>(
    scheme: &Scheme,
    linear: bool,
    level: &Level,
    src: &[T],
    dst: &mut [T],
    builder: &mut B,
    room: &vork_limits::host::Budget,
) -> Result<(), B::Error> where B::Error: From<vork_limits::host::Error> {
    assert!(src.len() >= level.num_vertices(), "src buffer too small");
    assert!(dst.len() >= level.num_vertices(), "dst buffer too small");

    if linear {
        // The limit of linear interpolation is the data itself.
        for (out, input) in dst.iter_mut().zip(src).take(level.num_vertices()) {
            *out = builder.copy(input)?;
        }
        return Ok(());
    }

    let edges = (0..level.num_vertices()).map(|v| level.vertex_edges(v).len()).max().unwrap_or(0);
    let faces = (0..level.num_vertices()).map(|v| level.vertex_faces(v).len()).max().unwrap_or(0);
    let VertexMaskStorage { phase, edges: edge_weights, faces: face_weights, sharpness: edge_sharpness, child: _ } =
        VertexMaskStorage::new(edges, faces, true)?;
    let mut owner = phase.reserve(room, "subdivision limit masks")?;
    let mut mask = VertexVertexMask {
        edge_weights: owner.buffer(edge_weights)?.retain(&mut owner),
        face_weights: owner.buffer(face_weights)?.retain(&mut owner),
        ..Default::default()
    };
    let mut edge_sharpness = owner.buffer(edge_sharpness)?.retain(&mut owner);

    for v in 0..level.num_vertices() {
        level.gather_vertex_edge_sharpness(v, &mut edge_sharpness);
        let neighborhood = VertexNeighborhood {
            sharpness: level.vertex_sharpness(v),
            child_sharpness: 0.0,
            edge_sharpness: &edge_sharpness,
            child_edge_sharpness: &[],
            num_faces: level.vertex_faces(v).len(),
        };
        scheme.compute_vertex_limit_mask(&neighborhood, &mut mask);

        dst[v] = builder.weighted(&src[v], |add| {
            add(&src[v], mask.vertex_weight);
            for (&e, &w) in level.vertex_edges(v).iter().zip(&mask.edge_weights) {
                if w != 0.0 {
                    let opposite = level.edge_opposite_vertex(e as usize, v as Index);
                    add(&src[opposite as usize], w);
                }
            }
            if !mask.face_weights.is_empty() {
                debug_assert!(!mask.face_weights_for_face_centers);
                for (&f, &w) in level.vertex_faces(v).iter().zip(&mask.face_weights) {
                    if w != 0.0 {
                        let diagonal = face_vertex_opposite(level, f as usize, v as Index);
                        add(&src[diagonal as usize], w);
                    }
                }
            }
        })?;
    }
    Ok(())
}

/// The vertex of (triangular) face `face` opposite the edge with end
/// vertices `edge_verts`.
fn tri_vertex_opposite_edge(level: &Level, face: usize, edge_verts: [Index; 2]) -> Index {
    let fv = level.face_vertices(face);
    debug_assert_eq!(fv.len(), 3);
    *fv.iter()
        .find(|&&v| v != edge_verts[0] && v != edge_verts[1])
        .expect("triangle must have a vertex opposite each edge")
}

/// The vertex of (quad) face `face` diagonally opposite `vertex`.
fn face_vertex_opposite(level: &Level, face: usize, vertex: Index) -> Index {
    let fv = level.face_vertices(face);
    debug_assert_eq!(
        fv.len(),
        4,
        "limit masks with face weights require quad neighborhoods; refine at least once"
    );
    let i = fv
        .iter()
        .position(|&v| v == vertex)
        .expect("vertex must belong to its incident face");
    fv[(i + 2) % fv.len()]
}
