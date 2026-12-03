//! Serializable arguments shared by scene authoring and the native builder.
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerrainOptions {
    pub name: String,
    pub height: Vec<Vec<f64>>,
    pub spacing: f64,
    #[serde(default)]
    pub origin: [f64; 2],
    pub noise: Option<Noise>,
    pub erode: Option<Erode>,
    pub strata: Option<Strata>,
    pub height_mask: Option<[f64; 2]>,
    pub slope_mask: Option<[f64; 2]>,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "TerrainNoise")]
pub struct Noise {
    pub amplitude: f64,
    pub wavelength: f64,
    #[serde(default)]
    pub seed: u64,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "TerrainErode")]
pub struct Erode {
    pub steps: usize,
    pub rain: f64,
    #[serde(default = "repose")]
    pub repose: f64,
}
fn repose() -> f64 {
    34f64.to_radians()
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "TerrainBed")]
pub struct Bed {
    pub thickness: f64,
    pub erodibility: f64,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "TerrainStrata")]
pub struct Strata {
    pub beds: Vec<Bed>,
    #[serde(default)]
    pub datum: f64,
    #[serde(default)]
    pub dip: [f64; 2],
    pub warp: Option<Noise>,
}
