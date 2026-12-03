use super::*;

#[test]
#[ignore = "requires supported GPU and pinned Slang; set VORK_GPU_TESTS=1"]
fn raster_thickness_follows_reachable_subsurface_slots() -> Result<()> {
    use serde_json::json;
    use vork_scene::v2::SubsurfaceMethod;

    let full = crate::test_renderer()?;
    let raster = Renderer::providing(None, DeviceNeeds::default())?;
    assert!(!raster.device.features().contains(wgpu::Features::EXPERIMENTAL_RAY_QUERY));
    let root = tempfile::tempdir()?;
    let positions = [-1f32, -1., -3., 1., -1., -3., 0., 1., -3.];
    std::fs::write(root.path().join("mesh.bin"), bytemuck::cast_slice(&positions))?;
    let mut gltf = json!({
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}], "nodes":[{"mesh":0}],
        "buffers":[{"uri":"mesh.bin","byteLength":36}], "bufferViews":[{"buffer":0,"byteLength":36}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[-1,-1,-3],"max":[1,1,-3]}],
        "materials":[{},{}], "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}]
    });
    let mut scene = json!({
        "version":2, "render":{"resolution":[8,8],"settings":{
            "integrator":"raster","samples":1,"reflections":"environment","fast_gi":null,"denoiser":null
        }},
        "buffers":{"p":{"type":"vec3","data":[[-1,-1,-3],[1,-1,-3],[0,1,-3]]}},
        "geometry":{"triangle":{"attributes":{"POSITION":"p"}}},
        "materials":{"plain":{},"scatter":{"inputs":{
            "subsurface_weight":1,"subsurface_radius":1,"subsurface_radius_scale":[1,1,1]
        }}},
        "nodes":[{"type":"camera"},{"type":"mesh","geometry":"triangle","materials":["plain","scatter"]}]
    });

    for imported in [false, true] {
        if imported {
            scene["nodes"][1] = json!({"type":"asset","file":"mesh.gltf","materials":{"#0":"plain","#1":"scatter"}});
        }
        for programmed in [false, true] {
            if programmed {
                scene["materials"]["scatter"] = json!({"program":{"source":r#"
                    import vork;
                    struct Inputs {};
                    Closure surface(ShadingContext ctx, Inputs inputs) {
                        Closure c = {};
                        c.subsurface_weight = 1.;
                        c.subsurface_color = float3(1.);
                        c.subsurface_radius = 1.;
                        c.subsurface_radius_scale = float3(1.);
                        return c;
                    }
                "#}});
            }
            for selected in [false, true] {
                if imported {
                    gltf["meshes"][0]["primitives"][0]["material"] = usize::from(selected).into();
                    std::fs::write(root.path().join("mesh.gltf"), serde_json::to_vec(&gltf)?)?;
                } else {
                    scene["geometry"]["triangle"]["material_ranges"] = if selected {
                        json!([{"start":0,"count":3,"material_index":1}])
                    } else {
                        json!([])
                    };
                }
                let input = vork_scene::v2::from_test_value(scene.clone())?;
                // Asset installation also reserves possible imported light connections.
                let rayless = !selected && !imported;
                let renderer = if rayless { &raster } else { &full };
                let installed = renderer.install(input, root.path())?;
                assert_eq!(
                    installed.render.settings.integrator.subsurface_method(),
                    selected.then_some(SubsurfaceMethod::Thickness),
                    "imported={imported}, programmed={programmed}, selected={selected}"
                );
                if rayless {
                    assert!(installed.rays.is_none());
                }
            }
        }
        scene["materials"]["scatter"] = json!({"inputs":{
            "subsurface_weight":1,"subsurface_radius":1,"subsurface_radius_scale":[1,1,1]
        }});
    }
    Ok(())
}
