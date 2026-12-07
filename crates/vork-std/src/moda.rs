//! Moda's text engine (crate `moda-text`) hosted on a scene's own font files: the one font host and
//! layout helpers that the 2D canvas's text (vork-render) and std/text's 3D outlines share.
use anyhow::Result;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One font face: the name messages give it (its path) and its bytes.
pub struct Face {
    pub label: String,
    pub bytes: Vec<u8>,
}

/// A font parse failure keeps its source path so a session can name the authored asset.
#[derive(Debug)]
pub struct InvalidFont {
    pub path: PathBuf,
    reason: ttf_parser::FaceParsingError,
}
impl std::fmt::Display for InvalidFont {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "font {}: not a TrueType or OpenType font ({})", self.path.display(), self.reason)
    }
}
impl std::error::Error for InvalidFont {}

pub(crate) fn parse_face<'a>(label: &str, bytes: &'a [u8]) -> Result<ttf_parser::Face<'a>> {
    parse_face_at(label, bytes, 0)
}

fn parse_face_at<'a>(label: &str, bytes: &'a [u8], index: u32) -> Result<ttf_parser::Face<'a>> {
    ttf_parser::Face::parse(bytes, index)
        .map_err(|reason| InvalidFont { path: label.into(), reason }.into())
}

/// The CSS `font-family` name of the `index`th font list, unique per list.
pub fn family(index: usize) -> String {
    format!("vork-font-{index}")
}

fn list_family(list: usize, group: usize) -> String {
    if group == 0 { family(list) } else { format!("{}-{group}", family(list)) }
}

fn font_name(face: &ttf_parser::Face<'_>, ids: &[u16]) -> Option<String> {
    use ttf_parser::Language;
    ids.iter().find_map(|&id| {
        face.names().into_iter()
            .filter(|name| name.name_id == id)
            .filter_map(|name| Some((name.language(), name.to_string()?)))
            .filter(|(_, name)| !name.trim().is_empty())
            .min_by_key(|(language, _)| *language != Language::English_UnitedStates)
            .map(|(_, name)| name.trim().to_owned())
    })
}

fn font_style(face: &ttf_parser::Face<'_>) -> &'static str {
    if face.is_oblique() {
        "oblique"
    } else if face.is_italic() {
        "italic"
    } else {
        "normal"
    }
}

/// Each list's font files, read.
pub fn read(lists: &[Vec<PathBuf>], source: impl Fn(&Path) -> (PathBuf, Result<Vec<u8>>)) -> Result<Vec<Vec<Face>>> {
    lists
        .iter()
        .map(|list| {
            list.iter()
                .map(|path| {
                    let (path, bytes) = source(path);
                    Ok(Face { label: path.display().to_string(), bytes: bytes? })
                })
                .collect()
        })
        .collect()
}

/// Descriptions of the faces an authored list offers when it includes a collection.
pub struct CollectionFaces(Vec<(String, &'static str, std::ops::RangeInclusive<f32>)>);

impl CollectionFaces {
    pub fn available_if_missing(&self, weight: f32, style: &str) -> Option<String> {
        if self.0.iter().any(|(_, face_style, weights)| *face_style == style && weights.contains(&weight)) {
            return None;
        }
        Some(self.0.iter().map(|(name, _, _)| name.as_str()).collect::<Vec<_>>().join(", "))
    }
}

/// Canvas fonts can include collections. Match their indexed faces in file order.
pub fn canvas_host(lists: Vec<Vec<Face>>) -> Result<(moda_text::TextHost, Vec<Option<CollectionFaces>>)> {
    build_host(lists, true)
}

/// A text host for standalone font files.
pub fn host(lists: Vec<Vec<Face>>) -> Result<moda_text::TextHost> {
    build_host(lists, false).map(|(host, _)| host)
}

/// Files with the same typographic family are weight/style variants. A list
/// registers those families in first-appearance order for both shaping lanes.
fn build_host(lists: Vec<Vec<Face>>, collections: bool) -> Result<(moda_text::TextHost, Vec<Option<CollectionFaces>>)> {
    use ttf_parser::{Tag, fonts_in_collection, name_id};

    let mut identity = blake3::Hasher::new();
    let mut overlay = HashMap::new();
    let mut families = Vec::new();
    let mut font_lists = serde_json::Map::new();
    let mut files = serde_json::Map::new();
    let mut keys = serde_json::Map::new();
    let mut collection_faces = Vec::with_capacity(lists.len());
    let list_lengths: Vec<_> = lists.iter().map(Vec::len).collect();

    for (index, list) in lists.into_iter().enumerate() {
        let mut available = (collections && list.iter().any(|face| face.bytes.starts_with(b"ttcf")))
            .then(Vec::new);
        let mut groups: Vec<(Option<String>, Vec<serde_json::Value>)> = Vec::new();
        let mut number = 0;
        for Face { label, bytes } in list {
            let is_collection = collections && bytes.starts_with(b"ttcf");
            let hash = blake3::hash(&bytes);
            if is_collection {
                identity.update(b"indexed-collection");
                // The manifest retains an authored label for each collection source.
                // Identical collection bytes at different paths still share the overlay file.
                identity.update(&(label.len() as u64).to_le_bytes());
                identity.update(label.as_bytes());
            }
            identity.update(hash.as_bytes());
            let extension = if is_collection { "ttc" } else { "ttf" };
            let file = format!("/vork-font-data/{}.{extension}", hash.to_hex());
            let count = if is_collection {
                fonts_in_collection(&bytes)
                    .filter(|count| *count > 0 && *count as usize <= bytes.len().saturating_sub(12) / 4)
                    .ok_or_else(|| anyhow::anyhow!("font {label}: invalid collection face directory"))?
            } else {
                1
            };
            for face_index in 0..count {
                let parsed = parse_face_at(&label, &bytes, face_index).map_err(|error| {
                    if is_collection { error.context(format!("collection face {face_index}")) } else { error }
                })?;
                let style = font_style(&parsed);
                let weight = parsed.weight().to_number();
                if let Some(available) = &mut available {
                    let name = font_name(&parsed, &[name_id::FULL_NAME, name_id::POST_SCRIPT_NAME])
                        .unwrap_or_else(|| {
                            if is_collection { format!("{label} (face {face_index})") } else { label.clone() }
                        });
                    let weight = f32::from(weight);
                    let weights = parsed.variation_axes().into_iter().find(|axis| axis.tag == Tag::from_bytes(b"wght"))
                        .map_or(weight..=weight, |axis| axis.min_value..=axis.max_value);
                    available.push((name, style, weights));
                }
                let name = font_name(&parsed, &[name_id::TYPOGRAPHIC_FAMILY, name_id::FAMILY])
                    .map(|name| name.to_lowercase());
                let group = name.as_ref().and_then(|_| groups.iter().position(|(key, _)| *key == name))
                    .unwrap_or_else(|| {
                        groups.push((name, Vec::new()));
                        groups.len() - 1
                    });
                let url = format!("vork-font:{index}:{number}");
                groups[group].1.push(serde_json::json!({"weight": weight, "style": style, "msdf_ready": true,
                    "atlas_urls": ["vork:vector-lane-only"], "ttf_url": url}));
                let mut file_entry = serde_json::json!({"path": file});
                if is_collection {
                    file_entry["faceIndex"] = serde_json::json!(face_index);
                    file_entry["sourceLabel"] = serde_json::json!(label);
                }
                files.insert(url, file_entry);
                keys.insert(format!("{index}-{number}"), serde_json::json!({"family": list_family(index, group), "ttfPath": file, "order": number}));
                number += 1;
            }
            overlay.entry(file).or_insert(bytes);
        }
        collection_faces.push(available.map(CollectionFaces));
        let mut ordered = Vec::new();
        for (group, (_, variants)) in groups.into_iter().enumerate() {
            let name = list_family(index, group);
            families.push(serde_json::json!({"family_name": name, "category": "", "variants": variants}));
            ordered.push(name);
        }
        font_lists.insert(family(index), serde_json::json!(ordered));
    }
    for length in list_lengths {
        identity.update(&(length as u64).to_le_bytes());
    }
    let root = PathBuf::from(format!("/vork-fonts/{}", identity.finalize().to_hex()));
    let key = |name: &str| root.join(name).to_string_lossy().into_owned();
    overlay.insert(key("catalog.json"), serde_json::to_vec(&serde_json::json!({"platform_fonts": families}))?);
    overlay.insert(key("MANIFEST.json"), serde_json::to_vec(&serde_json::json!({"files": files, "keys": keys, "systemFonts": false, "fontLists": font_lists}))?);
    overlay.insert(key("families-index.json"), serde_json::to_vec(&serde_json::json!({"families": {}}))?);
    let host = moda_text::TextHost::load_with_files(&root, overlay).map_err(|error| anyhow::anyhow!("fonts: {error}"))?;
    Ok((host, collection_faces))
}

/// The widest line of a Moda layout (`paragraphs[].lines[].segments[]`), px.
pub fn widest_line(layout: &serde_json::Value) -> f64 {
    let mut widest: f64 = 0.;
    for paragraph in layout["paragraphs"].as_array().into_iter().flatten() {
        for line in paragraph["lines"].as_array().into_iter().flatten() {
            let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
            for segment in line["segments"].as_array().into_iter().flatten() {
                let (Some(x), Some(width)) = (segment["x"].as_f64(), segment["width"].as_f64()) else { continue };
                left = left.min(x);
                right = right.max(x + width);
            }
            if right > left {
                widest = widest.max(right - left);
            }
        }
    }
    widest
}

/// The HTML Moda's parser reads for text, with HTML's three special characters escaped.
pub fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Moda's path commands (`moda_engine::tess::moda_engine_path_types::PathCmd`), the model Moda's tessellator,
/// strokes, dashes and extrusion read.
pub use moda_engine::tess::moda_engine_path_types::PathCmd;

/// SVG 2 path data (`d`) as Moda's path commands: absolute move, line, cubic, quadratic and arc commands, one
/// subpath per move, and whether each subpath was closed with `Z`. Relative, horizontal, vertical and smooth
/// commands become their absolute forms; arcs stay arcs (Moda converts them to cubics as SVG defines). A command
/// after `Z` starts a new subpath at the closed one's start, as SVG says.
pub fn path_commands(d: &str) -> Result<(Vec<PathCmd>, Vec<bool>)> {
    path_segments(svgtypes::PathParser::from(d).map(|segment|segment.map_err(|e|anyhow::anyhow!("d: {e}"))))
}

/// Normalize parsed SVG segments, including interpolated animation values, through the same path rules.
pub fn path_segments(segments: impl IntoIterator<Item=Result<svgtypes::PathSegment>>) -> Result<(Vec<PathCmd>, Vec<bool>)> {
    use svgtypes::PathSegment::*;
    let mut cmds = Vec::new();
    let mut closed: Vec<bool> = Vec::new();
    let [mut x0, mut y0, mut sx, mut sy] = [0f64; 4];
    // The previous segment's control point, for S and T reflection.
    let mut cubic: Option<(f64, f64)> = None;
    let mut quadratic: Option<(f64, f64)> = None;
    let mut open = false;
    let finite = |values: &[f64]| -> Result<()> {
        anyhow::ensure!(values.iter().all(|v| v.is_finite()), "d: coordinates must be finite");
        Ok(())
    };
    for segment in segments {
        let segment = segment?;
        let at = |abs: bool, x: f64, y: f64| if abs { (x, y) } else { (x0 + x, y0 + y) };
        if !open && !matches!(segment, MoveTo { .. }) {
            // After Z (or at the start, which svgtypes refuses), the next subpath starts where the last one did.
            cmds.push(PathCmd::Move { x: sx, y: sy });
            closed.push(false);
            open = true;
        }
        let (mut next_cubic, mut next_quadratic) = (None, None);
        match segment {
            MoveTo { abs, x, y } => {
                let (x, y) = at(abs, x, y);
                finite(&[x, y])?;
                cmds.push(PathCmd::Move { x, y });
                closed.push(false);
                (x0, y0, sx, sy) = (x, y, x, y);
                open = true;
            }
            LineTo { abs, x, y } => {
                let (x, y) = at(abs, x, y);
                finite(&[x, y])?;
                cmds.push(PathCmd::Line { x, y });
                (x0, y0) = (x, y);
            }
            HorizontalLineTo { abs, x } => {
                let x = if abs { x } else { x0 + x };
                finite(&[x])?;
                cmds.push(PathCmd::Line { x, y: y0 });
                x0 = x;
            }
            VerticalLineTo { abs, y } => {
                let y = if abs { y } else { y0 + y };
                finite(&[y])?;
                cmds.push(PathCmd::Line { x: x0, y });
                y0 = y;
            }
            CurveTo { abs, x1, y1, x2, y2, x, y } => {
                let (cp1, cp2, (x, y)) = (at(abs, x1, y1), at(abs, x2, y2), at(abs, x, y));
                finite(&[cp1.0, cp1.1, cp2.0, cp2.1, x, y])?;
                cmds.push(PathCmd::Curve { x, y, cp1, cp2 });
                next_cubic = Some(cp2);
                (x0, y0) = (x, y);
            }
            SmoothCurveTo { abs, x2, y2, x, y } => {
                let cp1 = cubic.map_or((x0, y0), |(cx, cy)| (2. * x0 - cx, 2. * y0 - cy));
                let (cp2, (x, y)) = (at(abs, x2, y2), at(abs, x, y));
                finite(&[cp2.0, cp2.1, x, y])?;
                cmds.push(PathCmd::Curve { x, y, cp1, cp2 });
                next_cubic = Some(cp2);
                (x0, y0) = (x, y);
            }
            Quadratic { abs, x1, y1, x, y } => {
                let (cp, (x, y)) = (at(abs, x1, y1), at(abs, x, y));
                finite(&[cp.0, cp.1, x, y])?;
                cmds.push(PathCmd::Quadratic { x, y, cp });
                next_quadratic = Some(cp);
                (x0, y0) = (x, y);
            }
            SmoothQuadratic { abs, x, y } => {
                let cp = quadratic.map_or((x0, y0), |(cx, cy)| (2. * x0 - cx, 2. * y0 - cy));
                let (x, y) = at(abs, x, y);
                finite(&[x, y])?;
                cmds.push(PathCmd::Quadratic { x, y, cp });
                next_quadratic = Some(cp);
                (x0, y0) = (x, y);
            }
            EllipticalArc { abs, rx, ry, x_axis_rotation, large_arc, sweep, x, y } => {
                let (x, y) = at(abs, x, y);
                finite(&[rx, ry, x_axis_rotation, x, y])?;
                cmds.push(PathCmd::Arc { x, y, rx, ry, x_axis_rotation, large_arc, sweep });
                (x0, y0) = (x, y);
            }
            ClosePath { .. } => {
                if let Some(last) = closed.last_mut() {
                    *last = true;
                }
                (x0, y0) = (sx, sy);
                open = false;
            }
        }
        cubic = next_cubic;
        quadratic = next_quadratic;
    }
    Ok((cmds, closed))
}

/// The geometric bounds of the outline, including curve and arc extrema.
pub use moda_engine::tess::path_bounds;

/// A CSS colour (SVG 2 / CSS Color 3: names, `#rgb[a]`, `#rrggbb[aa]`, `rgb()`, `rgba()`, `hsl()`, `hsla()`,
/// `transparent`) as straight sRGB-encoded RGBA in 0..1.
pub fn css_color(text: &str) -> Result<[f32; 4]> {
    let color: svgtypes::Color = text
        .trim()
        .parse()
        .map_err(|_| anyhow::anyhow!("{text:?} is not a CSS colour; write a name, #rrggbb, rgb(), rgba(), hsl() or hsla()"))?;
    Ok([color.red, color.green, color.blue, color.alpha].map(|v| f32::from(v) / 255.))
}

/// Canonical 8-bit paint channels used by both path writers.
pub fn color_bytes(color: [f32; 4]) -> [u8; 4] {
    color.map(|v| (v.clamp(0., 1.) * 255.).round() as u8)
}

/// Straight sRGB-encoded RGBA in 0..1 as the `#rrggbbaa` string Moda's colour parser reads.
pub fn moda_color(color: [f32; 4]) -> String {
    let [r, g, b, a] = color_bytes(color);
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use moda_text::{measure::TextMeasurer, parser::parse_rich_text_to_paragraphs, types::InlineStyle};

    #[test]
    fn extrusion_bounds_include_arc_bulges_and_curve_extrema() {
        for d in ["M0 0 A1000 1000 0 1 1 1 0 Z", "M0 0 Q10 20 20 0 Z", "M0 0 C0 40 20 40 20 0 Z"] {
            let (cmds, _) = path_commands(d).unwrap();
            let b = path_bounds(&cmds).unwrap();
            let expected = if d.contains('A') { 2000. } else if d.contains('Q') { 10. } else { 30. };
            assert!(((b[3] - b[1]) - expected).abs() < 0.001, "{d}: {b:?}");
        }
    }

    #[test]
    fn retired_font_namespace_is_released_after_lazy_store() {
        let faces = vec![vec![Face { label: "test".into(),
            bytes: [include_bytes!("../tests/fonts/LiberationSans-Regular.ttf").as_slice(), b"retirement-test"].concat() }]];
        let mut identity = blake3::Hasher::new();
        identity.update(blake3::hash(&faces[0][0].bytes).as_bytes());
        identity.update(&1u64.to_le_bytes());
        let path = PathBuf::from(format!("/vork-fonts/{}", identity.finalize().to_hex())).join("catalog.json");
        let host = host(faces).unwrap();
        let catalog = moda_text::catalog::Catalog::from_catalog_json(&serde_json::from_slice(&moda_text::host::read_file_bytes(&path).unwrap()).unwrap());
        let store = host.vector_font_store_lenient();
        drop(host);
        assert!(store.font_for_variant(&catalog, &family(0), 400, "normal", None).is_some());
        assert!(moda_text::host::read_file_bytes(&path).is_ok());
        drop(store);
        assert!(moda_text::host::read_file_bytes(&path).is_err(), "retired font namespace remains rooted");
    }

    #[test]
    fn font_bytes_are_shared_between_distinct_live_sets() {
        let bytes = include_bytes!("../tests/fonts/LiberationSans-Regular.ttf");
        let face = || Face { label: "shared".into(), bytes: bytes.to_vec() };
        let first = host(vec![vec![face()]]).unwrap();
        let path = PathBuf::from(format!("/vork-font-data/{}.ttf", blake3::hash(bytes).to_hex()));
        let a = moda_text::host::read_file_shared(&path).unwrap();
        let second = host(vec![vec![face()], vec![face()]]).unwrap();
        let b = moda_text::host::read_file_shared(&path).unwrap();
        assert!(std::sync::Arc::ptr_eq(&a, &b));
        drop(first);
        assert!(second.vector_font_store_lenient().font_for_variant(&second.catalog, &family(1), 400, "normal", None).is_some());
        let _ = second.degraded_engine();
    }

    #[test]
    fn font_collection_keeps_one_shared_source_for_matching() {
        let bytes = include_bytes!("../tests/fonts/FontCollection.ttc");
        let source = PathBuf::from(format!("/vork-font-data/{}.ttc", blake3::hash(bytes).to_hex()));
        let lists = || vec![vec![Face { label: "C:/Windows/Fonts/FontCollection.ttc".into(), bytes: bytes.to_vec() }]];
        let (first, _) = canvas_host(lists()).unwrap();
        let shared = moda_text::host::read_file_shared(&source).expect("authored host must retain the shared collection");
        assert_eq!(shared.as_slice(), bytes);
        let (second, _) = canvas_host(lists()).unwrap();
        let again = moda_text::host::read_file_shared(&source).unwrap();
        assert!(std::sync::Arc::ptr_eq(&shared, &again));
        drop(first);

        let store = second.vector_font_store_lenient();
        let spec = moda_text::ops::TextNodeSpec {
            html: "<p style='font-family:vork-font-0;font-weight:700'>Collection</p>".into(),
            ..Default::default()
        };
        let layout = moda_text::vector::accept_vector_layout(
            &spec, &store, &second.catalog, moda_text::vector::VectorPlacement::VectorParity, true, Some(&second),
        ).unwrap();
        assert!(layout.code_point_boxes(10).iter().all(Option::is_some));
    }

    #[test]
    fn authored_families_select_faces_before_falling_back() {
        let face = |bytes: &[u8]| Face { label: "test".into(), bytes: bytes.to_vec() };
        let regular = include_bytes!("../tests/fonts/LiberationSans-Regular.ttf");
        let bold = include_bytes!("../tests/fonts/LiberationSans-Bold.ttf");
        let arabic = include_bytes!("../tests/fonts/NotoSansArabic-Regular.ttf");
        let host = host(vec![
            vec![face(arabic), face(regular), face(bold)],
            vec![face(regular), face(arabic), face(bold)],
            vec![face(bold)],
            vec![face(arabic)],
        ]).unwrap();
        let store = host.vector_font_store_lenient();
        let vector = |body: &str| {
            let spec = moda_text::ops::TextNodeSpec { html: format!(
                "<p style='font-size:40px;font-weight:700'>{body}</p>"
            ).into(), ..Default::default() };
            moda_text::vector::accept_vector_layout(
                &spec, &store, &host.catalog, moda_text::vector::VectorPlacement::VectorParity, true, Some(&host)
            ).unwrap()
        };
        let span = |i, text| format!("<span style='font-family:{}'>{text}</span>", family(i));
        let fallback = vector(&span(0, "1₂A"));
        let explicit = vector(&format!("{}{}", span(3, "1"), span(2, "₂A")));
        assert_eq!(fallback.lines()[0].advance, explicit.lines()[0].advance);
        assert_eq!(fallback.code_point_boxes(3), explicit.code_point_boxes(3));
        assert!(fallback.code_point_boxes(3).iter().all(Option::is_some));

        let engine = host.canvas_engine();
        let spec = |body: String| moda_text::ops::TextNodeSpec { html: format!(
            "<p style='font-size:40px;font-weight:700;line-height:1'>{body}</p>"
        ).into(), ..Default::default() };
        // The base dot is present in both families; the Arabic mark forces
        // the entire grapheme onto the secondary face.
        let mixed = spec(span(1, "1.\u{0651}"));
        let explicit = spec(format!("{}{}", span(2, "1"), span(3, ".\u{0651}")));
        assert_eq!(widest_line(&engine.layout_json(&mixed).unwrap()), widest_line(&engine.layout_json(&explicit).unwrap()));
        assert_eq!(engine.glyph_outlines(&mixed).unwrap(), engine.glyph_outlines(&explicit).unwrap());
        let missing = spec(span(1, "1☃"));
        assert!(engine.layout_json(&missing).unwrap_err().contains("☃"));
        assert!(engine.render_node(&missing).err().unwrap().contains("☃"));
        assert!(engine.glyph_outlines(&missing).unwrap_err().contains("☃"));
    }

    struct Measure;
    impl TextMeasurer for Measure {
        fn measure(&self, text: &str, _: &InlineStyle) -> f64 { text.chars().count() as f64 * 10. }
    }

    #[test]
    fn normal_wrapping_preserves_words_and_nbsp() {
        for text in ["WWWWWWWW", "A\u{a0}B\u{a0}C"] {
            let paragraphs = parse_rich_text_to_paragraphs(&format!("<p>{text}</p>"));
            let lines = moda_text::wrap::layout_paragraph(&paragraphs[0], 25., &Measure);
            assert_eq!(lines.len(), 1, "{text:?}");
        }
        let paragraphs = parse_rich_text_to_paragraphs("<p>AA BB</p>");
        assert_eq!(moda_text::wrap::layout_paragraph(&paragraphs[0], 25., &Measure).len(), 2);
    }

    #[test]
    fn bidi_override_routes_ltr_paragraphs_to_shaping() {
        for attrs in ["", " style=\"direction: ltr\""] {
            assert!(moda_text::paragraph_direction::html_needs_rtl_reorder(
                &format!("<p{attrs}>abc \u{202e}DEF\u{202c} xyz</p>")));
        }
        assert!(!moda_text::paragraph_direction::html_needs_rtl_reorder("<p>abc DEF xyz</p>"));
    }

    #[test]
    fn oblique_survives_font_resolution_and_synthesizes_slant() {
        let host = host(vec![vec![Face { label: "LiberationSans-Regular.ttf".into(),
            bytes: include_bytes!("../tests/fonts/LiberationSans-Regular.ttf").to_vec() }]]).unwrap();
        let html = "<p style=\"font-family: vork-font-0; font-style: oblique\">ABC</p>";
        let runs = moda_text::runs::extract_msdf_runs_by_paragraph(html, &host.catalog);
        assert_eq!(runs[0].font_style, "oblique");
        let store = host.vector_font_store_lenient();
        let spec = moda_text::ops::TextNodeSpec { html: html.into(), ..Default::default() };
        let moda_text::vector::ops::VectorEngineDecision::Vector(ops) =
            moda_text::vector::ops::build_vector_node_ops(&spec, &store, &host.catalog, 1., moda_text::vector::VectorPlacement::VectorParity)
            else { panic!("oblique must draw outlined glyphs"); };
        let records: Vec<_> = ops.ops.iter().flat_map(|op| op.records.iter()).collect();
        assert_eq!(records.len(), 3);
        assert!(records.iter().all(|record| record.glyph_lin[1] != 0.), "oblique must slant every glyph");
    }
}
