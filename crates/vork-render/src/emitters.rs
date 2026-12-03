//! Shared conservative mesh-source support in the existing ray table.
use crate::*;

pub(crate) fn has_sampleable_surface(draw: &install::Draw) -> bool {
    draw.implicit.is_none() && (draw.count > 0 || draw.procedural_points.as_ref()
        .is_some_and(|points| points.sphere && draw.vertex_count > 0))
}

// The proposal domain consists of actual AS instances, not merely installed
// draws. Both the allocation gate and table builder use the same support fact.
fn supports(draw: &install::Draw, material: &Material, physical: bool) -> bool {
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
    pub count: u32,
    pub offset: u32,
}

pub(crate) fn share_subtrees(words: &mut Vec<u32>, draws: &[install::Draw],
    instances: &[(usize,u32)]) -> Result<(u32, Vec<Subtree>)> {
    use std::collections::HashMap;
    let start = 3 + instances.len();
    let mut keys = HashMap::new();
    let mut geometry = vec![None; draws.len()];
    for (id, draw) in draws.iter().enumerate() {
        // Point rows address distinct poses within the same draw.
        if draw.procedural_points.is_some() || draw.layout.points || draw.curves.is_some() {continue;}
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
        let key = geometry[instances[source[0] as usize].0].filter(|&k| uses[k] > 1 && count > 1);
        let index = key.map(|k| *shared[k].get_or_insert_with(|| {
            trees.push(Subtree { instance: source[0], object: source[1], count, offset: 0 });
            trees.len()-1
        }));
        top += if index.is_some() {1} else {count};
        records.push((top,index));
    }
    if trees.is_empty() {return Ok((top,trees));}
    let capacity = |n:u32| n.checked_next_power_of_two().context("too many mesh-source triangles");
    let mut offset = 12*u64::from(capacity(top)?);
    for tree in &mut trees {
        tree.offset = u32::try_from(offset)?;
        offset += 12*u64::from(capacity(tree.count)?);
    }
    ensure!(offset <= u64::from(u32::MAX), "mesh-source guides exceed shader address space");
    words[2] |= 1 << 31;
    words.push(top);
    for (end,index) in records {
        words.extend([end,index.map_or(0,|i| trees[i].offset)]);
    }
    Ok((top, trees))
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
