use super::Question;
use crate::{animation, display_program, materials, programs};
use anyhow::{Context, Result};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use vork_scene::v2::{self, Input, OpenPbrKind};
use vork_slang::{InputLayout, Type};

pub(super) fn read_batch(
    scene: &v2::Scene,
    base: &Path,
    opened: &crate::footage::Opened,
    questions: &[(usize, Question)],
    answers: &mut [Value],
) -> Result<()> {
    if questions.is_empty() {
        return Ok(());
    }
    for (_, question) in questions {
        if !scene.materials.contains_key(&question.name) {
            anyhow::bail!(
                "ask: {}",
                v2::diagnostics::unknown(
                    "material",
                    &question.name,
                    scene.materials.keys().map(String::as_str),
                )
            );
        }
    }
    let names: BTreeSet<_> = questions.iter().map(|(_, q)| q.name.as_str()).collect();
    let animated = scene.animation.iter().flat_map(|layer| layer.tracks.iter().flatten()).any(|track| {
        matches!(track.path.as_slice(), [root, name, ..] if root == "materials" && names.contains(name.as_str()))
    });
    let folded;
    let mut plan = None;
    let mut varying = BTreeMap::<_, BTreeSet<_>>::new();
    let scene = if animated {
        let mut copy = scene.clone();
        let mut compiled = animation::Plan::compile_in(scene, base, None, opened)?;
        animation::fold_material_inputs_in(&mut copy, &mut compiled)?;
        for (name, input) in compiled.material_inputs() {
            if names.contains(name.as_str()) {
                varying.entry(name).or_default().insert(input);
            }
        }
        if !varying.is_empty() {
            plan = Some(compiled);
        }
        folded = copy;
        &folded
    } else {
        scene
    };
    let views = view_materials(scene);
    let mut records = BTreeMap::new();
    let mut next_slot = 0;
    for (_, q) in questions {
        let name = q.name.as_str();
        if let std::collections::btree_map::Entry::Vacant(entry) = records.entry(name) {
            let mut plan = plan.as_mut();
            let start = plan
                .as_ref()
                .map_or(0, |plan| plan.material_binding_count());
            let varying = varying.get(name);
            let record = match scene.materials[name].implementation() {
                v2::MaterialImplementation::OpenPbr => {
                    openpbr(scene, name, varying, plan.as_deref_mut(), next_slot)?
                }
                v2::MaterialImplementation::Source(_) => program(
                    scene,
                    base,
                    name,
                    views.contains(name),
                    varying,
                    plan.as_deref_mut(),
                    next_slot,
                )?,
            };
            let end = plan
                .as_ref()
                .map_or(0, |plan| plan.material_binding_count());
            next_slot += record.slots();
            entry.insert((record, start..end));
        }
    }

    // Reuse the original exact instant for steps, and sample all bindings once
    // when multiple material questions ask for the same time.
    let mut timed = BTreeMap::<_, Vec<_>>::new();
    let mut values: Vec<_> = questions.iter().map(|(_, q)| vec![None; q.times.len()]).collect();
    for (index, (_, q)) in questions.iter().enumerate() {
        let (record, bindings) = &records[q.name.as_str()];
        for (position, time) in q.times.iter().enumerate() {
            if bindings.is_empty() {
                values[index][position] = Some(record.answer(std::iter::empty()));
            } else {
                timed
                    .entry(time.exact())
                    .or_default()
                    .push((index, position, record, bindings));
            }
        }
    }
    if let Some(plan) = &plan {
        let mut samples = plan.samples();
        for (time, reads) in timed {
            let request = vork_time::Request::Exact(vork_time::exact::Germ::point(time));
            plan.sample_material_request(&request, request.numeric()?, 0., &mut samples)?;
            for (index, position, record, bindings) in reads {
                values[index][position] = Some(record.answer(plan.material_values_in(&samples, bindings.clone())));
            }
        }
    }
    for ((index, question), values) in questions.iter().zip(values) {
        answers[*index] = question.shape(values.into_iter().flatten().collect())?;
    }
    Ok(())
}

fn view_materials(scene: &v2::Scene) -> BTreeSet<&str> {
    let mut views = BTreeSet::new();
    if (scene.is_canvas() || scene.render.settings.studio_clay.is_none())
        && let Some(v2::NameOr::Name(name)) =
            scene.composition.as_ref().and_then(|c| c.view.as_ref())
    {
        views.insert(name.as_str());
    }
    fn visit<'a>(nodes: &'a [v2::Node], views: &mut BTreeSet<&'a str>) {
        for node in nodes {
            if let Some(v2::NameOr::Name(name)) =
                node.composition.as_ref().and_then(|c| c.view.as_ref())
            {
                views.insert(name.as_str());
            }
            visit(&node.children, views);
        }
    }
    visit(&scene.nodes, &mut views);
    views
}

enum Record {
    OpenPbr(Map<String, Value>),
    Program {
        layout: InputLayout,
        words: Vec<u32>,
        defaults: Map<String, Value>,
        base_slot: usize,
        exposure_word: Option<usize>,
        hair: bool,
        hair_image: Option<Value>,
    },
}

impl Record {
    fn slots(&self) -> usize {
        match self {
            Self::OpenPbr(_) => 1,
            Self::Program { words, .. } => words.len(),
        }
    }

    fn answer<'a>(
        &self,
        writes: impl Iterator<Item = (&'a animation::MaterialBinding, &'a animation::Sample)>,
    ) -> Value {
        let answer = match self {
            Record::OpenPbr(values) => {
                let mut values = values.clone();
                for (binding, sample) in writes {
                    let input = v2::OPENPBR_TABLE[binding.parameter].name;
                    let animation::Sample::Numeric(value) = sample else {
                        unreachable!("OpenPBR record writes are numeric")
                    };
                    let value = numeric(value);
                    if values[input].get("attribute").is_some()
                        || values[input].get("image").is_some()
                    {
                        values.get_mut(input).unwrap()["factor"] = value;
                    } else {
                        values.insert(input.into(), value);
                    }
                }
                values
            }
            Record::Program {
                layout,
                words,
                defaults,
                base_slot,
                exposure_word,
                hair,
                hair_image,
            } => {
                let mut words = words.clone();
                for (binding, sample) in writes {
                    let value = programs::sample_words(sample, binding);
                    let slot = binding.slot - base_slot;
                    words[slot..slot + value.len()].copy_from_slice(&value);
                }
                display_program::normalize_exposure(&mut words, *exposure_word);
                let mut values = defaults.clone();
                for (index, field) in layout.fields.iter().enumerate() {
                    if (*hair && hair_image_field(&field.name))
                        || words[index / 32] & (1 << (index % 32)) == 0
                    {
                        continue;
                    }
                    let word = words[field.offset];
                    if let Some(enumeration) = &field.enumeration {
                        values.insert(
                            field.name.clone(),
                            json!(enumeration.cases[word as usize].to_ascii_lowercase()),
                        );
                        continue;
                    }
                    let value = match field.ty {
                        Type::Bool => json!(word != 0),
                        Type::Int => json!(word as i32),
                        Type::Uint => json!(word),
                        Type::Float => json!(f32::from_bits(word)),
                        Type::Vector(width) => json!(
                            words[field.offset..field.offset + width as usize]
                                .iter()
                                .copied()
                                .map(f32::from_bits)
                                .collect::<Vec<_>>()
                        ),
                        _ => continue,
                    };
                    values.insert(field.name.clone(), value);
                }
                if let Some(image) = hair_image {
                    let mut image = image.clone();
                    let color = &values["color"];
                    image["factor"] = color
                        .get("factor")
                        .cloned()
                        .filter(|v| !v.is_null())
                        .unwrap_or_else(|| {
                            if color.is_object() {
                                json!([1., 1., 1.])
                            } else {
                                color.clone()
                            }
                        });
                    values.insert("color".into(), image);
                }
                values
            }
        };
        Value::Object(answer)
    }
}

fn numeric(values: &[f32]) -> Value {
    match values {
        [value] => json!(value),
        _ => json!(values),
    }
}

fn image(
    scene: &v2::Scene,
    binding: &v2::TextureBinding,
    channel: Option<v2::Channel>,
) -> Result<Value> {
    let mut value = serde_json::to_value(binding)?;
    value["channel"] = json!(channel);
    value["color_space"] = json!(
        scene
            .images
            .get(&binding.image)
            .with_context(|| format!("unknown image {:?}", binding.image))?
            .color_space
    );
    Ok(value)
}

fn openpbr(
    scene: &v2::Scene,
    name: &str,
    varying: Option<&BTreeSet<String>>,
    plan: Option<&mut animation::Plan>,
    base_slot: usize,
) -> Result<Record> {
    let empty = BTreeSet::new();
    let varying = varying.unwrap_or(&empty);
    let builder = materials::openpbr_values(scene, Some(name), varying, |_| Ok(0))?.builder;
    let material = &scene.materials[name];
    let mut values = Map::new();
    for parameter in v2::OPENPBR_TABLE {
        let input = parameter.name;
        let words = builder.get(input);
        let value = match material.inputs.get(input).filter(|_| builder.bound(input)) {
            Some(Input::Texture(binding)) => image(
                scene,
                binding,
                Some(materials::openpbr_texture_channel(parameter.kind, binding)),
            )?,
            Some(Input::Attribute(binding)) => serde_json::to_value(binding)?,
            _ if parameter.kind == OpenPbrKind::Bool => json!(words[0] != 0.),
            _ if parameter.default.is_empty() && !builder.has_explicit_vector(input) => {
                json!({"source": parameter.default_text, "evaluation": "per_shading_point"})
            }
            _ => numeric(words),
        };
        values.insert(input.into(), value);
    }
    if let Some(plan) = plan {
        let record = bytemuck::bytes_of(&builder.record);
        for input in varying {
            let bindings = materials::track_targets((name, input), &[0], record)?
                .into_iter()
                .map(|(slot, parameter, value)| animation::MaterialBinding {
                    slot: base_slot + slot,
                    parameter,
                    storage: None,
                    enum_tokens: None,
                    default: animation::Sample::numeric(value),
                    offset: 0.,
                })
                .collect();
            plan.bind_material(&(name.into(), input.clone()), bindings)?;
        }
    }
    Ok(Record::OpenPbr(values))
}

fn view_image(material: &v2::Material, input: &str) -> Option<Value> {
    let mut data = display_program::library_inputs(material, input, None).peekable();
    let first = *data.peek()?;
    let mut answer = json!({"source": "library", "program": first.program});
    if first.displays.is_empty() && first.luminances.is_empty() {
        if let vork_scene::libraries::ProgramImage::File(path) = first.image {
            answer["file"] = json!(path);
        } else {
            answer["input"] = json!(first.input);
        }
    } else {
        let mut depends_on = vec!["output.display"];
        if data.any(|variant| !variant.luminances.is_empty()) {
            depends_on.extend(["output.peak_luminance", "output.reference_white"]);
        }
        answer["input"] = json!(input);
        answer["depends_on"] = json!(depends_on);
    }
    Some(answer)
}

fn hair_image_field(name: &str) -> bool {
    matches!(name, "bound_color_image" | "bound_color_channel")
}

fn program(
    scene: &v2::Scene,
    base: &Path,
    name: &str,
    view: bool,
    varying: Option<&BTreeSet<String>>,
    plan: Option<&mut animation::Plan>,
    base_slot: usize,
) -> Result<Record> {
    let material = &scene.materials[name];
    let compiler = vork_slang::Compiler::discover();
    let (compiler, source, origin) = if view {
        let (source, origin) = display_program::source(scene, base, &material.program)?;
        (compiler, source, origin)
    } else {
        let surface = programs::SurfaceSource::material(material);
        let (source, origin) = surface.source(scene, base)?;
        (surface.compiler(scene, &compiler)?, source, origin)
    };
    let abi = programs::abi();
    let layout = compiler.reflect_inputs(&abi, &source, &origin)?;
    let supplied = programs::input_values(material)?;
    let hair = material.program == "std/hair";
    let hair_image = match material.inputs.get("color") {
        Some(Input::Texture(binding)) if hair => Some(image(
            scene,
            binding,
            Some(programs::hair_color_channel(binding)),
        )?),
        _ => None,
    };
    // Resource slots are irrelevant to the numeric words and the track baselines.
    let mut words = layout.pack(&supplied, |_, _| Ok(0))?;
    if let (Some(plan), Some(varying)) = (plan, varying) {
        let tracks = varying.iter().map(|input| (name.to_owned(), input.clone()));
        programs::bind_input_tracks(
            plan,
            tracks,
            &layout,
            &mut words,
            base_slot,
            0.,
            view && display_program::DISCRETE_INPUTS,
        )?;
    }
    let exposure_word = if view {
        display_program::exposure_word(&layout, &material.program)?
    } else {
        None
    };
    let mut defaults = Map::new();
    if layout.fields.iter().enumerate().any(|(i, f)| {
        matches!(
            f.ty,
            Type::Float | Type::Vector(_) | Type::Int | Type::Uint | Type::Bool
        ) && words[i / 32] & (1 << (i % 32)) == 0
    }) {
        for (field, value) in compiler.input_defaults(&abi, &source, &origin)? {
            if hair && hair_image_field(&field) {
                continue;
            }
            defaults.insert(
                field,
                value.unwrap_or_else(|| json!({"source": "program initializer"})),
            );
        }
    }
    for field in &layout.fields {
        if (hair && hair_image_field(&field.name))
            || matches!(
                field.ty,
                Type::Float | Type::Vector(_) | Type::Int | Type::Uint | Type::Bool
            )
        {
            continue;
        }
        let value = match supplied.get(&field.name) {
            Some(value) if field.ty == Type::Image => {
                let binding: v2::TextureBinding = serde_json::from_value(value.clone())?;
                image(scene, &binding, binding.channel.clone())?
            }
            Some(value) => value.clone(),
            None if view && field.ty == Type::Image => view_image(material, &field.name)
                .unwrap_or_else(|| json!({"source": "program initializer"})),
            None => json!({"source": "program initializer"}),
        };
        defaults.insert(field.name.clone(), value);
    }
    for (input, buffer) in material.buffer_inputs() {
        defaults.insert(input.clone(), json!({"buffer": buffer}));
    }
    Ok(Record::Program {
        layout,
        words,
        defaults,
        base_slot,
        exposure_word,
        hair,
        hair_image,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(scene: Value, questions: Value) -> Result<Value> {
        super::super::scene(v2::from_test_value(scene)?, Path::new("."), &questions)
    }

    #[test]
    #[ignore = "requires pinned Slang"]
    fn asks_for_view_step_tracks_in_a_mixed_batch() -> Result<()> {
        let answers = ask(
            json!({
                "version": 2,
                "nodes": [{"name": "anchor"}],
                "composition": {"view": "view"},
                "programs": {"display": {"source": r#"
                    import std.view;
                    enum Look { Plain, Warm };
                    struct Inputs { bool enabled; Look look; };
                    ViewResult view(ViewContext ctx, Inputs i) {
                        return finish_view(ctx.color * (i.enabled ? 2. : 1.) * (i.look == Look::Warm ? .5 : 1.), ctx, 1.);
                    }
                "#}},
                "materials": {
                    "view": {"program": "display", "inputs": {"enabled": false, "look": "plain"}},
                    "bread": {}
                },
                "animation": [{"tracks": [
                    {"path": ["materials", "view", "inputs", "enabled"],
                     "interpolation": "STEP", "keys": [[0, false], [1, true]]},
                    {"path": ["materials", "view", "inputs", "look"],
                     "interpolation": "STEP", "keys": [[0, "plain"], [1, "warm"]]},
                    {"path": ["materials", "bread", "inputs", "base_weight"],
                     "keys": [[0, 0], [1, 1]]}
                ]}]
            }),
            json!([
                {"material": "view", "read": "inputs", "at": [0.5, "999999999/1000000000", 1]},
                {"node": "anchor", "read": "transform"},
                {"material": "bread", "read": "inputs", "at": [1, 0.5]}
            ]),
        )?;
        assert_eq!(
            answers[0],
            json!([
                {"enabled": false, "look": "plain"},
                {"enabled": false, "look": "plain"},
                {"enabled": true, "look": "warm"}
            ])
        );
        assert_eq!(answers[1].as_array().unwrap().len(), 16);
        assert_eq!(answers[2][0]["base_weight"], json!(1.));
        assert_eq!(answers[2][1]["base_weight"], json!(0.5));
        Ok(())
    }

    #[test]
    #[ignore = "requires pinned Slang"]
    fn asks_for_authored_hair_color_bindings() -> Result<()> {
        let answers = ask(
            json!({
                "version": 2, "nodes": [],
                "images": {"pigment": {"file": "absent.png", "color_space": "sRGB"}},
                "materials": {
                    "plain": {"program": "std/hair"},
                    "image": {"program": "std/hair", "inputs": {"color": {"image": "pigment"}}},
                    "bound": {"program": "std/hair", "inputs": {"color": {
                        "image": "pigment", "attribute": "strand_tint", "channel": "g",
                        "factor": [0.25, 0.5, 0.75]
                    }}}
                }
            }),
            json!([
                {"material": "plain", "read": "inputs"},
                {"material": "image", "read": "inputs"},
                {"material": "bound", "read": "inputs"}
            ]),
        )?;
        assert_eq!(
            answers[1]["color"],
            json!({
                "image": "pigment", "channel": "rgb", "color_space": "sRGB", "factor": [1., 1., 1.]
            })
        );
        assert_eq!(
            answers[2]["color"],
            json!({
                "image": "pigment", "channel": "g", "color_space": "sRGB",
                "attribute": "strand_tint", "factor": [0.25, 0.5, 0.75]
            })
        );
        for answer in answers.as_array().unwrap() {
            assert!(
                !answer
                    .as_object()
                    .unwrap()
                    .keys()
                    .any(|key| key.starts_with("bound_color_"))
            );
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires pinned Slang"]
    fn asks_where_bundled_view_luts_come_from() -> Result<()> {
        let answers = ask(
            json!({
                "version": 2,
                "composition": {"view": "filmic"},
                "nodes": [{"name": "group", "composition": {"space": "2d", "view": "agx"}}],
                "materials": {
                    "filmic": {"program": "blender/filmic"},
                    "agx": {"program": "std/agx"}
                }
            }),
            json!([
                {"material": "filmic", "read": "inputs"},
                {"material": "agx", "read": "inputs"}
            ]),
        )?;
        assert_eq!(
            answers[0]["lut"],
            json!({
                "source": "library", "program": "blender/filmic", "file": "libraries/blender/filmic.exr"
            })
        );
        assert_eq!(answers[1]["lut"]["source"], "library");
        assert_eq!(
            answers[1]["destination_lut"]["depends_on"],
            json!([
                "output.display",
                "output.peak_luminance",
                "output.reference_white"
            ])
        );
        Ok(())
    }

    #[test]
    fn asks_for_keyed_openpbr_inputs_at_a_list_of_times() -> Result<()> {
        let answers = ask(
            json!({
                "version": 2,
                "nodes": [{"name": "anchor"}],
                "materials": {"bread": {}},
                "animation": [{"tracks": [
                    {"path": ["materials", "bread", "inputs", "base_color"],
                     "keys": [[0, [1, 0, 0]], [2, [0, 0, 1]]]}
                ]}]
            }),
            json!([
                {"material": "bread", "read": "inputs", "at": [2, 1, 0]},
                {"node": "anchor", "read": "transform"},
                {"material": "bread", "read": "inputs"}
            ]),
        )?;
        assert_eq!(answers[0][0]["base_color"], json!([0., 0., 1.]));
        assert_eq!(answers[0][1]["base_color"], json!([0.5, 0., 0.5]));
        assert_eq!(answers[0][2]["base_color"], json!([1., 0., 0.]));
        assert_eq!(answers[1].as_array().unwrap().len(), 16);
        assert_eq!(answers[2], answers[0][2]);
        assert_eq!(answers[2]["base_weight"], json!(1.));
        assert_eq!(
            answers[2]["geometry_normal"]["evaluation"],
            "per_shading_point"
        );
        Ok(())
    }

    #[test]
    fn keeps_folded_track_endpoints_when_sampling_a_loop() -> Result<()> {
        let answers = ask(
            json!({
                "version": 2, "nodes": [],
                "materials": {"fixed": {}, "moving": {}},
                "animation": [{"loop": true, "tracks": [
                    {"path": ["materials", "fixed", "inputs", "base_weight"], "keys": [[0, 0.25], [4, 0.25]]},
                    {"path": ["materials", "moving", "inputs", "base_weight"], "keys": [[0, 0], [2, 1]]}
                ]}]
            }),
            json!([
                {"material": "fixed", "read": "inputs", "at": 3},
                {"material": "moving", "read": "inputs", "at": [5, 3, 4]}
            ]),
        )?;
        assert_eq!(answers[0]["base_weight"], json!(0.25));
        assert_eq!(answers[1][0]["base_weight"], json!(0.5));
        assert_eq!(answers[1][1]["base_weight"], json!(1.));
        assert_eq!(answers[1][2]["base_weight"], json!(0.));
        Ok(())
    }

    #[test]
    fn asks_for_image_bindings_without_opening_the_image() -> Result<()> {
        let answers = ask(
            json!({
                "version": 2, "nodes": [],
                "images": {"crumb": {"file": "absent.png", "color_space": "Non-Color"}},
                "materials": {"bread": {"inputs": {
                    "specular_roughness": {"image": "crumb", "channel": "g", "factor": 0.5},
                    "base_color": {"image": "crumb"}
                }}}
            }),
            json!([{"material": "bread", "read": "inputs"}]),
        )?;
        assert_eq!(
            answers[0]["specular_roughness"],
            json!({
                "image": "crumb", "channel": "g", "color_space": "Non-Color", "factor": 0.5
            })
        );
        assert_eq!(
            answers[0]["base_color"],
            json!({
                "image": "crumb", "channel": "rgb", "color_space": "Non-Color"
            })
        );
        Ok(())
    }

    #[test]
    fn asks_for_unknown_material_with_a_suggestion() -> Result<()> {
        let error = ask(
            json!({"version": 2, "nodes": [], "materials": {"bread_crumb": {}}}),
            json!([{"material": "bread_crmb", "read": "inputs"}]),
        )
        .unwrap_err();
        assert!(
            format!("{error:#}")
                .contains(r#"unknown material "bread_crmb"; did you mean "bread_crumb"?"#)
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires pinned Slang"]
    fn asks_for_per_material_program_inputs_and_resources() -> Result<()> {
        let answers = ask(
            json!({
                "version": 2, "nodes": [],
                "programs": {"bread": {"source": r#"
                    import vork;
                    struct Inputs { float3 tint; float glaze=.25; Image plate; };
                    Closure surface(ShadingContext ctx, Inputs i) {
                        return unlit(i.tint * i.glaze + sample(i.plate, ctx.TEXCOORD_0, ctx).rgb
                            * crumbs_load(0), 1.);
                    }
                "#}},
                "images": {"crumb": {"file": "absent.png", "color_space": "sRGB"}},
                "buffers": {"colors": {"type": "f32", "data": [1]}},
                "materials": {
                    "pale": {"program": "bread", "inputs": {
                        "tint": [1, 0, 0], "plate": {"image": "crumb"}, "crumbs": {"buffer": "colors"}
                    }},
                    "toast": {"program": "bread", "inputs": {
                        "tint": [0, 0, 1], "crumbs": {"buffer": "colors"}
                    }}
                },
                "animation": [{"weight": 0.5, "tracks": [
                    {"path": ["materials", "toast", "inputs", "tint"],
                     "keys": [[0, [0, 0, 1]], [2, [0, 1, 0]]]}
                ]}]
            }),
            json!([
                {"material": "pale", "read": "inputs"},
                {"material": "toast", "read": "inputs", "at": 1}
            ]),
        )?;
        assert_eq!(answers[0]["tint"], json!([1., 0., 0.]));
        assert_eq!(answers[1]["tint"], json!([0., 0.25, 0.75]));
        assert_eq!(answers[1]["glaze"], json!(0.25));
        assert_eq!(answers[0]["crumbs"], json!({"buffer": "colors"}));
        assert_eq!(
            answers[0]["plate"],
            json!({"image": "crumb", "channel": null, "color_space": "sRGB"})
        );
        Ok(())
    }
}
