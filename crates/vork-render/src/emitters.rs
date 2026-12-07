//! Shared conservative mesh-source support in the existing ray table.
use crate::*;

pub(crate) fn has_sampleable_surface(draw: &install::Draw) -> bool {
    draw.implicit.is_none() && (draw.count > 0 || draw.procedural_points.as_ref()
        .is_some_and(|points| points.primitive.analytic() && draw.vertex_count > 0))
}

// The proposal domain consists of actual AS instances, not merely installed
// draws. Both the allocation gate and table builder use the same support fact.
pub(crate) fn supports(draw: &install::Draw, material: &Material, physical: bool) -> bool {
    // Implicit sources use a separate direction proposal over their bounds;
    // bounds are not triangle-area sources.
    // Invisible emission must not reserve source connections: even a rejected
    // connection changes the reflection strategy and its finite-sample result.
    has_sampleable_surface(draw) && !material.zero_opacity
        && material.source_emission && (!physical || !material.transparent)
}
pub(crate) fn has_sources(draws: &[install::Draw], instances: &[(usize,u32)], materials: &[Material], physical: bool) -> bool {
    instances.iter().any(|&(draw,_)| supports(&draws[draw],&materials[draws[draw].material],physical))
}

// Immutable membership, not a second copy of geometry or material values. The
// frame-private emitter_weights tree supplies current world-area probabilities;
// the same current corners supply the shader solid-angle Jacobian.
// Header: source count, total triangles, instance count; then instance -> source (or MAX), then
// sources [instance, object, cumulative triangles]. Binary search is O(log N).
pub(crate) fn emitter_topology_counts(
    draws: &[install::Draw], instances: &[(usize,u32)], materials: &[Material], physical: bool,
    triangles: impl Fn(usize,usize)->u32,
) -> Result<Vec<u32>> {
    let mut words = vec![0, 0, instances.len() as u32];
    words.resize(3 + instances.len(), u32::MAX);
    for (instance, &(draw, object)) in instances.iter().enumerate() {
        let count=triangles(instance,draw);
        let draw = &draws[draw];
        if !supports(draw,&materials[draw.material],physical) {continue;}
        words[1] = words[1].checked_add(count).context("too many emitter triangles")?;
        words[3 + instance] = words[0];
        words[0] += 1;
        words.extend([instance as u32, object, words[1]]);
    }
    Ok(words)
}


/// A repeated triangle mesh has one object-space guide. Its placements keep
/// independent world-space leaves, including visibility and material power.
#[derive(Clone)]
pub(crate) struct Subtree {
    pub instance: u32,
    pub object: u32,
    pub leaves: u32,
    pub count: u32,
    pub offset: u32,
}

/// Shader directory entry for a point row whose triangles are sampled uniformly.
const POINT_ROW: u32 = u32::MAX;
const POINT_SPHERE: u32 = u32::MAX - 1;
const POINT_DISC: u32 = u32::MAX - 2;
const WORDS_PER_LEAF: u64 = 12;

pub(crate) struct AreaLayout {
    pub leaves: u32,
    pub bytes: u64,
    pub subtrees: Vec<Subtree>,
    pub has_directory: bool,
}

impl AreaLayout {
    pub(crate) fn new(limits: &wgpu::Limits, count: u32, mut subtrees: Vec<Subtree>) -> Result<Self> {
        let leaves = u64::from(count).next_power_of_two();
        let guide_leaves: u64 = subtrees.iter().map(|tree| u64::from(tree.count).next_power_of_two()).sum();
        let bytes = (leaves + guide_leaves) * WORDS_PER_LEAF * 4;
        let shader_limit = u64::from(u32::MAX) * 4;
        // The final packed size includes the top tree and each distinct guide once.
        ensure!(bytes <= shader_limit && bytes <= limits.max_buffer_size && bytes <= limits.max_storage_buffer_binding_size,
            crate::gpu_memory::device_limit("mesh-source area tree", format_args!("{bytes} bytes"),
                format_args!("storage binding={} bytes, buffer={} bytes, shader addressing={shader_limit} bytes",
                    limits.max_storage_buffer_binding_size, limits.max_buffer_size),
                "reduce emissive geometry or instance count"));
        let mut offset = WORDS_PER_LEAF * leaves;
        for tree in &mut subtrees {
            tree.leaves = tree.count.next_power_of_two();
            tree.offset = offset as u32;
            offset += WORDS_PER_LEAF * u64::from(tree.leaves);
        }
        Ok(Self { leaves: leaves as u32, bytes, subtrees, has_directory: false })
    }
}

pub(crate) fn share_subtrees(words: &mut Vec<u32>, draws: &[install::Draw],
    instances: &[(usize,u32)], point_rows: &[Option<u32>], limits: &wgpu::Limits) -> Result<AreaLayout> {
    use std::collections::HashMap;
    let start = 3 + instances.len();
    let mut keys = HashMap::new();
    let mut geometry = vec![None; draws.len()];
    for (id, draw) in draws.iter().enumerate() {
        // Point rows address distinct poses within the same draw.
        if draw.procedural_points.is_some() || draw.layout.points || draw.point_placement.is_some() || draw.curves.is_some() {continue;}
        let leader = draw.evaluation_leader().or_else(|| draw.evaluated().then_some(id));
        let key = (&draw.vertices, draw.vertex_offset, &draw.indices, draw.index_offset,
            draw.count, draw.layout, leader);
        geometry[id] = Some(*keys.entry(key).or_insert(id));
    }
    let mut uses = vec![0usize; draws.len()];
    for source in words[start..].chunks_exact(3) {
        if let Some(key) = geometry[instances[source[0] as usize].0] { uses[key] += 1; }
    }
    let mut shared = vec![None; draws.len()];
    let mut trees = Vec::new();
    let mut records = Vec::new();
    let mut previous = 0;
    let mut top = 0u32;
    for source in words[start..].chunks_exact(3) {
        let count = source[2] - previous;
        previous = source[2];
        let slot = source[0] as usize;
        let draw = instances[slot].0;
        // A compact point row is one source. Camera-driven tessellation only
        // supplies the conditional hit triangles, which need no retained guide.
        let point = match draws[draw].point_placement {
            Some(vork_scene::v2::PointShape::Sphere) => Some(POINT_SPHERE),
            Some(vork_scene::v2::PointShape::Disc) => Some(POINT_DISC),
            None => (point_rows[slot].is_some() && draws[draw].layout.points).then_some(POINT_ROW),
        };
        let key = geometry[draw].filter(|&k| uses[k] > 1 && count > 1);
        let index = key.map(|k| *shared[k].get_or_insert_with(|| {
            trees.push(Subtree { instance: source[0], object: source[1], count, leaves: 0, offset: 0 });
            trees.len()-1
        }));
        top += if index.is_some() || point.is_some() { 1 } else { count };
        records.push((top, index, point));
    }
    let mut layout = AreaLayout::new(limits, top, trees)?;
    layout.has_directory = records.iter().any(|&(_, index, point)| index.is_some() || point.is_some());
    if layout.has_directory {
        words[2] |= 1 << 31;
        words.push(top);
        for (end, index, point) in records {
            let guide = point.unwrap_or_else(|| index.map_or(0, |i| layout.subtrees[i].offset));
            words.extend([end, guide]);
        }
    }
    Ok(layout)
}

// Same immutable membership policy as physical triangle emitters, but without
// pretending the implicit draw's installation box is an emitting surface.
pub(crate) fn field_source(material:&Material)->bool {
    material.source_emission && !material.transparent && !material.zero_opacity
}
pub(crate) fn implicit_sources(draws:&[install::Draw],instances:&[(usize,u32)],materials:&[Material])->Vec<u32> {
    instances.iter().filter(|&&(draw,_)|draws[draw].implicit.is_some()).enumerate()
        .filter_map(|(field,&(draw,_))| {
            let material=&materials[draws[draw].material];
            field_source(material).then_some(field as u32)
        }).collect()
}

#[cfg(test)]
#[test]
fn area_layout_admits_the_complete_packed_tree() -> Result<()> {
    let mut limits = wgpu::Limits {
        max_storage_buffer_binding_size: 768,
        max_buffer_size: 4096,
        ..Default::default()
    };
    assert_eq!(AreaLayout::new(&limits, 1, Vec::new())?.bytes, 48);
    assert_eq!(AreaLayout::new(&limits, 10, Vec::new())?.bytes, 768);

    let guide = Subtree { instance: 0, object: 0, count: 7, offset: 0, leaves: 0 };
    for count in [17, u32::MAX] {
        let error = AreaLayout::new(&limits, count, Vec::new()).err().unwrap();
        assert!(error.is::<crate::gpu_memory::DeviceLimit>());
        assert!(error.to_string().starts_with("mesh-source area tree exceeds device limit"));
    }
    let error = AreaLayout::new(&limits, 10, vec![guide.clone()]).err().unwrap();
    assert!(error.is::<crate::gpu_memory::DeviceLimit>());
    assert!(error.to_string().starts_with("mesh-source area tree exceeds device limit: requested 1152 bytes"));
    limits.max_storage_buffer_binding_size = 1152;
    let layout = AreaLayout::new(&limits, 10, vec![guide])?;
    assert_eq!(layout.bytes, 1152);
    assert_eq!((layout.subtrees[0].offset, layout.subtrees[0].leaves), (192, 8));
    Ok(())
}
