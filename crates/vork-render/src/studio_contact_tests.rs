use super::*;

#[test]
#[ignore = "requires supported GPU and pinned Slang; set VORK_GPU_TESTS=1"]
fn studio_contact_shadows_cover_partial_msaa_receivers() -> Result<()> {
    use serde_json::json;

    let renderer = crate::test_renderer()?;
    let readback = ReadbackOutputs {
        float: FloatOutputs {
            color: true,
            ..FloatOutputs::NONE
        },
        ..ReadbackOutputs::default()
    };
    let render = |fused: bool, strength: f32| -> Result<FrameOutput> {
        // At column 32 the receiver covers the right half of each pixel.
        // The nearer rectangle lies in the path of the camera-relative key
        // and covers only the right half of column 40. Sample zero misses
        // both silhouettes at Vulkan's standard 4x sample locations.
        let mut scene: Scene = vork_scene::v2::from_test_value(json!({
            "version": 2,
            "render": {"resolution": [64,64], "settings": {
                "integrator": "raster", "samples": 4, "fast_gi": null,
                "reflections": "environment"
            }},
            "nodes": [
                {"name":"camera","type":"camera","translation":[0,0,5],
                 "material":{"program":"std/camera","inputs":{
                     "projection":"ortho","ortho_scale":4,"clip_start":1,"clip_end":10
                 }}},
                {"name":"receiver","type":"mesh","geometry":"receiver","pass_index":11},
                {"name":"blocker","type":"mesh","geometry":"blocker","pass_index":12}
            ],
            "geometry": {
                "receiver":{"attributes":{"POSITION":"receiver"},"indices":"triangles"},
                "blocker":{"attributes":{"POSITION":"blocker"},"indices":"triangles"}
            },
            "buffers": {
                "triangles":{"type":"u32","data":[0,1,2,0,2,3]},
                "receiver":{"type":"vec3","data":[[0.03125,-1,0],[1.5,-1,0],[1.5,1,0],[0.03125,1,0]]},
                "blocker":{"type":"vec3","data":[[0.53125,-1,0.65],[0.5625,-1,0.65],[0.5625,1,0.65],[0.53125,1,0.65]]}
            }
        }))?;
        scene.render.settings.object_grey = true;
        scene.render.settings.clay_albedo = 0.5;
        scene.render.settings.base_color_emission = true;
        scene.render.settings.studio_clay = Some(vork_scene::v2::profile::StudioRig {
            key_direction: [1., 0., 0.6],
            fill_direction: [0., 0., 1.],
            key_weight: 0.,
            fill_weight: 0.,
            ambient: 1.,
            background: [0.; 3],
            contact_radius: 0.45,
            contact_strength: strength,
        });
        let mut installed = renderer.install_with_options(
            scene,
            std::path::Path::new("."),
            InstallOptions {
                variants: VariantCompile::Inline,
                test_msaa4: true,
                readback,
                ..Default::default()
            },
        )?;
        assert_eq!(installed.pipelines.raster_samples, 4);
        if !fused {
            installed.plan.effects.force_standalone_controls = true;
            installed
                .pipelines
                .ensure_effects(&renderer, installed.plan.effects)?;
            let views = std::mem::take(&mut installed.graph.views);
            installed.graph = crate::graph::Graph::new(&installed.plan, true)?;
            installed.graph.views = views;
            installed.transients =
                crate::graph::Transients::new(&installed.graph, &renderer.residency);
        }
        let mut slot = installed.create_frame_slot(&renderer, crate::ReadbackPrecision::Float)?;
        assert_eq!(
            slot.view
                .steps
                .iter()
                .any(|s| s.pass == crate::graph::Pass::Controls),
            !fused
        );
        slot.submit_outputs(&installed, &renderer, 0., readback)?;
        slot.collect(&renderer)
    };
    let unshadowed = render(false, 0.)?;
    let standalone = render(false, 1.)?;
    let fused = render(true, 1.)?;
    let pixel = 32 * 64 + 32;
    let red = |frame: &FrameOutput, pixel: usize| frame.linear_rgba.as_ref().unwrap()[pixel][0];
    let reference = red(&unshadowed, pixel);
    assert!(
        reference > 0. && reference < red(&unshadowed, pixel + 1),
        "receiver is not partly covered"
    );
    let expected = red(&standalone, pixel);
    let actual = red(&fused, pixel);
    assert!(
        expected < reference - 0.01,
        "standalone did not shadow the edge: {expected} vs {reference}"
    );
    println!("4x silhouette red: fused {actual}, standalone {expected}, unshadowed {reference}");
    assert!(
        (actual - expected).abs() < 0.001,
        "fused {actual}, standalone {expected}, unshadowed {reference}"
    );
    crate::test_linear::assert_linear_eq(
        fused.linear_rgba.as_ref().unwrap(),
        standalone.linear_rgba.as_ref().unwrap(),
    );
    Ok(())
}
