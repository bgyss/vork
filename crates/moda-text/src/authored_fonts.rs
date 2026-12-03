//! Ordered coverage for hosts that declare their own font lists.
use crate::catalog::Catalog;
use crate::font_features::FontFeature;
use crate::types::FontKey;
use cosmic_text::fontdb;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;

pub(crate) struct AuthoredFonts {
    catalog: Arc<Catalog>,
    lists: BTreeMap<String, Vec<String>>,
    bytes: HashMap<String, Arc<Vec<u8>>>,
}

impl AuthoredFonts {
    pub(crate) fn load(
        root: &Path,
        catalog: Arc<Catalog>,
        files: &HashMap<String, String>,
        lists: &serde_json::Value,
    ) -> Result<Self, String> {
        let lists = serde_json::from_value(lists.clone()).map_err(|e| format!("fontLists: {e}"))?;
        let bytes = files
            .iter()
            .map(|(url, path)| {
                Ok((
                    url.clone(),
                    crate::host::read_file_shared(&root.join(path))?,
                ))
            })
            .collect::<Result<_, String>>()?;
        Ok(Self {
            catalog,
            lists,
            bytes,
        })
    }

    pub(crate) fn families(&self, list: &str) -> Option<&[String]> {
        self.lists.get(list).map(Vec::as_slice)
    }

    /// Give each matched variant an exact family name for cosmic-text, whose
    /// native fallback order is independent of the authored lists.
    pub(crate) fn database(&self) -> (fontdb::Database, HashMap<String, Vec<(u64, fontdb::ID)>>) {
        use fontdb::{FaceInfo, Language, Source, Stretch, Style, Weight, ID};
        let mut db = fontdb::Database::new();
        let mut ids = HashMap::new();
        for family in self.lists.values().flatten() {
            let Some(entry) = self.catalog.find_font_by_name(family) else {
                continue;
            };
            let faces = ids.entry(family.clone()).or_insert_with(Vec::new);
            let mut variants = HashSet::new();
            for (index, variant) in entry.variants.iter().enumerate() {
                let key = FontKey {
                    family: family.clone(),
                    weight: variant.weight,
                    style: variant.style.clone(),
                };
                let mut exact = exact_family(&key);
                // Text variant matching takes the first face for identical weight/style.
                // Keep later files reachable by the colour-glyph resolver.
                if !variants.insert((key.weight, key.style.as_str().to_owned())) {
                    exact.push_str(&format!("-{index}"));
                }
                let Some(bytes) = variant.ttf_url.as_ref().and_then(|url| self.bytes.get(url))
                else {
                    continue;
                };
                let style = match key.style.as_str() {
                    "oblique" => Style::Oblique,
                    "italic" => Style::Italic,
                    _ => Style::Normal,
                };
                let id = db.push_face_info(FaceInfo {
                    id: ID::dummy(),
                    source: Source::Binary(bytes.clone()),
                    index: 0,
                    families: vec![
                        (exact.clone(), Language::English_UnitedStates),
                        (family.clone(), Language::English_UnitedStates),
                    ],
                    post_script_name: exact,
                    style,
                    weight: Weight(key.weight as u16),
                    stretch: Stretch::Normal,
                    monospaced: false,
                });
                faces.push((faces.len() as u64, id));
            }
        }
        (db, ids)
    }

    /// Select one weight/style variant per family, then choose the first face that can
    /// shape each whole grapheme. Coalesce neighbors so final shaping keeps kerning,
    /// ligatures and contextual substitutions within each face.
    pub(crate) fn resolve(
        &self,
        families: &[String],
        text: &str,
        weight: f64,
        style: &str,
        features: &[FontFeature],
    ) -> Result<Vec<(Range<usize>, FontKey)>, String> {
        let faces: Vec<_> = families
            .iter()
            .filter_map(|family| {
                let variant = self
                    .catalog
                    .resolve_nearest_ttf_variant_precise(family, weight, style)?;
                let url =
                    self.catalog
                        .get_variant_ttf_source(family, variant.weight, &variant.style)?;
                let face = rustybuzz::Face::from_slice(self.bytes.get(&url.0)?, 0)?;
                Some((
                    FontKey {
                        family: family.clone(),
                        weight: variant.weight,
                        style: variant.style,
                    },
                    face,
                ))
            })
            .collect();
        let features: Vec<_> = features
            .iter()
            .map(|f| {
                rustybuzz::Feature::new(rustybuzz::ttf_parser::Tag::from_bytes(&f.tag), f.value, ..)
            })
            .collect();
        let covers = |face: &rustybuzz::Face<'_>, text: &str| {
            let mut buffer = rustybuzz::UnicodeBuffer::new();
            buffer.push_str(text);
            let glyphs = rustybuzz::shape(face, &features, buffer);
            glyphs.glyph_infos().iter().all(|glyph| glyph.glyph_id != 0)
        };

        if let Some((key, face)) = faces.first() {
            if covers(face, text) {
                return Ok(vec![(0..text.len(), key.clone())]);
            }
        }

        let mut chunks: Vec<(Range<usize>, FontKey)> = Vec::new();
        let mut missing = Vec::new();
        for (start, cluster) in text.grapheme_indices(true) {
            let Some((key, _)) = faces.iter().find(|(_, face)| covers(face, cluster)) else {
                if !missing.contains(&cluster) {
                    missing.push(cluster);
                }
                continue;
            };
            let end = start + cluster.len();
            match chunks.last_mut() {
                Some((range, previous)) if *previous == *key && range.end == start => {
                    range.end = end
                }
                _ => chunks.push((start..end, key.clone())),
            }
        }
        if missing.is_empty() {
            Ok(chunks)
        } else {
            Err(format!("font coverage missing for clusters {missing:?}"))
        }
    }
}

/// The family name of exactly one face in the degraded engine.
pub(crate) fn exact_family(key: &FontKey) -> String {
    format!("{}-{}-{}", key.family, key.weight, key.style)
}
