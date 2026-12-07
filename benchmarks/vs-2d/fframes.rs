// Scene adapter built as an extra binary in the pinned fframes benchmark crate.
use std::{collections::HashMap, path::Path, sync::Arc};

use fframes::{
    AudioMap, Clip, Color, Duration, DynamicMediaProvider, EncoderOptions, FFramesContext,
    FFramesRenderBackend, Frame, RawFontData, RenderOptions, Svgr, Video,
    cpu::CpuRenderingBackend,
    media,
    usvgr::svgtree::{
        AId, Attribute, EId, NestedNodeData, NestedNodeKind, NestedSvgDocument, StringStorage,
        SvgAttributeValue,
        svgrtypes::{Color as CssColor, FilterValue, FilterValueListParser, Length, LengthUnit},
    },
};
use fframes_skia_renderer::{
    SkiaBackend, SkiaCacheConfig, SkiaFFramesRenderer, SkiaPipelineConcurrencyPolicy,
    SkiaPipelineConfig,
};
use serde_json::Value;

type Node<'a> = Option<NestedNodeData<'a>>;

fn element<'a>(tag_name: EId, attrs: Vec<Attribute<'a>>, children: Vec<Node<'a>>) -> Node<'a> {
    Some(NestedNodeData {
        kind: NestedNodeKind::Element { tag_name },
        attrs: attrs.into_boxed_slice(),
        children,
        static_hash: None,
    })
}

fn attr<'a>(name: AId, value: impl Into<SvgAttributeValue<'a>>) -> Attribute<'a> {
    Attribute {
        name,
        value: value.into(),
    }
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn number(value: &Value, fallback: f64) -> f64 {
    value.as_f64().unwrap_or(fallback)
}

fn time(value: &Value) -> f64 {
    if let Some(value) = value.as_f64() {
        return value;
    }
    let value = string(value);
    if let Some((num, den)) = value.split_once('/') {
        return num.parse::<f64>().unwrap() / den.parse::<f64>().unwrap();
    }
    value.parse().unwrap_or_default()
}

fn mix(a: &Value, b: &Value, t: f64) -> Value {
    if let Some(a) = a
        .as_array()
        .filter(|a| a.first().is_some_and(Value::is_number))
    {
        return Value::Array(
            a.iter()
                .enumerate()
                .map(|(i, a)| mix(a, &b[i], t))
                .collect(),
        );
    }
    if let (Some(a), Some(b)) = (a.as_f64(), b.as_f64()) {
        return Value::from(a + (b - a) * t);
    }
    a.clone()
}

fn sample(track: &Value, at: f64) -> Value {
    let keys = array(&track["keys"]);
    let next = keys.partition_point(|key| time(&key[0]) <= at + 1e-9);
    let key = &keys[next.saturating_sub(1)];
    if next == keys.len() || time(&key[0]) >= at - 1e-9 || track["interpolation"] == "STEP" {
        return key[1].clone();
    }
    let end = &keys[next];
    let mut t = (at - time(&key[0])) / (time(&end[0]) - time(&key[0]));
    if track["interpolation"] == "CUBICSPLINE" {
        t = t * t * (3.0 - 2.0 * t);
    }
    mix(&key[1], &end[1], t)
}

fn svg_value(value: &Value) -> Option<SvgAttributeValue<'static>> {
    match value {
        Value::Number(n) => n.as_f64().map(Into::into),
        Value::String(s) => Some(s.clone().into()),
        Value::Array(values) => Some(
            values
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join(" ")
                .into(),
        ),
        _ => None,
    }
}

struct Scene {
    data: Value,
    masks: HashMap<String, String>,
    frames: usize,
}

struct Draw<'a, 'b, 'media> {
    scene: &'a Scene,
    frame: Frame,
    ctx: &'b FFramesContext<'a, 'media>,
    definitions: Vec<Node<'a>>,
}

impl<'a> Draw<'a, '_, '_> {
    fn node(&mut self, node: &'a Value, id: &str, at: f64) -> Node<'a> {
        let active = &node["active"];
        let start = if active.is_array() {
            time(&active[0])
        } else {
            0.0
        };
        if *active == false
            || (active.is_array() && (at < start - 1e-9 || at >= time(&active[1]) - 1e-9))
        {
            return None;
        }
        let clock = &node["time"];
        let start = if clock["start"].is_null() {
            start
        } else {
            time(&clock["start"])
        };
        let local = (at - start) * number(&clock["speed"], 1.0) + time(&clock["offset"]);
        let mut fields = HashMap::new();
        for layer in array(&node["animation"]) {
            for track in array(&layer["tracks"]) {
                let path = array(&track["path"]);
                if path.len() == 1 {
                    fields.insert(string(&path[0]), sample(track, local));
                }
            }
        }
        for layer in array(&self.scene.data["animation"]) {
            for track in array(&layer["tracks"]) {
                let path = array(&track["path"]);
                if path.len() >= 3 && path[0] == "nodes" && path[path.len() - 2] == node["name"] {
                    fields.insert(string(path.last().unwrap()), sample(track, at));
                }
            }
        }
        let field = |name: &str| fields.get(name).unwrap_or(&node[name]);
        if *field("visible") == false {
            return None;
        }
        let translation = field("translation");
        let scale = field("scale");
        let rotation = field("rotation");
        let angle = if rotation["euler"].is_array() {
            number(&rotation["euler"][2], 0.0)
        } else if array(rotation).len() == 4 {
            2.0 * number(&rotation[2], 0.0).atan2(number(&rotation[3], 1.0))
        } else {
            0.0
        };
        let transform = format!(
            "translate({} {}) rotate({}) scale({} {})",
            number(&translation[0], 0.0),
            number(&translation[1], 0.0),
            angle.to_degrees(),
            number(&scale[0], 1.0),
            number(&scale[1], 1.0)
        );
        let mut attrs = vec![attr(AId::Transform, transform)];
        if let Some(value) = svg_value(field("opacity")) {
            attrs.push(attr(AId::Opacity, value));
        }

        if let Some(definition) = self.scene.masks.get(string(&node["name"])) {
            let shape = element(
                EId::Path,
                vec![
                    attr(AId::D, string(field("d")).to_owned()),
                    attr(AId::Transform, attrs.remove(0).value),
                    attr(AId::Fill, string(field("fill")).to_owned()),
                ],
                vec![],
            );
            self.definitions.push(element(
                EId::ClipPath,
                vec![attr(AId::Id, format!("clip-{definition}"))],
                vec![shape.clone()],
            ));
            self.definitions.push(element(
                EId::Mask,
                vec![attr(AId::Id, format!("mask-{definition}"))],
                vec![shape],
            ));
            return None;
        }
        for (name, attr_name, prefix) in [
            ("clip-path", AId::ClipPath, "clip"),
            ("mask", AId::Mask, "mask"),
        ] {
            if let Some(target) = self.scene.masks.get(string(field(name))) {
                attrs.push(attr(attr_name, format!("url(#{prefix}-{target})")));
            }
        }
        if let Some(value) = field("filter")
            .as_str()
            .filter(|v| !matches!(v.trim(), "" | "none"))
        {
            let filter = make_filter(value)
                .unwrap_or_else(|| panic!("unsupported CSS filter on node {id}: {value}"));
            let filter_id = format!("filter-{id}");
            attrs.push(attr(AId::Filter, format!("url(#{filter_id})")));
            self.definitions.push(element(
                EId::Filter,
                vec![
                    attr(AId::Id, filter_id),
                    attr(AId::X, "-75%"),
                    attr(AId::Y, "-75%"),
                    attr(AId::Width, "250%"),
                    attr(AId::Height, "250%"),
                    attr(AId::ColorInterpolationFilters, "sRGB"),
                ],
                filter,
            ));
        }

        let fill = field("fill");
        if fill["image"].is_string() {
            let info = &self.scene.data["images"][string(&fill["image"])];
            let file = string(&info["file"]);
            let image = if file.ends_with(".mp4") {
                Clip::new(file, ..)
                    .image(&self.frame, self.ctx)
                    .map(|image| image.href())
            } else {
                self.ctx.get_image(file).map(media::ImageData::href)
            };
            let bounds = &self.scene.data["benchImageBounds"][id];
            let clip_id = format!("media-{id}");
            self.definitions.push(element(
                EId::ClipPath,
                vec![attr(AId::Id, clip_id.clone())],
                vec![element(
                    EId::Path,
                    vec![attr(AId::D, string(field("d")).to_owned())],
                    vec![],
                )],
            ));
            let fit = match string(&fill["fit"]) {
                "fill" => "none",
                "contain" => "xMidYMid meet",
                _ => "xMidYMid slice",
            };
            let image = image
                .map(|image| {
                    element(
                        EId::Image,
                        vec![
                            attr(AId::Href, image),
                            attr(AId::PreserveAspectRatio, fit),
                            attr(AId::X, number(&bounds[0], 0.0)),
                            attr(AId::Y, number(&bounds[1], 0.0)),
                            attr(AId::Width, number(&bounds[2], 0.0)),
                            attr(AId::Height, number(&bounds[3], 0.0)),
                        ],
                        vec![],
                    )
                })
                .flatten();
            return element(
                EId::G,
                attrs,
                vec![element(
                    EId::G,
                    vec![attr(AId::ClipPath, format!("url(#{clip_id})"))],
                    vec![image],
                )],
            );
        }

        for name in [
            "stroke-width",
            "stroke-linecap",
            "stroke-linejoin",
            "stroke-miterlimit",
            "stroke-dasharray",
            "stroke-dashoffset",
            "stroke-opacity",
            "fill-rule",
            "fill-opacity",
            "pathLength",
        ] {
            if let Some(value) = svg_value(field(name)) {
                attrs.push(attr(AId::from_str(name).unwrap(), value));
            }
        }
        for (kind, name) in [(AId::Fill, "fill"), (AId::Stroke, "stroke")] {
            let Some(paint) = field(name).as_str() else {
                continue;
            };
            let gradient = &self.scene.data["benchGradients"][paint];
            if gradient.is_object() {
                let gradient_id = format!("gradient-{id}-{name}");
                let mut gradient_attrs = vec![attr(AId::Id, gradient_id.clone())];
                for name in ["x1", "x2", "y1", "y2"] {
                    gradient_attrs.push(attr(
                        AId::from_str(name).unwrap(),
                        time(&gradient["direction"][name]),
                    ));
                }
                let colors = array(&gradient["colors"]);
                let stops = colors
                    .iter()
                    .enumerate()
                    .map(|(i, color)| {
                        element(
                            EId::Stop,
                            vec![
                                attr(AId::Offset, i as f64 / (colors.len() - 1) as f64),
                                attr(AId::StopColor, string(color)),
                            ],
                            vec![],
                        )
                    })
                    .collect();
                self.definitions
                    .push(element(EId::LinearGradient, gradient_attrs, stops));
                attrs.push(attr(kind, format!("url(#{gradient_id})")));
            } else {
                attrs.push(attr(kind, paint.to_owned()));
            }
        }

        match string(field("type")) {
            "path" => {
                attrs.push(attr(AId::D, string(field("d")).to_owned()));
                element(EId::Path, attrs, vec![])
            }
            "text" => {
                let fonts = field("font");
                let primary = if fonts.is_array() { &fonts[0] } else { fonts };
                let font = &self.scene.data["benchFonts"][string(primary)];
                let size = number(field("font-size"), 16.0);
                let align = string(field("text-align"));
                let width = number(field("width"), 0.0);
                let (anchor, x) = match align {
                    "center" => ("middle", width / 2.0),
                    "right" => ("end", width),
                    _ => ("start", 0.0),
                };
                attrs.extend([
                    attr(AId::FontFamily, string(&font["native_family"])),
                    attr(AId::FontSize, size),
                    attr(AId::TextAnchor, anchor),
                    attr(
                        AId::FontWeight,
                        svg_value(field("font-weight"))
                            .or_else(|| svg_value(&font["native_weight"]))
                            .unwrap_or("normal".into()),
                    ),
                ]);
                for name in ["letter-spacing", "font-style"] {
                    if let Some(value) = svg_value(field(name)) {
                        attrs.push(attr(AId::from_str(name).unwrap(), value));
                    }
                }
                let baseline = number(&font["ascent"], 0.82) * size;
                let line_height = number(field("line-height"), 1.2) * size;
                let text = |line: &str| {
                    Some(NestedNodeData {
                        kind: NestedNodeKind::Text(StringStorage::new_owned(line.to_owned())),
                        attrs: Box::new([]),
                        children: vec![],
                        static_hash: None,
                    })
                };
                let content = field("content");
                let lines =
                    if let Some(runs) = content.as_array() {
                        let runs =
                            runs.iter()
                                .map(|run| {
                                    let mut attrs = Vec::new();
                                    for name in [
                                        "fill",
                                        "font-size",
                                        "font-style",
                                        "font-weight",
                                        "letter-spacing",
                                    ] {
                                        if let Some(value) = svg_value(&run[name]) {
                                            attrs.push(attr(AId::from_str(name).unwrap(), value));
                                        }
                                    }
                                    if let Some(file) = run["font"].as_str() {
                                        attrs.push(attr(AId::FontFamily,
                                string(&self.scene.data["benchFonts"][file]["native_family"])));
                                    }
                                    element(EId::Tspan, attrs, vec![text(string(&run["content"]))])
                                })
                                .collect();
                        vec![element(
                            EId::Tspan,
                            vec![attr(AId::X, x), attr(AId::Y, baseline)],
                            runs,
                        )]
                    } else {
                        string(content)
                            .split('\n')
                            .enumerate()
                            .map(|(i, line)| {
                                element(
                                    EId::Tspan,
                                    vec![
                                        attr(AId::X, x),
                                        attr(AId::Y, baseline + i as f64 * line_height),
                                    ],
                                    vec![text(line)],
                                )
                            })
                            .collect()
                    };
                element(EId::Text, attrs, lines)
            }
            _ => element(
                EId::G,
                attrs,
                array(&node["children"])
                    .iter()
                    .enumerate()
                    .map(|(i, child)| self.node(child, &format!("{id}-{i}"), local))
                    .collect(),
            ),
        }
    }
}

fn make_filter(filter: &str) -> Option<Vec<Node<'static>>> {
    let mut filters = FilterValueListParser::from(filter);
    let effect = filters.next()?.ok()?;
    if filters.next().is_some() {
        return None;
    }
    let px = |value: Length| {
        (matches!(value.unit, LengthUnit::None | LengthUnit::Px) && value.number.is_finite())
            .then_some(value.number)
    };
    let primitive = match effect {
        FilterValue::Blur(radius) => element(
            EId::FeGaussianBlur,
            vec![attr(AId::StdDeviation, px(radius)?)],
            vec![],
        ),
        FilterValue::DropShadow {
            color,
            dx,
            dy,
            std_dev,
        } => element(
            EId::FeDropShadow,
            vec![
                attr(AId::Dx, px(dx)?),
                attr(AId::Dy, px(dy)?),
                attr(AId::StdDeviation, px(std_dev)?),
                attr(
                    AId::FloodColor,
                    SvgAttributeValue::Color(color.unwrap_or_else(CssColor::black)),
                ),
            ],
            vec![],
        ),
        _ => return None,
    };
    Some(vec![primitive])
}

impl Video for Scene {
    const FPS: usize = 30;
    const WIDTH: usize = 1920;
    const HEIGHT: usize = 1080;
    const BACKGROUND_COLOR: Color = Color::hex("#000000");

    fn duration(&self) -> Duration<'_> {
        Duration::Frames(self.frames)
    }

    fn audio(&self) -> AudioMap<'_> {
        AudioMap::none()
    }

    fn render_frame<'a>(&'a self, frame: Frame, ctx: &FFramesContext<'a, '_>) -> Svgr<'a> {
        let at = frame.index as f64 / Self::FPS as f64;
        let mut draw = Draw {
            scene: self,
            frame,
            ctx,
            definitions: Vec::new(),
        };
        let mut children = vec![element(
            EId::Rect,
            vec![
                attr(AId::X, "0"),
                attr(AId::Y, "0"),
                attr(AId::Width, "100%"),
                attr(AId::Height, "100%"),
                attr(AId::Fill, string(&self.data["render"]["background"])),
            ],
            vec![],
        )];
        children.extend(
            array(&self.data["nodes"])
                .iter()
                .enumerate()
                .map(|(i, node)| draw.node(node, &i.to_string(), at)),
        );
        children.insert(0, element(EId::Defs, vec![], draw.definitions));
        Svgr {
            svg_tree: NestedSvgDocument::from_nodes(vec![element(
                EId::Svg,
                vec![
                    attr(AId::Width, Self::WIDTH),
                    attr(AId::Height, Self::HEIGHT),
                    attr(
                        AId::ViewBox,
                        svg_value(&self.data["composition"]["viewBox"]).unwrap(),
                    ),
                ],
                children,
            )]),
        }
    }
}

fn collect_masks(
    nodes: &[Value],
    names: &mut Vec<String>,
    ids: &mut HashMap<String, String>,
    prefix: &str,
) {
    for (index, node) in nodes.iter().enumerate() {
        let id = format!("{prefix}{index}");
        ids.insert(string(&node["name"]).to_owned(), id.clone());
        for field in ["clip-path", "mask"] {
            if let Some(target) = node[field].as_str() {
                names.push(target.to_owned());
            }
        }
        collect_masks(array(&node["children"]), names, ids, &format!("{id}-"));
    }
}

fn render<B: FFramesRenderBackend>(
    scene: &Scene,
    backend: B,
    path: &Path,
    media: &DynamicMediaProvider<'_>,
    encoder: &str,
) {
    let params: &[(&str, &str)] = match encoder {
        "h264_videotoolbox" => &[("allow_sw", "0")],
        "libx264" => &[("preset", "medium")],
        "h264_nvenc" => &[],
        _ => panic!("unsupported encoder {encoder}"),
    };
    let codec = std::ffi::CString::new(encoder).unwrap();
    assert!(
        !unsafe { fframes::ffmpeg_sys_fframes::avcodec_find_encoder_by_name(codec.as_ptr()) }
            .is_null()
    );
    let opts = RenderOptions {
        media: Some(media),
        load_system_fonts: false,
        logger: fframes::FFramesLoggerVariant::Silent,
        video_encoder_options: EncoderOptions {
            preferred_encoder: Some(encoder),
            codec_params: Some(params),
            bitrate: Some(12_000_000),
            gop_size: 60,
            ..Default::default()
        },
        ..Default::default()
    };
    fframes::render(path, scene, backend, &opts).expect("complete export");
    println!("encoder={encoder}");
}

#[cfg(target_os = "macos")]
fn gpu() -> impl SkiaBackend {
    fframes_skia_renderer::metal::SkiaMetalCtx::new(Scene::WIDTH, Scene::HEIGHT)
        .expect("Metal device")
}

#[cfg(not(target_os = "macos"))]
fn gpu() -> impl SkiaBackend {
    use ash::vk;
    let entry = unsafe { ash::Entry::load() }.expect("Vulkan loader");
    let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
    let instance = unsafe {
        entry.create_instance(
            &vk::InstanceCreateInfo::default().application_info(&app),
            None,
        )
    }
    .expect("Vulkan instance");
    let device = unsafe { instance.enumerate_physical_devices() }.unwrap().into_iter()
        .find(|&device| unsafe { instance.get_physical_device_properties(device) }.device_type
            != vk::PhysicalDeviceType::CPU).expect("hardware Vulkan GPU");
    fframes_skia_renderer::vulkan::SkiaVulkanCtx::new_with_device(
        entry,
        instance,
        device,
        Scene::WIDTH,
        Scene::HEIGHT,
    )
    .expect("Skia Vulkan")
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.len() == 2 && args[1] == "--version" {
        println!("vork-suite (fframes commit {})", env!("VS2D_FFRAMES_COMMIT"));
        return;
    }
    assert!(
        matches!(args.len(), 3 | 6),
        "usage: vork-suite SCENE_JSON OUTPUT_MP4 [skia|cpu max|CONTEXTS ENCODER]"
    );
    let renderer = args.get(3).map_or("skia", String::as_str);
    let parallelism = args.get(4).map_or("max", String::as_str);
    let default_encoder = if cfg!(target_os = "macos") {
        "h264_videotoolbox"
    } else {
        "libx264"
    };
    let encoder = args.get(5).map_or(default_encoder, String::as_str);
    let path = Path::new(&args[1]);
    let data: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).expect("scene JSON");
    let public = path.parent().unwrap().join("public");
    let mut provider = DynamicMediaProvider::default();
    for file in data["benchFonts"].as_object().unwrap().keys() {
        provider = provider.with_font(RawFontData {
            file_name: file.clone(),
            data: Arc::new(std::fs::read(public.join(file)).unwrap()),
        });
    }
    let mut stills = HashMap::new();
    if let Some(images) = data["images"].as_object() {
        for image in images.values() {
            let file = string(&image["file"]);
            if file.ends_with(".mp4") {
                provider = provider.with_video(
                    file,
                    media::VideoMedia {
                        metadata: None,
                        path: public.join(file),
                    },
                );
            } else {
                stills.insert(file.to_owned(), std::fs::read(public.join(file)).unwrap());
            }
        }
    }
    for (file, bytes) in &stills {
        provider =
            provider.with_image(file, media::ImageData::new_from_bytes(file, bytes).unwrap());
    }
    let mut names = Vec::new();
    let mut ids = HashMap::new();
    collect_masks(array(&data["nodes"]), &mut names, &mut ids, "");
    let masks = names
        .into_iter()
        .filter_map(|name| ids.get(&name).map(|id| (name, id.clone())))
        .collect();
    let scene = Scene {
        frames: (time(&data["render"]["duration"]) * Scene::FPS as f64).round() as usize,
        data,
        masks,
    };
    let output = Path::new(&args[2]);
    if renderer == "cpu" {
        let backend = CpuRenderingBackend {
            concurrency: fframes::get_thread_count(),
            text_cache_capacity: 100_000,
            ..Default::default()
        };
        render(&scene, backend, output, &provider, encoder);
        return;
    }
    assert_eq!(renderer, "skia");
    let concurrency_policy = if parallelism == "max" {
        SkiaPipelineConcurrencyPolicy::MaxPerformance
    } else {
        let contexts = parallelism.parse().expect("Skia context count");
        assert!(contexts > 0, "Skia context count must be positive");
        SkiaPipelineConcurrencyPolicy::Concurrency(contexts)
    };
    let backend = gpu();
    let backend = SkiaFFramesRenderer::new(
        SkiaPipelineConfig {
            concurrency_policy,
            cache: SkiaCacheConfig {
                text_capacity: 100_000,
                geometry_capacity: 100_000,
                geometry_bytes: 51_200_000,
            },
            ..Default::default()
        },
        &backend,
    );
    render(&scene, backend, output, &provider, encoder);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slack_thread_drop_shadow() {
        for filter in [
            "drop-shadow(rgba(0, 0, 0, 0.533) 0px 2px 3px)",
            "drop-shadow(0px 2px 3px rgba(0, 0, 0, 0.533))",
        ] {
            let nodes = make_filter(filter).expect("authored drop-shadow");
            let shadow = nodes[0].as_ref().unwrap();
            assert!(matches!(
                shadow.kind,
                NestedNodeKind::Element { tag_name: EId::FeDropShadow }
            ));
            for expected in [
                attr(AId::Dx, 0.0),
                attr(AId::Dy, 2.0),
                attr(AId::StdDeviation, 3.0),
                attr(
                    AId::FloodColor,
                    SvgAttributeValue::Color(CssColor::new_rgba(0, 0, 0, 136)),
                ),
            ] {
                let actual = shadow.attrs.iter().find(|a| a.name == expected.name).unwrap();
                assert_eq!(actual.value, expected.value);
            }
        }
    }
}
