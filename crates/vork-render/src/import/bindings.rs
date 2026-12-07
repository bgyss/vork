//! Source material slots and per-node bindings for one asset placement.
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use vork_scene::{NodeKind, Table};

/// Extra material slots for individual placed meshes; primitives retain their source slot.
#[derive(Clone, Default)]
pub(crate) struct NodeMaterialSlots(BTreeMap<(usize, Option<usize>), usize>);

impl NodeMaterialSlots {
    pub(crate) fn uv_overrides(
        &self,
        layout: impl Fn(Option<usize>) -> [u32; 2],
    ) -> Vec<(usize, Option<usize>, [u32; 2])> {
        self.0
            .iter()
            .filter_map(|(&(node, source), &slot)| {
                let uv = layout(Some(slot));
                (uv != layout(source)).then_some((node, source, uv))
            })
            .collect()
    }

    pub(crate) fn slot(&self, node: usize, source: Option<usize>) -> Option<usize> {
        self.0.get(&(node, source)).copied().or(source)
    }
}

struct Selectors<'a> {
    doc: Option<&'a gltf::Document>,
    fbx: bool,
    count: usize,
    identities: Option<super::identity::Identities>,
}

impl Selectors<'_> {
    fn specific<'a>(
        &mut self,
        materials: &'a Table<String>,
    ) -> Result<BTreeMap<usize, &'a String>> {
        let mut result = BTreeMap::new();
        for (key, name) in materials.iter().filter(|(key, _)| key.as_str() != "*") {
            let slot = if let Some(doc) = self.doc {
                if self.identities.is_none() {
                    self.identities = Some(super::identity::materials(doc, self.fbx)?);
                }
                self.identities.as_ref().unwrap().resolve(key)?
            } else {
                let index = key
                    .strip_prefix('#')
                    .and_then(|s| s.parse::<usize>().ok())
                    .context("asset material bindings require a glTF document")?;
                ensure!(index < self.count, "unknown imported material index {key}");
                index
            };
            ensure!(
                result.insert(slot, name).is_none(),
                "multiple remaps target imported material #{slot}"
            );
        }
        Ok(result)
    }

    fn root_slots(
        &mut self,
        materials: &Table<String>,
    ) -> Result<(Vec<Option<String>>, Option<String>)> {
        let default = materials.get("*").cloned();
        let mut slots = vec![default.clone(); self.count];
        for (slot, name) in self.specific(materials)? {
            slots[slot] = Some(name.clone());
        }
        if let Some(doc) = self.doc
            && (self.fbx || super::identity::usd_document(doc))
        {
            for material in doc.materials() {
                if let Some(source) = super::identity::source_slot(&material) {
                    let index = material.index().unwrap();
                    let binding = slots.get(source).with_context(|| {
                        format!("imported material #{index} has invalid source slot #{source}")
                    })?;
                    slots[index] = binding.clone();
                }
            }
        }
        Ok((slots, default))
    }
}

pub(crate) fn asset_material_slots(
    materials: &Table<String>,
    doc: Option<&gltf::Document>,
    count: usize,
    fbx: bool,
) -> Result<(Vec<Option<String>>, Option<String>)> {
    Selectors {
        doc,
        count,
        fbx,
        identities: None,
    }
    .root_slots(materials)
}

pub(crate) struct MaterialSlots {
    pub(crate) slots: Vec<Option<String>>,
    pub(crate) default: Option<String>,
    pub(crate) node_slots: NodeMaterialSlots,
}

impl MaterialSlots {
    pub(crate) fn new(kind: &NodeKind, doc: Option<&gltf::Document>) -> Result<Self> {
        let mut node_slots = NodeMaterialSlots::default();
        let (slots, default) = match kind {
            NodeKind::Mesh { materials, .. } => {
                let mut slots: Vec<_> = materials.iter().cloned().map(Some).collect();
                if slots.is_empty() {
                    slots.push(None);
                }
                (slots, None)
            }
            NodeKind::Asset {
                file,
                materials,
                nodes,
            } => {
                let fbx = super::fbx::is_file(file.as_ref());
                let count = doc.map_or_else(
                    || usize::from(crate::splats::is_file(file)),
                    |doc| doc.materials().len(),
                );
                let mut selectors = Selectors {
                    doc,
                    count,
                    fbx,
                    identities: None,
                };
                let (mut slots, default) = selectors.root_slots(materials)?;
                if let Some(doc) = doc.filter(|_| nodes.values().any(|n| !n.materials.is_empty())) {
                    let identities = super::identity::nodes(doc, fbx)?;
                    // Append local finishes after the document slots so the original indices stay valid.
                    let mut extra_slots = BTreeMap::new();
                    let source_slots: Vec<_> = doc
                        .materials()
                        .map(|m| {
                            if fbx || super::identity::usd_document(doc) {
                                super::identity::source_slot(&m).or(m.index())
                            } else {
                                m.index()
                            }
                        })
                        .collect();
                    for (key, overrides) in nodes.iter().filter(|(_, n)| !n.materials.is_empty()) {
                        let index = identities.resolve(key)?;
                        let mesh = doc
                            .nodes()
                            .nth(index)
                            .and_then(|node| node.mesh())
                            .with_context(|| {
                                format!("asset node {key:?}: material bindings need a mesh")
                            })?;
                        let wildcard = overrides.materials.get("*");
                        let local = selectors
                            .specific(&overrides.materials)
                            .with_context(|| format!("asset node {key:?} materials"))?;
                        for primitive in mesh.primitives() {
                            let source = primitive.material().index();
                            let name = source
                                .and_then(|i| source_slots[i])
                                .and_then(|i| local.get(&i).copied())
                                .or(wildcard);
                            if let Some(name) = name {
                                let slot = *extra_slots.entry(name.clone()).or_insert_with(|| {
                                    slots.push(Some(name.clone()));
                                    slots.len() - 1
                                });
                                node_slots.0.insert((index, source), slot);
                            }
                        }
                    }
                }
                (slots, default)
            }
            _ => (Vec::new(), None),
        };
        Ok(Self {
            slots,
            default,
            node_slots,
        })
    }

    pub(crate) fn select(&self, slot: Option<usize>) -> Option<&str> {
        match slot {
            Some(index) if index < self.slots.len() => self.slots[index].as_deref(),
            _ => self.default.as_deref(),
        }
    }

    pub(crate) fn on_node(&self, node: usize, source: Option<usize>) -> Option<&str> {
        self.select(self.node_slots.slot(node, source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_out_of_range_material_variant_source_slots() -> Result<()> {
        for (generator, source) in [("vork OpenUSD", 1), ("vork OpenUSD", 999), ("other", 999)] {
            let doc = gltf::Gltf::from_slice(&serde_json::to_vec(&json!({
                "asset": {"version": "2.0", "generator": generator},
                "materials": [{"extras": {"source_slot": source}}]
            }))?)?;
            let result = asset_material_slots(&Table::default(), Some(&doc.document), 1, false);
            if generator == "vork OpenUSD" {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    format!("imported material #0 has invalid source slot #{source}")
                );
            } else {
                assert_eq!(result?, (vec![None], None));
            }
        }
        Ok(())
    }
}
