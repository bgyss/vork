use super::*;
use serde_json::{Value, json};
use std::ops::RangeInclusive;

/// The destination and stage fields of the public picture timing receipt.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct PictureTiming {
    version: u32,
    pub(crate) output: Vec<PathBuf>,
    sidecars: Vec<PathBuf>,
    stages: serde_json::Map<String, Value>,
}

impl PictureTiming {
    pub(crate) fn new(out: &[PathBuf], stages: serde_json::Map<String, Value>) -> Self {
        Self { version: 4, output: out.to_vec(), sidecars: Vec::new(), stages }
    }
}

/// Files and summaries staged for a picture run. Metadata is published only after timings.
#[derive(Default)]
pub(crate) struct Publication {
    pub(super) sidecars: Vec<PathBuf>,
    exposures: Vec<Value>,
    metadata: Vec<(PathBuf, Vec<u8>)>,
}

impl Publication {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn report_header(renderer: &Renderer, before: &std::collections::BTreeMap<String, f64>,
        wall: Instant, end: Instant, totals: crate::timing::StageTotals, reused: bool,
        frames: usize, first: usize, at: Option<f32>, size: [u32; 2], out: &[PathBuf], fields: Value) -> Result<Value> {
        let creation: Vec<_> = renderer.pipeline_timings().into_iter().filter_map(|(name, ms)| {
            let delta = ms - before.get(&name).copied().unwrap_or(0.);
            (delta > 0.).then_some((name, delta))
        }).collect();
        let cache = renderer.pipeline_cache_admission();
        let mut report = json!({
            "device": renderer.adapter_info.name, "backend": format!("{:?}", renderer.adapter_info.backend),
            "pipeline_cache_supported": renderer.pipeline_cache_supported(), "pipeline_cache_status": cache.as_str(),
            "pipeline_cache_input_bytes": cache.input_bytes(), "pipeline_cache_rejection": cache.rejection(),
            "pipeline_creation_ms": creation, "frames": frames, "frame_start": at.is_none().then_some(first),
            "still_time": at, "resolution": size, "device_reused": reused,
            "device_ms": if reused { 0. } else { renderer.startup.as_secs_f64() * 1000. },
            "first_frame_ms": totals.first_frame_ms, "ready_ms": totals.setup_ms,
            "loop_wall_ms": totals.frames_ms, "wall_ms": (end - wall).as_secs_f64() * 1000.,
        });
        let Value::Object(fields) = fields else { unreachable!("picture report fields") };
        report.as_object_mut().unwrap().extend(fields);
        let (stages, saves) = crate::timing::stages(&renderer.device, wall, end, totals);
        let Value::Object(stages) = stages else { unreachable!("picture timing stages") };
        let Value::Object(timing) = serde_json::to_value(PictureTiming::new(out, stages))?
            else { unreachable!("picture timing receipt") };
        report.as_object_mut().unwrap().extend(timing);
        report["pipeline_cache_saves"] = serde_json::to_value(saves)?;
        report["pipeline_cache_save_pending"] = renderer.compiler.save_pending().into();
        Ok(report)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn picture_meta(&mut self, path: &Path, chunk: Option<&RangeInclusive<u32>>,
        fps: vork_scene::Time, frames: Vec<Value>, warnings: &crate::warnings::Collector, settings: &Value,
        mut meta: Value, identity: Option<&export_identity::Identity>, target: crate::output_device::Target,
        png_depth: crate::PngDepth, viewed: bool, rows: &[(usize, crate::Exposure)]) -> Result<()> {
        meta["version"] = 3.into();
        meta["fps"] = serde_json::to_value(fps)?;
        meta["frames"] = Value::Array(frames);
        meta["warnings"] = serde_json::to_value(warnings.snapshot())?;
        meta["profile"] = settings["profile"].clone();
        meta["render_settings"] = settings.clone();
        if mp4_destination(path) && let Some(identity) = identity {
            export_identity::record(&mut meta, identity, path)?;
        }
        if viewed {
            meta["output_display"] = serde_json::to_value(target.display)?;
            if !video_destination(path) {
                meta["output_png_depth"] = if png_depth == crate::PngDepth::Sixteen { 16 } else { 8 }.into();
            }
        }
        if let Some(summary) = exposure_summary(rows) {
            self.exposures.push(json!({"output": path, "exposure": summary}));
            meta["exposure"] = summary;
        }
        let dest = crate::output_run::sidecar(path, "meta.json", chunk);
        if let Some(parent) = dest.parent() { std::fs::create_dir_all(parent)?; }
        self.metadata.push((dest.clone(), serde_json::value_to_vec_pretty(&meta)?));
        self.sidecars.push(dest);
        Ok(())
    }

    pub(crate) fn finish(self, report: &mut Value, interrupted: bool, warnings: &crate::warnings::Collector,
        out: &[PathBuf], chunk: Option<&RangeInclusive<u32>>, run: Option<&crate::output_run::OutputRun>) -> Result<()> {
        report["interrupted"] = interrupted.into();
        report["warnings"] = serde_json::to_value(warnings.snapshot())?;
        report["sidecars"] = serde_json::to_value(self.sidecars)?;
        report["exposure"] = self.exposures.into();
        if let Some(run) = run {
            write_picture_timings(run, out, chunk, report)?;
            run.complete(&self.metadata)?;
        }
        #[cfg(feature = "frame-profile")]
        crate::frame_profile::report(report);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn load(dir: &Path, name: &str) -> Result<Value> {
        Ok(serde_json::from_slice(&std::fs::read(dir.join(name))?)?)
    }

    fn keys(value: &Value, common: &str, extra: &str) {
        let expected: BTreeSet<_> = common.split_whitespace().chain(extra.split_whitespace()).collect();
        let actual: BTreeSet<_> = value.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(actual, expected);
    }

    #[test]
    #[ignore = "requires Vulkan or Metal, pinned Slang and a video encoder"]
    fn picture_sidecar_keys_and_mixed_still_selection() -> Result<()> {
        let common_meta = "schema output files kept version fps frames object_ids warnings profile render_settings exposure output_display output_png_depth";
        let common_timing = "version device backend pipeline_cache_supported pipeline_cache_status pipeline_cache_input_bytes
            pipeline_cache_rejection pipeline_creation_ms pipeline_cache_save_pending pipeline_cache_saves frames frame_start
            still_time resolution png_write video_write output encoder_finish_ms scene_parse_ms install_ms device_ms first_frame_ms
            ready_ms loop_wall_ms wall_ms encoder_backend samples stages render_settings device_reused install_reused interrupted warnings sidecars exposure";
        for canvas in [false, true] {
            let dir = tempfile::tempdir()?;
            let root = dir.path();
            let mut doc = if canvas {
                json!({"version":2,"composition":{"space":"2d"},"nodes":[{"type":"path","d":"M0 0H16V16H0Z","fill":"red"}]})
            } else {
                json!({"version":2,"nodes":[{"type":"camera","name":"cam","translation":[0,0,4]},
                    {"type":"mesh","geometry":{"std":"sphere","radius":1}}]})
            };
            doc["render"] = json!({"resolution":[32,24],"fps":4,"duration":1,"background":[0.3,0.2,0.1]});
            if canvas { doc["render"]["background"] = json!("#503020"); }
            let dest = root.join("still.png");
            let mut shot = Shot {
                scene: root.join("scene.json"), document: Some(serde_json::to_vec(&doc)?),
                out: vec![dest.clone().into()], at: Some("0.5".parse()?),
                outputs: vec![Output::Color], profile: Some(vork_scene::Profile::load("std/previs")?),
                ..Default::default()
            };
            if !canvas { shot.out.push(root.join("clip.mp4").into()); }
            let _render = shot.render()?;
            assert_eq!(image::image_dimensions(dest)?, (32,24));
            let meta = load(root, "still.png.meta.json")?;
            keys(&meta, common_meta, if canvas { "canvas" } else { "_internal denoiser" });
            let timing = load(root, "still.png.timings.json")?;
            keys(&timing, common_timing, if canvas { "canvas exr_write" } else {
                "renderer_pixel_readback encoder_pixel_readback encoder_open_ms encoder_prepare_ms encoder_attach_ms pipeline_ms
                 environment_install_ms material_bind_ms asset_decode_ms texture_upload_ms texture_cache_hits device_stages_ms
                 geometry_vertex_bytes frames_in_flight transient_bytes gpu_timing_readback png_workers simulation_ms take_load_ms
                 shader_creation install_stages_ms frame_redos frame_redo_ms deferred_variants invalid_pixel_count"
            });
            let rows = meta["frames"].as_array().unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["index"], 2);
            assert_eq!(rows[0]["time"], 0.5);
            if !canvas {
                assert_eq!(rows[0]["camera"], "cam");
                let camera = load(root, "clip.mp4.camera.json")?;
                assert_eq!(camera["frame_start"], 0);
                assert_eq!(camera["frames"].as_array().unwrap().len(), 4);
            }
        }
        Ok(())
    }
}
