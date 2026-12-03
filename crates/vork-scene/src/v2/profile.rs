//! Render profiles: named, versioned data files of settings-tier values.
//!
//! A profile never holds scene content. The render call picks one (default
//! `std/final`) and may add explicit values; precedence is built-in defaults <
//! profile < explicit values. Provider admission follows scene effects.
use super::*;

/// The default profile when a render call names none.
pub const DEFAULT_PROFILE: &str = "std/final";

/// User intent. Technique controls belong to the renderer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[schemars(rename = "Settings")]
pub struct RenderSettings {
    /// Deterministic sampling seed, independent of the selected technique.
    #[schemars(extend("x-source" = "vork", "x-help-path" = "settings.seed", "x-help" = "u32; deterministic sampling seed"))]
    pub seed: u32,
    /// Override the profile sample budget; more samples means cleaner and slower.
    #[schemars(range(min = MIN_RENDER_SAMPLES, max = MAX_RENDER_SAMPLES), extend("x-source" = "vork", "x-help-path" = "settings.samples", "x-help" = format!("u32; {MIN_RENDER_SAMPLES}..{MAX_RENDER_SAMPLES}; more samples means cleaner and slower")))]
    #[serde(deserialize_with = "deserialize_samples", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "u32")]
    pub samples: Option<std::num::NonZeroU32>,
    /// Enable optional scene-linear OIDN. Off retains profile-owned reconstruction.
    #[schemars(extend("x-source" = "vork", "x-help-path" = "settings.denoise", "x-help" = "bool; optional OIDN on/off; off retains profile reconstruction"))]
    pub denoise: bool,
}

fn deserialize_samples<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<std::num::NonZeroU32>, D::Error> {
    let samples = std::num::NonZeroU32::deserialize(d)?;
    if !(MIN_RENDER_SAMPLES..=MAX_RENDER_SAMPLES).contains(&samples.get()) {
        return Err(serde::de::Error::custom(format_args!("samples must be an integer in {MIN_RENDER_SAMPLES}..={MAX_RENDER_SAMPLES}")));
    }
    Ok(Some(samples))
}

/// Camera-relative diffuse lighting and finite screen-space contact shadows.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StudioRig {
    pub key_direction: [f32; 3],
    pub fill_direction: [f32; 3],
    pub key_weight: f32,
    pub fill_weight: f32,
    pub ambient: f32,
    pub background: [f32; 3],
    /// Reach as a fraction of the vertical field at the receiver.
    pub contact_radius: f32,
    pub contact_strength: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClayLighting {
    #[default]
    Scene,
    Studio(StudioRig),
}

/// Neutral diffuse surface look for raster transport.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Clay {
    pub albedo: f32,
    pub lighting: ClayLighting,
}

/// Optional raster technique overrides selected by the profile.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct RasterPicks {
    pub filtering: Option<RasterFiltering>,
    #[schemars(range(min = MIN_RENDER_SAMPLES, max = MAX_RENDER_SAMPLES))]
    pub fallback_samples: Option<u32>,
    pub diffuse_gi: Option<FastGiMethod>,
    pub reflections: Option<Reflections>,
    pub refraction: Option<Refraction>,
    pub shadows: Option<ShadowMethod>,
    /// Sample the shot camera at the nominal time through a pinhole.
    pub pinhole_instant: bool,
    pub base_color_emission: bool,
    pub max_direct_lights: Option<u32>,
    pub emissive_ray_lighting: Option<bool>,
    pub scalar_coverage_only: Option<bool>,
}

/// Named execution policy for a profile file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(inline)]
pub enum ProfileStrategy {
    #[serde(rename = "std/previs")]
    Previs,
    #[serde(rename = "std/final")]
    Final,
    #[serde(rename = "std/path")]
    Path,
}


#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PathPicks {
    #[serde(flatten)]
    pub quality: PathQuality,
    pub subsurface: SubsurfaceMethod,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PathQuality {
    pub bounces: PathBounces,
    pub sample_clamp: SampleClamp,
    pub caustics: Caustics,
    pub adaptive: AdaptiveSampling,
    #[serde(deserialize_with = "super::numeric")]
    #[schemars(range(min = 0.0))]
    pub light_sampling_threshold: f32,
    /// Widen unresolved glossy highlights at the first camera hit to reduce animation shimmer. Preserve straight-through transmission on smooth thin glass.
    pub specular_antialiasing: bool,
    pub animated_seed: bool,
    pub film_filter: PathFilmFilter,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PathBounces {
    #[schemars(range(max = 255))]
    pub total: u32,
    #[schemars(range(max = 255))]
    pub diffuse: u32,
    #[schemars(range(max = 255))]
    pub glossy: u32,
    #[schemars(range(max = 255))]
    pub transmission: u32,
    #[schemars(range(max = 255))]
    pub volume: u32,
    #[schemars(range(max = 255))]
    pub transparent: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SampleClamp {
    #[serde(deserialize_with = "super::numeric")]
    #[schemars(range(min = 0.0))]
    pub direct: f32,
    #[serde(deserialize_with = "super::numeric")]
    #[schemars(range(min = 0.0))]
    pub indirect: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Caustics {
    pub reflective: bool,
    pub refractive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AdaptiveSampling {
    pub enabled: bool,
    #[serde(deserialize_with = "super::numeric")]
    #[schemars(range(min = 0.0))]
    pub noise_threshold: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PathFilmFilter {
    pub method: PathFilmMethod,
    #[serde(deserialize_with = "super::numeric")]
    #[schemars(extend("exclusiveMinimum" = 0))]
    pub width: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PathFilmMethod { BlackmanHarris }

pub(crate) fn bundled_path() -> &'static (PathPicks, u32) {
    static DEFAULT: std::sync::OnceLock<(PathPicks, u32)> = std::sync::OnceLock::new();
    DEFAULT.get_or_init(|| {
        let file: ProfileFile = serde_json::from_str(crate::libraries::profile("std/path").unwrap()).expect("bundled path profile");
        let intent = RenderSettings::deserialize(serde_json::Value::Object(file.settings)).expect("bundled path settings");
        (file.path.expect("bundled path recipe"), intent.samples.expect("bundled path samples").get())
    })
}

/// Filter used when a fast denoiser is admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RasterFiltering {
    /// Gather lighting on eligible views, using whole-image OIDN on other views.
    SpatialGather,
    /// Apply whole-image OIDN, with film reconstruction when OIDN is unavailable.
    WholeImageOidn,
}

/// Profile file contents.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileFile {
    /// The profile's own revision, recorded in output metadata.
    #[schemars(extend("x-source" = "vork render profile", "x-help-path" = "profile.version", "x-help" = "u32"))]
    pub version: u32,
    #[serde(default)]
    #[schemars(extend("x-source" = "vork render profile", "x-help-path" = "profile.description", "x-help" = "string"))]
    pub description: String,
    /// Execution strategy. Choose std/previs, std/final or std/path.
    #[schemars(extend("x-source" = "vork", "x-help-path" = "profile.base", "x-help" = "std/previs|std/final|std/path"))]
    pub base: ProfileStrategy,
    pub raster: Option<RasterPicks>,
    pub path: Option<PathPicks>,
    pub clay: Option<Clay>,
    /// Sampling seed, sample budget and denoising intent.
    #[serde(default)]
    #[schemars(with = "RenderSettings")]
    #[schemars(extend("x-source" = "vork render profile", "x-help-path" = "profile.settings", "x-help" = "Settings; seed, samples and denoise only"))]
    pub settings: serde_json::Map<String, serde_json::Value>,
}

/// A loaded profile: its name (library `lib/name` or the file path given) and data.
#[derive(Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub raster: Option<RasterPicks>,
    pub path: Option<PathPicks>,
    pub clay: Option<Clay>,
    pub version: u32,
    pub description: String,
    pub settings: serde_json::Map<String, serde_json::Value>,
    pub base: ProfileStrategy,
    authored_samples: bool,
}

fn bundled_recipe(name: &str, embedded: &str) -> Result<serde_json::Value> {
    let module = name.strip_prefix("std/").expect("registered std profile");
    let path = std::env::current_exe()?.with_file_name("libraries").join("std/profiles").join(format!("{module}.json"));
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => embedded.as_bytes().to_vec(),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let label = || format!("bundled profile {name} ({})", path.display());
    let recipe: serde_json::Value = serde_json::from_slice(diagnostics::without_bom(&bytes))
        .with_context(label)?;
    ensure!(recipe["base"].as_str() == Some(name), "{}: base must be {name}", label());
    if name == "std/final" {
        ensure!(recipe["settings"]["samples"].is_u64(), "{}: settings.samples must supply a sample budget", label());
        ensure!(recipe["raster"].is_object(), "{}: raster recipe is required", label());
    }
    Ok(recipe)
}

fn overlay(base: &mut serde_json::Value, patch: serde_json::Value) {
    match (base, patch) {
        (serde_json::Value::Object(base), serde_json::Value::Object(patch)) => {
            for (key, value) in patch { overlay(base.entry(key).or_insert(serde_json::Value::Null), value); }
        }
        (base, value) => *base = value,
    }
}

impl Profile {
    /// A bundled library profile (`std/final`) or a local file path.
    pub fn load(spec: &str) -> Result<Self> {
        let canonical = crate::libraries::profile_name(spec);
        if canonical != spec {
            static NOTICE: std::sync::Once = std::sync::Once::new();
            NOTICE.call_once(|| eprintln!("std/draft now means std/final"));
        }
        if let Some(text) = crate::libraries::profile(canonical) {
            let recipe = bundled_recipe(canonical, text)?;
            return Self::resolved(canonical, &serde_json::to_vec(&recipe)?, false);
        }
        let path = Path::new(spec);
        if path.extension().is_some_and(|e| e == "json") || path.exists() {
            let bytes = std::fs::read(path).map_err(|error| anyhow::anyhow!("profile {spec}: {error}"))?;
            return Self::parse(spec, &bytes);
        }
        anyhow::bail!("{} (vork help profiles)", diagnostics::unknown("profile", spec, crate::libraries::profile_names()))
    }
    pub fn parse(name: &str, bytes: &[u8]) -> Result<Self> {
        let mut patch: serde_json::Value = serde_json::from_slice(diagnostics::without_bom(bytes))
            .with_context(|| format!("profile {name}"))?;
        let authored_samples = patch["settings"].get("samples").is_some();
        let Some(base) = patch["base"].as_str().filter(|s| *s != "std/draft")
            .and_then(|s| crate::libraries::profile(s).map(|text| (s, text))) else {
            return Self::resolved(name, bytes, authored_samples);
        };
        let mut recipe = bundled_recipe(base.0, base.1)?;
        // Final can opt into clay. Start a newly requested block with std's clay recipe.
        if base.0 == "std/final" && patch["clay"].is_object() && recipe["clay"].is_null() {
            let previs = bundled_recipe("std/previs", crate::libraries::profile("std/previs").unwrap())?;
            recipe["clay"] = previs["clay"].clone();
        }
        // A null Final raster block, like an omitted block, uses Final's raster recipe.
        if base.0 == "std/final" && patch["raster"].is_null() {
            patch.as_object_mut().unwrap().remove("raster");
        }
        overlay(&mut recipe, patch);
        Self::resolved(name, &serde_json::to_vec(&recipe)?, authored_samples)
    }
    fn resolved(name: &str, bytes: &[u8], authored_samples: bool) -> Result<Self> {
        let file: ProfileFile = serde_json::from_slice(diagnostics::without_bom(bytes))
            .map_err(|error| anyhow::anyhow!("profile {name}: {}", diagnostics::profile_error(diagnostics::without_bom(bytes), error)))?;
        // Settings errors name the profile, before any scene is involved.
        RenderSettings::deserialize(serde_json::Value::Object(file.settings.clone()))
            .map_err(|error| anyhow::anyhow!("profile {name}: settings: {error}; choose std/previs, std/final or std/path (vork help profiles)"))?;
        ensure!(file.raster.is_none() || file.base != ProfileStrategy::Path, "profile {name}: raster picks require raster transport");
        ensure!(file.clay.is_none() || file.base != ProfileStrategy::Path, "profile {name}: clay requires raster transport");
        if let Some(samples) = file.raster.as_ref().and_then(|p| p.fallback_samples) {
            ensure!((MIN_RENDER_SAMPLES..=MAX_RENDER_SAMPLES).contains(&samples), "profile {name}: fallback_samples must be in {MIN_RENDER_SAMPLES}..={MAX_RENDER_SAMPLES}");
        }
        if let Some(picks) = file.path {
            let p = picks.quality;
            ensure!(file.base == ProfileStrategy::Path, "profile {name}: path picks require path transport");
            let b = p.bounces;
            ensure!([b.total,b.diffuse,b.glossy,b.transmission,b.volume,b.transparent].into_iter().all(|v| v <= 255), "profile {name}: path bounce limits must be in 0..=255");
            ensure!([p.sample_clamp.direct,p.sample_clamp.indirect,p.light_sampling_threshold,p.adaptive.noise_threshold].into_iter().all(|v| v.is_finite() && v >= 0.), "profile {name}: path thresholds and clamps must be finite and nonnegative");
            ensure!(p.film_filter.width.is_finite() && p.film_filter.width > 0., "profile {name}: film radius must be positive and finite");
        }
        Ok(Self { path: file.path, clay: file.clay, raster: file.raster, name: name.into(), version: file.version, description: file.description, settings: file.settings, base: file.base, authored_samples })
    }
    #[doc(hidden)]
    pub fn delivery_defaults(&self) -> DeliveryDefaults {
        if self.base == ProfileStrategy::Previs {
            static PREVIS: std::sync::LazyLock<DeliveryDefaults> = std::sync::LazyLock::new(|| {
                serde_json::from_str(include_str!("../../../../libraries/std/delivery/previs.json"))
                    .expect("embedded previs delivery defaults")
            });
            *PREVIS
        } else {
            DeliveryDefaults::default()
        }
    }
    pub fn keeps_sample_budget_on_fallback(&self, overrides: &CallOverrides) -> bool {
        self.authored_samples || overrides.settings.contains_key("samples")
    }
    /// A call-level denoise request overrides the profile fallback.
    pub fn default_denoise_fallback(&self, settings: &Settings, overrides: &CallOverrides) -> Option<u32> {
        settings.fallback_samples.filter(|_| {
            !overrides.settings.contains_key("denoise") && settings.integrator.denoiser().is_some()
        })
    }
    /// Built-in defaults < this profile < explicit render-call values (top-level keys replace).
    pub fn resolve(&self, explicit: &serde_json::Map<String, serde_json::Value>) -> Result<Settings> {
        let mut merged = self.settings.clone();
        merged.extend(explicit.clone());
        let explicit_denoise = merged.get("denoise").and_then(serde_json::Value::as_bool);
        let intent = RenderSettings::deserialize(serde_json::Value::Object(merged))
            .map_err(|error| anyhow::anyhow!("profile {}: {error}; choose std/previs, std/final or std/path for quality", self.name))?;
        let mut settings = Settings::strategy_settings(self.base, intent);
        if let (Some(picks), Integrator::Path(path)) = (self.path, &mut settings.integrator) {
            path.quality = picks.quality;
            path.subsurface_method = picks.subsurface.transport();
        }
        if let Some(picks) = &self.raster {
            settings.apply_raster_picks(picks);
            settings.pinhole_instant = picks.pinhole_instant;
            settings.base_color_emission = picks.base_color_emission;
            settings.max_direct_lights = picks.max_direct_lights;
            if let Some(enabled) = picks.emissive_ray_lighting { settings.emissive_ray_lighting = enabled; }
            if let Some(enabled) = picks.scalar_coverage_only { settings.scalar_coverage_only = enabled; }
            if settings.base_color_emission {
                settings.integrator.raster_mut().unwrap().refraction = Refraction::Environment;
            }
        }
        if let Some(clay) = self.clay {
            ensure!((0.0..=1.0).contains(&clay.albedo), "clay.albedo must be between zero and one");
            settings.clay_albedo = clay.albedo;
            settings.object_grey = true;
            settings.base_color_emission = true;
            settings.integrator.raster_mut().unwrap().refraction = Refraction::Environment;
        }
        if let Some(ClayLighting::Studio(rig)) = self.clay.map(|clay| clay.lighting) {
            ensure!([rig.key_direction, rig.fill_direction].iter().all(|d| d.iter().map(|v| v*v).sum::<f32>() > 0.), "studio light directions must be nonzero");
            ensure!(rig.background.iter().all(|v| (0.0..=1.0).contains(v)) && rig.contact_radius >= 0. && (0.0..1.0).contains(&rig.contact_strength), "invalid studio background, contact radius or strength");
            ensure!(rig.ambient > 0. && rig.key_weight >= 0. && rig.fill_weight >= 0. && settings.clay_albedo > 0. && settings.clay_albedo * (rig.ambient + rig.key_weight + rig.fill_weight) <= 1., "studio clay radiance must be positive and within display range");
            settings.studio_clay = Some(rig);
            settings.max_direct_lights = Some(0);
        }
        settings.explicit_denoise = explicit_denoise;
        Ok(settings)
    }
}

/// Resolve the base strategy at the library boundary. Downstream
/// consumers receive the individual transport choices and budgets.
impl Settings {
    fn apply_raster_picks(&mut self, picks: &RasterPicks) {
        let raster = self.integrator.raster_mut().expect("validated raster transport");
        if let Some(method) = picks.diffuse_gi {
            raster.fast_gi = Some(FastGi { method });
            self.direct_only = false;
        }
        if let Some(method) = picks.reflections { raster.reflections = method; }
        if let Some(method) = picks.refraction { raster.refraction = method; }
        if let Some(method) = picks.shadows { raster.shadow_method = method; }
        if let Some(filter) = picks.filtering {
            self.filtering = filter;
            self.center_lighting = false;
        }
        self.fallback_samples = picks.fallback_samples.or(self.fallback_samples)
            .or_else(|| picks.filtering.map(|_| self.samples));
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_strategy(strategy: ProfileStrategy, mut intent: RenderSettings) -> Self {
        if strategy != ProfileStrategy::Final {
            return Self::strategy_settings(strategy, intent);
        }
        static FINAL: std::sync::LazyLock<(RenderSettings, RasterPicks)> = std::sync::LazyLock::new(|| {
            let file: ProfileFile = serde_json::from_str(crate::libraries::profile("std/final").unwrap())
                .expect("embedded final profile");
            let defaults = RenderSettings::deserialize(serde_json::Value::Object(file.settings))
                .expect("embedded final settings");
            (defaults, file.raster.expect("embedded final raster recipe"))
        });
        intent.samples = intent.samples.or(FINAL.0.samples);
        let mut settings = Self::strategy_settings(strategy, intent);
        settings.apply_raster_picks(&FINAL.1);
        settings
    }

    fn strategy_settings(strategy: ProfileStrategy, intent: RenderSettings) -> Self {
        let raster = |fast_gi, reflections| Integrator::Raster(RasterIntegrator {
            fast_gi, reflections, refraction: Refraction::Auto, shadow_method: ShadowMethod::Auto,
            probes: None, subsurface_method: None, denoiser: intent.denoise.then(Denoiser::default),
        });
        let mut settings = match strategy {
            ProfileStrategy::Final => Self {
                approximate_path_looks: true,
                approximate_field_boundaries: true,
                reconstruct: !intent.denoise,
                ..Self::with_integrator(raster(None, Reflections::Environment))
            },
            ProfileStrategy::Path => Self {
                samples: bundled_path().1,
                ..Self::with_integrator(Integrator::Path(PathIntegrator {
                    denoiser: intent.denoise.then(Denoiser::default), ..Default::default()
                }))
            },
            ProfileStrategy::Previs => Self {
                samples: constants::PREVIS_SAMPLES,
                approximate_field_boundaries: true,
                center_lighting: true,
                emissive_ray_lighting: true,
                scalar_coverage_only: true,
                approximate_path_looks: true,
                direct_only: true,
                ..Self::with_integrator(raster(None, Reflections::Environment))
            },
        };
        settings.explicit_denoise = Some(intent.denoise);
        settings.seed = intent.seed;
        if let Some(samples) = intent.samples { settings.samples = samples.get(); }
        settings
    }
}

/// The complete render-call field whitelist. Scene documents and tracks are
/// decoded without these values and are never rewritten by an override walker.
#[derive(Debug, Default)]
pub struct CallOverrides {
    pub settings: serde_json::Map<String, serde_json::Value>,
    pub resolution: Option<[u32;2]>,
    pub fps: Option<crate::Time>,
    pub camera: Option<String>,
}
/// Output fields omitted from the admitted scene document.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryOmissions {
    pub resolution: bool,
    pub fps: bool,
}

/// The bundled delivery budget used for fields the scene and call omit.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct DeliveryDefaults {
    pub resolution: Option<[u32; 2]>,
    pub fps: Option<crate::Time>,
}

impl DeliveryDefaults {
    pub fn resolve(self, call: &CallOverrides, omitted: DeliveryOmissions) -> Self {
        Self {
            resolution: call.resolution.or(self.resolution.filter(|_| omitted.resolution)),
            fps: call.fps.or(self.fps.filter(|_| omitted.fps)),
        }
    }
}

impl CallOverrides {
    pub const KEYS: &'static [&'static str] = &["resolution", "fps", "seed", "samples", "denoise", "camera"];
    pub fn parse(text:&str)->Result<(String,serde_json::Value)> {
        let (key,text)=text.split_once('=').context("expected KEY=VALUE")?;
        let value=if key == "camera" && !text.starts_with('"') {
            serde_json::Value::String(text.to_owned())
        } else if key=="resolution" && !text.starts_with('[') {
            let values=text.split(['x',',']).map(|v|v.trim().parse::<u32>()).collect::<std::result::Result<Vec<_>,_>>()?;
            serde_json::json!(values)
        } else {serde_json::from_str(text).with_context(||format!("--set {key}: expected a JSON value"))?};
        Self::resolve([(key.to_owned(),value.clone())])?;
        Ok((key.to_owned(),value))
    }
    pub fn resolve(values:impl IntoIterator<Item=(String,serde_json::Value)>)->Result<Self> {
        let mut result=Self::default();
        for (key,value) in values {
            match key.as_str() {
                "seed"=> {let _:u32=serde_json::from_value(value.clone()).context("--set seed: expected u32")?;result.settings.insert(key,value);}
                "samples"=> {
                    let expected = || format!("--set samples: expected integer in {MIN_RENDER_SAMPLES}..={MAX_RENDER_SAMPLES}");
                    let samples: u32 = serde_json::from_value(value.clone()).with_context(expected)?;
                    ensure!((MIN_RENDER_SAMPLES..=MAX_RENDER_SAMPLES).contains(&samples), "{}", expected());
                    result.settings.insert(key,value);
                }
                "denoise"=> {let _:bool=serde_json::from_value(value.clone()).context("--set denoise: expected bool")?;result.settings.insert(key,value);}
                "resolution"=> {
                    let size:[u32;2]=serde_json::from_value(value).context("--set resolution: expected [width,height] or WxH")?;
                    ensure!(size.iter().all(|v|*v>0),"--set resolution: dimensions must be positive");
                    result.resolution=Some(size);
                }
                "camera" => {
                    let name: String = serde_json::from_value(value).context("--set camera: expected a camera name")?;
                    result.camera = Some(name);
                }
                "fps"=> {
                    let fps:crate::Time=serde_json::from_value(value).context("--set fps: expected positive number or rational string")?;
                    ensure!(fps>crate::Time::ZERO && fps.as_f32().is_finite(),"--set fps: must be positive and finite");result.fps=Some(fps);
                }
                _=>anyhow::bail!("--set {key}: allowed fields: {}; scene fields belong in the scene; quality uses --profile std/previs, std/final or std/path", Self::KEYS.join(", ")),
            }
        }
        Ok(result)
    }
}

/// Internal test fixtures force providers without making them authoring settings.
#[cfg(any(test, feature = "test-support"))]
pub fn with_test_settings(scene: &str, settings: &str) -> serde_json::Result<serde_json::Value> {
    let mut scene: serde_json::Value = serde_json::from_str(scene)?;
    let settings: serde_json::Value = serde_json::from_str(settings)?;
    scene["render"]["settings"] = settings;
    Ok(scene)
}

/// Resolve internal overrides for diagnostics compiled only with test support.
#[cfg(any(test, feature = "test-support"))]
pub fn test_settings(base: &Settings, overrides: &serde_json::Map<String, serde_json::Value>) -> Result<Settings> {
    if overrides.is_empty() {
        return Ok(base.clone());
    }
    let mut value = if let Some(integrator) = overrides.get("integrator") {
        serde_json::to_value(Settings::with_integrator(serde_json::from_value(serde_json::json!({"integrator":integrator}))?))?
    } else { serde_json::to_value(base)? };
    value.as_object_mut().unwrap().extend(overrides.clone());
    let mut settings: Settings = serde_json::from_value(value)?;
    settings.fallback_samples = base.fallback_samples;
    // A provider override on the same integrator retains its profile's internal policy.
    if !overrides.contains_key("integrator") {
        settings.bounded_secondary_compilation = base.bounded_secondary_compilation;
        settings.approximate_field_boundaries = base.approximate_field_boundaries;
        settings.studio_clay = base.studio_clay;
        settings.clay_albedo = base.clay_albedo;
    }
    if !overrides.contains_key("denoiser") {settings.explicit_denoise=base.explicit_denoise;}
    Ok(settings)
}

/// Testing aid: write a scene document holding preset `render.settings` as the
/// repo's convention, a scene file plus its sibling `X.profile.json`; returns that profile.
#[cfg(any(test, feature = "test-support"))]
pub fn write_authored(path: &Path, scene: &serde_json::Value) -> Result<Option<Profile>> {
    let mut scene = scene.clone();
    let settings = scene.get_mut("render").and_then(|r| r.as_object_mut()).and_then(|r| r.remove("settings"));
    std::fs::write(path, serde_json::to_vec(&scene)?)?;
    let Some(settings) = settings else { return Ok(None) };
    let sibling = path.with_file_name(format!("{}.profile.json", path.file_stem().unwrap_or_default().to_string_lossy()));
    let forced = sibling.with_extension("test-settings.json");
    std::fs::write(forced, serde_json::to_vec(&settings)?)?;
    let strategy = if settings["integrator"] == "path" { ProfileStrategy::Path } else { ProfileStrategy::Final };
    let text = serde_json::to_vec(&serde_json::json!({"version": 1, "base":strategy, "settings": {"denoise":false}}))?;
    std::fs::write(&sibling, &text)?;
    Profile::parse(&sibling.to_string_lossy(), &text).map(Some)
}

/// Testing aid: replace a scene document's integrator settings, keeping its
/// sample budgets (as an integrator switch did before settings left the scene).
#[cfg(any(test, feature = "test-support"))]
pub fn replace_integrator(scene: &mut serde_json::Value, integrator: serde_json::Value) {
    let settings = &mut scene["render"]["settings"];
    let kept: serde_json::Map<_, _> = settings.as_object().into_iter().flatten()
        .filter(|(key, _)| matches!(key.as_str(), "seed" | "samples"))
        .map(|(key, value)| (key.clone(), value.clone())).collect();
    let mut replaced = integrator.as_object().cloned().unwrap_or_default();
    replaced.extend(kept);
    *settings = replaced.into();
}

impl Scene {
    /// The scene file's content: everything but the resolved render settings.
    pub fn content_json(&self) -> serde_json::Result<serde_json::Value> {
        let mut value = serde_json::to_value(self)?;
        value["render"].as_object_mut().map(|render| render.remove("settings"));
        Ok(value)
    }
    /// Apply resolved settings and check the scene's requirements against them.
    pub fn apply_settings(&mut self, settings: Settings, _profile: &str) -> Result<()> {
        self.render.settings = settings;
        self.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_sample_limits_match_schema_help_and_admission() {
        let schema = super::super::schema().to_value();
        let samples = &schema["$defs"]["Settings"]["properties"]["samples"];
        assert_eq!(samples["minimum"], MIN_RENDER_SAMPLES);
        assert_eq!(samples["maximum"], MAX_RENDER_SAMPLES);
        let help_range = format!("{MIN_RENDER_SAMPLES}..{MAX_RENDER_SAMPLES}");
        assert!(samples["x-help"].as_str().unwrap().contains(&help_range));
        assert!(include_str!("../../../../docs/help/profiles.md").contains(&help_range));
        assert_eq!(schema["x-max-json-depth"], MAX_JSON_DEPTH);
        assert_eq!(schema["x-supported-node-depth"], MAX_NODE_DEPTH);

        for (budget, accepted) in [
            (MIN_RENDER_SAMPLES - 1, false),
            (MIN_RENDER_SAMPLES, true),
            (MAX_RENDER_SAMPLES, true),
            (MAX_RENDER_SAMPLES + 1, false),
        ] {
            let value = serde_json::json!(budget);
            let profile = serde_json::json!({"version": 1, "base": "std/path", "settings": {"samples": value}});
            assert_eq!(Profile::parse("boundary", &serde_json::to_vec(&profile).unwrap()).is_ok(), accepted);
            assert_eq!(CallOverrides::parse(&format!("samples={budget}")).is_ok(), accepted);
            let mut scene = Scene::from_json(br#"{"version":2,"nodes":[{"type":"camera"}]}"#).unwrap();
            let mut settings = scene.render.settings.clone();
            settings.samples = budget;
            assert_eq!(scene.apply_settings(settings, "boundary").is_ok(), accepted);
        }
    }

    #[test]
    fn test_techniques_preserve_the_resolved_clay_look() {
        let mut base = Profile::load("std/previs").unwrap().resolve(&Default::default()).unwrap();
        base.clay_albedo = 0.37;
        assert_eq!(test_settings(&base, &Default::default()).unwrap(), base);
        let overrides = serde_json::from_value(serde_json::json!({"samples": 8})).unwrap();
        let actual = test_settings(&base, &overrides).unwrap();
        base.samples = 8;
        assert_eq!(actual, base);
    }

    #[test]
    fn delivery_overrides_belong_to_the_render_call() {
        let defaults = CallOverrides::resolve([]).unwrap();
        assert_eq!(defaults.resolution, None);
        assert_eq!(defaults.fps, None);
        let call = CallOverrides::resolve([
            ("resolution".into(), serde_json::json!([1080, 1920])),
            ("fps".into(), serde_json::json!(30)),
        ]).unwrap();
        assert_eq!(call.resolution, Some([1080, 1920]));
        assert_eq!(call.fps, Some(crate::Time::integer(30)));
    }

    #[test]
    fn clay_profile_describes_uniform_reflectance_in_the_schema() {
        let schema = serde_json::to_value(schemars::schema_for!(Clay)).unwrap();
        let description = schema["description"].as_str().unwrap();
        assert!(description.contains("Neutral diffuse surface look"));
    }

    #[test]
    fn numeric_levels_are_refused_with_their_replacements() {
        for (level, replacement) in [(0, "std/final"), (1, "std/final"), (2, "std/path"), (3, "std/previs")] {
            for mut document in [serde_json::json!({"version": 1}), serde_json::json!({"version":1, "base":"std/path"})] {
                document["level"] = level.into();
                let error = Profile::parse("custom.json", &serde_json::to_vec(&document).unwrap()).unwrap_err();
                let mut expected = format!(
                    r#"profile custom.json: replace profile.level = {level} with "base": "{replacement}""#
                );
                if level == 0 {
                    expected.push_str(". If settings.samples is absent, set it to 4 to keep the old budget");
                }
                assert_eq!(error.to_string(), expected);
            }
        }
        for document in [
            serde_json::json!({"version": 1, "level": 4}),
            serde_json::json!({"version": 1, "base": 2}),
            serde_json::json!({"version": 1, "base": "std/unknown"}),
            serde_json::json!({"version": 1}),
        ] {
            assert!(Profile::parse("custom.json", &serde_json::to_vec(&document).unwrap()).is_err());
        }
    }

    #[test]
    fn strategy_is_refused_as_a_profile_field() {
        for document in [
            br#"{"version":1,"strategy":"std/path"}"#.as_slice(),
            br#"{"version":1,"base":"std/path","strategy":"std/path"}"#.as_slice(),
        ] {
            let error = Profile::parse("custom.json", document).unwrap_err();
            assert!(error.to_string().contains(r#"profile: unknown field "strategy""#), "{error}");
        }
    }

    #[test]
    fn profile_files_refuse_retired_keys_and_aliases() {
        use serde_json::json;
        for (old, replacement, new) in [
            (json!({"base":"std/draft"}), "std/final", json!({"base":"std/final"})),
            (json!({"base":"std/previs","fps":24}), "render.fps", json!({"base":"std/previs"})),
            (json!({"base":"std/previs","resolution":[1280,720]}), "render.resolution", json!({"base":"std/previs"})),
            (json!({"base":"std/path","path":{"film_filter":{"radius_px":1}}}), "film_filter.width", json!({"base":"std/path","path":{"film_filter":{"width":1}}})),
            (json!({"base":"std/path","path":{"subsurface":null}}), "local", json!({"base":"std/path","path":{"subsurface":"local"}})),
            (json!({"base":"std/previs","clay":{"lighting":{"studio":{"floor":0.2}}}}), "studio.ambient", json!({"base":"std/previs","clay":{"lighting":{"studio":{"ambient":0.2}}}})),
        ] {
            let error = Profile::parse("custom.json", &serde_json::to_vec(&old).unwrap()).unwrap_err().to_string();
            assert!(error.contains(replacement) && error.ends_with("see vork help upgrade"), "{error}");
            Profile::parse("custom.json", &serde_json::to_vec(&new).unwrap()).unwrap();
        }
        let schema = super::super::schema().to_value();
        let names = schema["$defs"]["Profile"]["properties"]["base"]["enum"].as_array().unwrap();
        assert!(!names.contains(&"std/draft".into()));
    }

    #[test]
    fn named_bases_preserve_legacy_techniques_and_capture_policy() {
        // Levels 1, 2 and 3 selected final, path and previs. Draft (0) now uses final's policy.
        for (name, is_path, is_previs, budget, fallback) in [
            ("std/final", false, false, 8, Some(32)),
            ("std/path", true, false, 64, None),
            ("std/previs", false, true, 1, None),
        ] {
            let bytes = serde_json::to_vec(&serde_json::json!({
                "version": 7, "description": "custom", "base": name, "settings": {"seed": 11, "denoise": false}
            })).unwrap();
            let profile = Profile::parse("custom.json", &bytes).unwrap();
            let base = profile.resolve(&Default::default()).unwrap();
            assert_eq!(profile.version, 7);
            assert_eq!(profile.description, "custom");
            assert_eq!(base.samples, budget);
            assert_eq!(base.fallback_samples, fallback);
            assert_eq!(base.integrator.is_path(), is_path);
            assert_eq!(base.approximate_field_boundaries, !is_path);
            assert_eq!(base.reconstruct, !is_path && !is_previs);
            assert!(!base.bounded_secondary_compilation);
            assert_eq!(base.center_lighting, is_previs);
            assert!(!base.emissive_ray_lighting);
            assert!(!base.scalar_coverage_only);
            assert_eq!(base.approximate_path_looks, !is_path);
            assert_eq!(base.direct_only, is_previs);
            if let Some(raster) = base.integrator.raster() {
                assert_eq!(raster.fast_gi.as_ref().map(|gi| gi.method), (!is_previs).then_some(FastGiMethod::Auto));
                assert_eq!(raster.reflections, if is_previs { Reflections::Environment } else { Reflections::Auto });
                assert_eq!(raster.refraction, if is_previs { Refraction::Environment } else { Refraction::Auto });
                assert_eq!(raster.shadow_method, ShadowMethod::Auto);
                assert!(raster.probes.is_none());
            }
            assert_eq!(base.seed, 11);
            assert_eq!(base.explicit_denoise, Some(false));

            let call = CallOverrides::resolve([
                ("samples".into(), 17.into()), ("seed".into(), 29.into()), ("denoise".into(), true.into()),
            ]).unwrap();
            let settings = profile.resolve(&call.settings).unwrap();
            assert_eq!((settings.samples, settings.seed, settings.explicit_denoise), (17, 29, Some(true)));
            assert!(settings.integrator.denoiser().is_some());
            assert_eq!(profile.default_denoise_fallback(&base, &CallOverrides::default()), None);
            let mut scene = Scene::from_json(br#"{"version":2,"nodes":[{"type":"camera"}]}"#).unwrap();
            scene.apply_settings(settings.clone(), &profile.name).unwrap();
            let capture: Image = serde_json::from_value(serde_json::json!({"render":{"resolution":[16,16]}})).unwrap();
            assert_eq!(capture.resolved_render(&scene.render).unwrap().settings, settings);
            let mut fallback_settings = settings;
            fallback_settings.without_fast_denoiser(64, true);
            assert!(!fallback_settings.bounded_secondary_compilation);
            assert_eq!(fallback_settings.approximate_field_boundaries, !is_path);
            assert_eq!(fallback_settings.approximate_path_looks, !is_path);
        }
    }

    #[test]
    fn provider_overrides_retain_the_raster_profile_policy() {
        let forced = serde_json::json!({"fast_gi": null, "reflections": "environment"});
        for name in ["std/draft", "std/final"] {
            let base = Profile::load(name).unwrap().resolve(&Default::default()).unwrap();
            let settings = test_settings(&base, forced.as_object().unwrap()).unwrap();
            let raster = settings.integrator.raster().unwrap();
            assert!(raster.fast_gi.is_none());
            assert_eq!(raster.reflections, Reflections::Environment);
            assert_eq!(settings.bounded_secondary_compilation, base.bounded_secondary_compilation);
            assert_eq!(settings.approximate_field_boundaries, base.approximate_field_boundaries);
            assert_eq!(settings.samples, base.samples);
        }
    }

    #[test]
    fn overlays_inherit_the_entire_bundled_recipe() {
        for base in ["std/path", "std/final", "std/previs"] {
            let original = Profile::load(base).unwrap().resolve(&Default::default()).unwrap();
            let overlay = serde_json::json!({"base":base});
            let inherited = Profile::parse("local", &serde_json::to_vec(&overlay).unwrap()).unwrap();
            assert_eq!(original, inherited.resolve(&Default::default()).unwrap());
        }
    }

    #[test]
    fn profiles_record_explicit_denoise_intent() {
        for profile in ["std/previs", "std/draft", "std/final", "std/path"] {
            let profile=Profile::load(profile).unwrap();
            let default=profile.resolve(&Default::default()).unwrap();
            assert_eq!(default.explicit_denoise.unwrap_or(true), profile.name != "std/previs");
            for intent in [false,true] {
                let settings=profile.resolve(&serde_json::from_value(serde_json::json!({"denoise":intent})).unwrap()).unwrap();
                assert_eq!(settings.explicit_denoise,Some(intent));
            }
        }
        let profile=Profile::parse("custom.json",br#"{"version":1,"base":"std/final","settings":{"denoise":false}}"#).unwrap();
        assert_eq!(profile.resolve(&Default::default()).unwrap().explicit_denoise,Some(false));
    }

    #[test]
    fn previs_is_a_separate_look_with_inherited_capture_policy() {
        let profile = Profile::load("std/previs").unwrap();
        assert_eq!(profile.raster.as_ref().unwrap().max_direct_lights, None);
        let settings = profile.resolve(&Default::default()).unwrap();
        let raster=settings.integrator.raster().unwrap();
        assert!(settings.center_lighting && !settings.emissive_ray_lighting && !settings.scalar_coverage_only);
        assert!(settings.approximate_path_looks && settings.direct_only);
        assert!(raster.fast_gi.is_none() && raster.probes.is_none() && raster.denoiser.is_none());
        assert_eq!(raster.reflections, Reflections::Environment);
        assert_eq!(raster.refraction, Refraction::Environment);
        assert_eq!(settings.samples, 1);
        assert!(settings.object_grey && settings.pinhole_instant);
        assert!(settings.studio_clay.is_some());
        assert_eq!(settings.max_direct_lights, Some(0));
        let mut scene=Scene::from_json(br#"{"version":2,"nodes":[{"type":"camera"}]}"#).unwrap();
        scene.apply_settings(settings.clone(), "renamed-previs").unwrap();
        let capture:Image=serde_json::from_value(serde_json::json!({"render":{"resolution":[16,16]}})).unwrap();
        assert_eq!(capture.resolved_render(&scene.render).unwrap().settings, settings);
        let overrides=CallOverrides::resolve([("denoise".into(),serde_json::json!(true))]).unwrap();
        assert!(Profile::load("std/previs").unwrap().resolve(&overrides.settings).unwrap().integrator.denoiser().is_some());
    }

    #[test]
    fn final_oidn_default_and_reconstruction_opt_out_preserve_transport() {
        let profile=Profile::load(DEFAULT_PROFILE).unwrap();
        let default=profile.resolve(&Default::default()).unwrap();
        assert!(!default.reconstruct);
        assert!(default.integrator.denoiser().is_some());
        assert_eq!(default.samples, 8);
        let raw=profile.resolve(&serde_json::from_value(serde_json::json!({"denoise":false})).unwrap()).unwrap();
        assert!(raw.integrator.denoiser().is_none());
        assert!(raw.reconstruct);
        assert_eq!(raw.samples,default.samples);
        let clean=profile.resolve(&serde_json::from_value(serde_json::json!({"denoise":true})).unwrap()).unwrap();
        assert!(clean.integrator.denoiser().is_some());
        assert!(!clean.reconstruct);
        assert_eq!(clean.samples,default.samples);
        let mut scene=Scene::from_json(br#"{"version":2,"nodes":[{"type":"camera"}]}"#).unwrap();
        scene.apply_settings(default.clone(), "renamed-final").unwrap();
        let capture:Image=serde_json::from_value(serde_json::json!({"render":{"resolution":[16,16]}})).unwrap();
        assert_eq!(capture.resolved_render(&scene.render).unwrap().settings, default);
    }

    #[test]
    fn no_fast_denoiser_trades_oidn_for_samples_and_keeps_authored_budgets() {
        for name in ["std/draft", "std/final"] {
            let profile = Profile::load(name).unwrap();
            let mut settings = profile.resolve(&Default::default()).unwrap();
            settings.without_fast_denoiser(settings.fallback_samples.unwrap(), false);
            assert!(settings.integrator.denoiser().is_none() && settings.reconstruct);
            assert_eq!(settings.samples, 32);
            let call = CallOverrides::resolve([("samples".into(), serde_json::json!(5))]).unwrap();
            let mut settings = profile.resolve(&call.settings).unwrap();
            settings.without_fast_denoiser(settings.fallback_samples.unwrap(), true);
            assert!(settings.integrator.denoiser().is_none());
            assert_eq!(settings.samples, 5);
        }
    }

    #[test]
    fn path_recipe_resolves_the_original_transport_words() {
        let profile = Profile::load("std/path").unwrap();
        let settings = profile.resolve(&Default::default()).unwrap();
        let path = settings.integrator.path().unwrap();
        let q = path.quality;
        let b = q.bounces;
        assert_eq!([b.total,b.diffuse,b.glossy,b.transmission,b.volume,b.transparent], [12,4,4,12,12,8]);
        assert_eq!([q.sample_clamp.direct.to_bits(),q.sample_clamp.indirect.to_bits()], [0,0x41200000]);
        assert_eq!([q.adaptive.noise_threshold.to_bits(),q.light_sampling_threshold.to_bits()], [0x3c23d70a;2]);
        assert!(q.caustics.reflective && q.caustics.refractive && q.adaptive.enabled);
        assert!(q.specular_antialiasing);
        assert!(!q.animated_seed);
        assert_eq!(q.film_filter.width.to_bits(), 0x3fc00000);
        assert_eq!(path.subsurface_method, Some(SubsurfaceMethod::RandomWalk));
        let local = Profile::parse("local", br#"{"version":2,"base":"std/path","settings":{"denoise":true}}"#).unwrap();
        assert_eq!(settings, local.resolve(&Default::default()).unwrap());
    }

    #[test]
    fn invalid_path_budgets_are_refused_before_install() {
        let original: serde_json::Value = serde_json::from_str(crate::libraries::profile("std/path").unwrap()).unwrap();
        let mut missing = original.clone();
        missing["path"].as_object_mut().unwrap().remove("subsurface");
        assert!(Profile::parse("missing", &serde_json::to_vec(&missing).unwrap()).is_ok());
        missing["path"]["subsurface"] = serde_json::Value::Null;
        assert!(Profile::parse("null", &serde_json::to_vec(&missing).unwrap()).is_err());
        missing["path"]["subsurface"] = "local".into();
        let local = Profile::parse("local", &serde_json::to_vec(&missing).unwrap()).unwrap();
        assert_eq!(local.resolve(&Default::default()).unwrap().integrator.subsurface_method(), None);
        for (pointer, bad) in [("/base",serde_json::json!("std/final")),
            ("/path/bounces/total",256.into()), ("/path/bounces/glossy",(-1).into()),
            ("/path/film_filter/width",0.into()), ("/path/sample_clamp/direct",(-1).into()),
            ("/path/adaptive/noise_threshold",(-1).into()), ("/path/light_sampling_threshold",(-1).into()),
            ("/path/film_filter/method","unknown".into()), ("/path/subsurface","unknown".into())] {
            let mut document = original.clone();
            *document.pointer_mut(pointer).unwrap() = bad;
            assert!(Profile::parse("bad", &serde_json::to_vec(&document).unwrap()).is_err(), "{pointer}");
        }
    }

    #[test]
    fn local_previs_base_can_select_both_raster_filters() {
        let source = crate::libraries::profile("std/final").unwrap();
        for (filter, method) in [("spatial_gather", RasterFiltering::SpatialGather), ("whole_image_oidn", RasterFiltering::WholeImageOidn)] {
            let mut file: serde_json::Value = serde_json::from_str(source).unwrap();
            file["base"] = "std/previs".into();
            file["raster"]["filtering"] = filter.into();
            let profile = Profile::parse("local.json", &serde_json::to_vec(&file).unwrap()).unwrap();
            let mut settings = profile.resolve(&Default::default()).unwrap();
            assert!(!settings.center_lighting && !settings.direct_only);
            let mut expected = Profile::load("std/final").unwrap().resolve(&Default::default()).unwrap();
            expected.integrator.raster_mut().unwrap().refraction = Refraction::Environment;
            assert_eq!(settings.integrator, expected.integrator);
            assert_eq!(settings.filtering, method);
            let fallback = profile.default_denoise_fallback(&settings, &Default::default()).unwrap();
            settings.without_fast_denoiser(fallback, false);
            assert!(settings.integrator.denoiser().is_none() && settings.reconstruct);
            assert_eq!(settings.samples, 32);
        }
    }

    #[test]
    fn shipped_budgets_and_sample_overrides() {
        for (name, budget) in [("std/draft",8),("std/final",8),("std/previs",1),("std/path",64)] {
            let profile = Profile::load(name).unwrap();
            let default = profile.resolve(&Default::default()).unwrap();
            assert_eq!(default.samples, budget);
            assert_eq!(default.integrator.denoiser().is_some(), name != "std/previs");
            let undenoised = profile.resolve(serde_json::json!({"denoise":false}).as_object().unwrap()).unwrap();
            assert_eq!(undenoised.samples, budget);
            for samples in [1, 7, 4096] {
                let call = CallOverrides::resolve([("samples".into(), serde_json::json!(samples))]).unwrap();
                let mut expected = default.clone();
                expected.samples = samples;
                assert_eq!(profile.resolve(&call.settings).unwrap(), expected);
            }
        }
        for denoise in [false, true] {
            let bytes = serde_json::to_vec(&serde_json::json!({"version":1,"base":"std/path","settings":{"denoise":denoise}})).unwrap();
            let custom = Profile::parse("custom", &bytes).unwrap();
            assert_eq!(custom.resolve(&Default::default()).unwrap().samples, 64);
        }
        let profile = Profile::parse("custom", br#"{"version":1,"base":"std/final","settings":{"samples":13}}"#).unwrap();
        assert_eq!(profile.resolve(&Default::default()).unwrap().samples, 13);
        let call = CallOverrides::resolve([("samples".into(), serde_json::json!(5))]).unwrap();
        assert_eq!(profile.resolve(&call.settings).unwrap().samples, 5);
        for value in [serde_json::json!(0), serde_json::json!(4097), serde_json::json!(null), serde_json::json!(1.5)] {
            let bytes = serde_json::to_vec(&serde_json::json!({"version":1,"base":"std/final","settings":{"samples":value}})).unwrap();
            assert!(Profile::parse("bad", &bytes).is_err());
        }
    }

    #[test]
    fn call_fields_are_explicit_and_typed() {
        for input in ["resolution=64x32","resolution=[64,32]","fps=24","seed=9","samples=1","samples=4096","denoise=true","camera=wide"] {CallOverrides::parse(input).unwrap();}
        for input in ["resolution=0x32","resolution=[1,2,3]","fps=0","samples=0","samples=-1","samples=1.5","samples=4097","samples=4294967296","samples=null","samples=true","seed=-1","denoise=1","frame_start=-1","frame_start=2","frame_end=8","render.resolution=[1,2]","settings.seed=2","compositor=[]","exposure=2"] {assert!(CallOverrides::parse(input).is_err(),"{input}");}
    }
    #[test]
    fn profile_names_are_provenance_and_default_resolution_is_explicit() {
        assert_eq!(DEFAULT_PROFILE, "std/final");
        let empty = CallOverrides::resolve([]).unwrap().settings;
        for name in crate::libraries::profile_names() {
            let original = Profile::load(name).unwrap();
            let bytes = crate::libraries::profile(name).unwrap();
            let renamed = Profile::parse("arbitrary-renamed-profile.json", bytes.as_bytes()).unwrap();
            assert_ne!(original.name, renamed.name);
            assert_eq!(original.resolve(&empty).unwrap(), renamed.resolve(&empty).unwrap());
            for key in ["seed"] {
                let overrides = CallOverrides::resolve([(key.into(), serde_json::json!(7))]).unwrap();
                let resolved = original.resolve(&overrides.settings).unwrap();
                assert_eq!(resolved.seed, 7);
                assert_eq!(resolved, renamed.resolve(&overrides.settings).unwrap());
            }
        }
        let resolved = Profile::load(DEFAULT_PROFILE).unwrap().resolve(&empty).unwrap();
        let explicit_final = Profile::load("std/final").unwrap().resolve(&empty).unwrap();
        assert_eq!(resolved, explicit_final);
        // Bare Rust defaults are a separate API contract, not the default profile.
        assert_eq!(Settings::default().integrator.raster().unwrap().refraction, Refraction::Environment);
        assert_eq!(resolved.integrator.raster().unwrap().refraction, Refraction::Auto);
        let bare=Settings::default();
        assert!(!bare.bounded_secondary_compilation);
        assert!(!bare.approximate_field_boundaries);
        assert!(bare.integrator.raster().unwrap().fast_gi.is_none());
        assert_eq!(bare.integrator.reflections(),Some(Reflections::Environment));
        for name in ["std/draft","std/final"] {
            let resolved=Profile::load(name).unwrap().resolve(&empty).unwrap();
            let raster=resolved.integrator.raster().unwrap();
            assert_eq!(raster.reflections,Reflections::Auto);
            assert_eq!(raster.fast_gi.as_ref().unwrap().method,FastGiMethod::Auto);
            assert!(raster.probes.is_none());
        }
    }

    #[test]
    fn draft_alias_resolves_to_final() {
        let draft = Profile::load("std/draft").unwrap();
        let final_profile = Profile::load("std/final").unwrap();
        assert_eq!(draft.name, final_profile.name);
        assert_eq!(draft.resolve(&Default::default()).unwrap(), final_profile.resolve(&Default::default()).unwrap());
    }

    #[test]
    fn intent_overrides_and_requirements() {
        let draft = Profile::load("std/draft").unwrap();
        let intent = CallOverrides::resolve([("seed".into(),serde_json::json!(42)),("denoise".into(),serde_json::json!(true))]).unwrap();
        let settings = draft.resolve(&intent.settings).unwrap();
        assert_eq!(settings.seed,42);
        assert!(settings.integrator.raster().unwrap().denoiser.is_some());
        let mut scene = Scene::from_json(br#"{"version":2,"nodes":[{"type":"camera"}]}"#).unwrap();
        scene.apply_settings(settings,&draft.name).unwrap();
        let path = Profile::load("std/path").unwrap();
        scene.apply_settings(path.resolve(&intent.settings).unwrap(), &path.name).unwrap();
        assert_eq!(scene.render.settings.seed,42);
    }
    #[test]
    fn scene_files_carry_no_settings() {
        for text in [r#"{"version":2,"nodes":[{"type":"camera"}],"render":{"settings":{"seed":4}}}"#,
            r#"{"version":2,"nodes":[{"type":"camera"}],"render":{"samples":4}}"#] {
            let error = Scene::from_json(text.as_bytes()).unwrap_err().to_string();
            assert!(error.contains("--profile"), "{error}");
        }
    }
}

/// Normalize inline resource declarations without reading assets or validating a
/// complete scene, for CPU-only code-generation corpus tests.
#[cfg(any(test, feature = "test-support"))]
pub fn lower_inline_resources_for_test(value: &mut serde_json::Value) {
    super::inline::lower(value);
}

/// Test equivalent of the public scene reader's inline-resource lowering, with
/// internal render settings retained for provider-specific assertions.
#[cfg(any(test, feature = "test-support"))]
pub fn from_test_value<T: serde::de::DeserializeOwned>(mut value: serde_json::Value) -> serde_json::Result<T> {
    if std::any::type_name::<T>() == std::any::type_name::<super::Scene>() {
        super::inline::lower(&mut value);
    }
    serde_json::from_value(value)
}
#[cfg(any(test, feature = "test-support"))]
pub fn from_test_str<T: serde::de::DeserializeOwned>(value: &str) -> serde_json::Result<T> {
    from_test_value(serde_json::from_str(value)?)
}
