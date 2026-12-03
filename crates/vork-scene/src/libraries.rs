//! Bundled Slang libraries, shared by validation and every compiler workspace.
//!
//! A module named `<library>/<module>` is imported as `import <library>.<module>;`;
//! a material program is referenced as `"program": "<library>/<module>"`.
pub mod terrain;

pub struct Module {
    pub name: &'static str,
    pub source: &'static str,
    /// Whether the module exports an authored material stage rather than library functions.
    pub material: bool,
    /// Float input in stops shared by the display transform and transport.
    pub exposure_input: Option<&'static str>,
}

/// Bundled sockets can opt into the existing typed Attribute input when bound,
/// while retaining their literal type and initializer in the default variant.
pub fn attribute_input_switch(source: &str, input: &str) -> Option<String> {
    let symbol = format!("STD_ATTRIBUTE_{input}");
    let directive = format!("#ifdef {symbol}");
    source.lines().any(|line| line.trim() == directive).then_some(symbol)
}
#[derive(Clone, Copy)]
pub enum ProgramImage {
    Embedded(&'static [u8]),
    /// Path relative to the canonical executable's directory.
    File(&'static str),
}

pub struct Library {
    pub listed: bool,
    pub name: &'static str,
    /// `vork help <library>`.
    pub help: &'static str,
    /// A small ordinary scene exposing the fixed compute interfaces warmed by setup.
    pub compute_scene: Option<&'static str>,
    pub modules: &'static [Module],
    /// Render profiles `<library>/<name>`: settings-tier data files.
    pub profiles: &'static [(&'static str, &'static str)],
    /// Data a bundled program reads through an `Image` input the author leaves
    /// unbound. It ships with the library, like the program's source.
    pub images: &'static [ProgramData],
}
/// One bundled program's data for one unbound `Image` input (an OpenEXR source).
pub struct ProgramData {
    pub program: &'static str,
    pub input: &'static str,
    pub image: ProgramImage,
    /// The output displays this data is the program's rendering for; empty: every display. For any other
    /// display the input stays unbound.
    pub displays: &'static [crate::v2::OutputDisplay],
    /// The `[peak_luminance, reference_white]` pairs in cd/m² this data is baked for; empty: any.
    pub luminances: &'static [[f32; 2]],
    /// The input whose library data this stands in for at those displays. The program has that display's
    /// rendering only with the library's own data there: an authored binding of that input is refused.
    pub instead_of: Option<&'static str>,
    /// The enum input and token under which the program reads this data: the only value of that input the
    /// program has this display's rendering for. None: every value.
    pub read_when: Option<(&'static str, &'static str)>,
}

macro_rules! modules {
    ($library:literal: $($module:literal $material:literal $(=> $exposure:literal)?),* $(,)?) => {
        &[$(Module {
            name: concat!($library, "/", $module),
            source: include_str!(concat!("../../../libraries/", $library, "/", $module, ".slang")),
            material: $material,
            exposure_input: modules!(@exposure $($exposure)?),
        }),*]
    };
    (@exposure $input:literal) => { Some($input) };
    (@exposure) => { None };
}

// The tables are statics: each is in the executable once, and `LIBRARIES` points at
// it. As consts their bytes were copied into every crate that names `LIBRARIES`
// (six copies of 3.3 MB that does not compress).
/// Blender AgX samples owned by the std display program.
static AGX_LUT: [u8; include_bytes!("../../../libraries/std/agx.exr").len()] = *include_bytes!("../../../libraries/std/agx.exr");
/// Blender's AgX view for Display P3, as its original OCIO cube (libraries/std/device-views-manifest.json).
static AGX_P3: [u8; include_bytes!("../../../libraries/std/agx-p3.exr").len()] = *include_bytes!("../../../libraries/std/agx-p3.exr");
/// Blender's "AgX - HDR 1000 nits" view, as its original OCIO cube: Rec.2100 HLG for a 1000 cd/m² display.
static AGX_HDR: [u8; include_bytes!("../../../libraries/std/agx-pq.exr").len()] = *include_bytes!("../../../libraries/std/agx-pq.exr");

pub const LIBRARIES: &[Library] = &[
    // Fundamental and hard to write correctly. `vork setup` prebuilds its programs.
    Library {
        name: "std",
        listed: true,
        help: include_str!("../../../libraries/std/HELP.txt"),
        compute_scene: None,
        modules: modules!("std":
            "openpbr_core" false, "texture" false, "normal_filter" false, "hair" true, "hair_bsdf" false,
            "ground" true, "soil" true, "stone" true,
            "height_fog" true, "camera" true, "sky" true, "environment_image" true, "grid" false, "pnanovdb" false,
            "color" false, "white_balance" false, "bloom" true, "procedurals" false, "vector" false,
            "agx" true => "exposure", "agx_destination" false, "standard" true => "exposure", "view" false, "gaussian_math" false, "gaussian" true),
        profiles: &[
            ("std/previs", include_str!("../../../libraries/std/profiles/previs.json")),
            ("std/final", include_str!("../../../libraries/std/profiles/final.json")),
            ("std/path", include_str!("../../../libraries/std/profiles/path.json")),
        ],
        images: &[
            ProgramData { program: "std/agx", input: "lut", image: ProgramImage::Embedded(&AGX_LUT), displays: &[], luminances: &[], instead_of: None, read_when: None },
            // The destination bakes are the default look's; the other looks are baked for sRGB only.
            ProgramData { program: "std/agx", input: "destination_lut", image: ProgramImage::Embedded(&AGX_P3),
                displays: &[crate::v2::OutputDisplay::DisplayP3], luminances: &[], instead_of: Some("lut"), read_when: Some(("look", "none")) },
            // The view is published for a 1000 cd/m² display. Its two recipes are the manifest's: unit scene
            // white at 203 cd/m² (the default reference white), and the view as published (reference white 100).
            ProgramData { program: "std/agx", input: "destination_lut", image: ProgramImage::Embedded(&AGX_HDR),
                displays: &[crate::v2::OutputDisplay::Rec2100Pq, crate::v2::OutputDisplay::Rec2100Hlg],
                luminances: &[[1000., 203.], [1000., 100.]], instead_of: Some("lut"), read_when: Some(("look", "none")) },
        ],
    },
    Library {
        name: "geo",
        listed: false,
        help: include_str!("../../../libraries/geo/HELP.txt"),
        compute_scene: None,
        modules: &[], profiles: &[], images: &[],
    },
    Library {
        name: "sim",
        listed: false,
        help: include_str!("../../../libraries/sim/HELP.txt"),
        compute_scene: None,
        modules: &[], profiles: &[], images: &[],
    },
    // Blender node and socket compatibility for the bridge and Blender-faithful scenes.
    Library {
        name: "blender",
        listed: true,
        help: include_str!("../../../libraries/blender/HELP.txt"),
        compute_scene: None,
        modules: modules!("blender":
            "nodes" false, "volume" false, "white_balance" false,
            "texture_coordinate" false, "color" false, "vector" false, "procedurals" false, "filmic" true => "exposure", "display_lut" false),
        profiles: &[],
        images: &[ProgramData { program: "blender/filmic", input: "lut", image: ProgramImage::File("libraries/blender/filmic.exr"), displays: &[], luminances: &[], instead_of: None, read_when: None }],
    },
    Library {
        name: "fluid",
        listed: true,
        help: include_str!("../../../libraries/fluid/HELP.txt"),
        compute_scene: None,
        modules: modules!("fluid": "config" false, "solver" false, "surface" false, "whitewater" false, "film" false, "particles" false, "volume" false, "reconstruction" false),
        profiles: &[],
        images: &[],
    },
    Library {
        name: "smoke",
        listed: true,
        help: include_str!("../../../libraries/smoke/HELP.txt"),
        compute_scene: Some(include_str!("../../../libraries/smoke/compute.json")),
        modules: modules!("smoke": "grid" false, "advect" false, "sources" false,
            "forces" false, "divergence" false, "pressure" false, "project" false),
        profiles: &[],
        images: &[],
    },
    Library {
        name: "cloth",
        listed: true,
        help: include_str!("../../../libraries/cloth/HELP.txt"),
        compute_scene: None,
        modules: modules!("cloth": "solver" false, "body" false, "self" false),
        profiles: &[],
        images: &[],
    },


];

impl Library {
    pub fn programs(&self) -> impl Iterator<Item = &'static str> {
        self.modules.iter().filter(|module| module.material).map(|module| module.name)
    }
}
/// Bundled material programs installed by exhaustive setup and portable preparation.
pub fn prebuilt_programs() -> impl Iterator<Item = &'static str> {
    LIBRARIES.iter().flat_map(Library::programs)
}

pub(crate) fn profile_name(name: &str) -> &str {
    if name == "std/draft" { "std/final" } else { name }
}

/// A bundled profile's file text by `<library>/<name>`.
pub fn profile(name: &str) -> Option<&'static str> {
    let name = profile_name(name);
    LIBRARIES.iter().flat_map(|library| library.profiles).find(|(key, _)| *key == name).map(|(_, text)| *text)
}
pub fn profile_names() -> impl Iterator<Item = &'static str> {
    LIBRARIES.iter().flat_map(|library| library.profiles).map(|(name, _)| *name)
}

pub fn library(name: &str) -> Option<&'static Library> {
    LIBRARIES.iter().find(|library| library.name == name)
}
/// Every bundled module of every library.
pub fn modules() -> impl Iterator<Item = &'static Module> {
    LIBRARIES.iter().flat_map(|library| library.modules)
}
pub fn module(name: &str) -> Option<&'static Module> {
    modules().find(|module| module.name == name)
}
pub fn module_source(name: &str) -> Option<&'static str> {
    module(name).map(|module| module.source)
}
/// The library data a bundled program's unbound `Image` input reads when its result is for `display`. The
/// caller checks `luminances` against the destination's.
pub fn program_image(program: &str, input: &str, display: crate::v2::OutputDisplay) -> Option<&'static ProgramData> {
    LIBRARIES.iter().flat_map(|library| library.images)
        .find(|data| data.program == program && data.input == input && (data.displays.is_empty() || data.displays.contains(&display)))
}
impl ProgramData {
    /// Whether this data is baked for a destination of these luminances.
    pub fn baked_for(&self, peak: f32, white: f32) -> bool {
        self.luminances.is_empty() || self.luminances.contains(&[peak, white])
    }
}
/// The built-in table material and every bundled material program.
pub fn material_programs<'a>() -> impl Iterator<Item = &'a str> {
    std::iter::once("std/openpbr").chain(modules().filter(|module| module.material).map(|module| module.name))
}

/// Error-only guidance for removed module names; these never resolve to source.
pub fn removed_module(name: &str) -> Option<String> {
    let key = match name {
        "post/white_balance" | "post.white_balance" => "post/white_balance",
        "std/particles" | "std.particles" => "std/particles",
        "std/display" | "std.display" => "std/display",
        _ => return None,
    };
    Some(crate::migration::message(key, &[("name", name)]))
}

#[test]
fn permanent_std_homes_are_visible_and_unique() {
    for name in ["std/bloom", "std/procedurals", "std/vector", "std/color", "std/white_balance"] {
        assert!(library("std").unwrap().modules.iter().any(|module| module.name == name));
        assert_eq!(modules().filter(|module| module.name == name).count(), 1);
    }
}

#[test]
fn geometry_and_simulation_libraries_have_help() {
    for name in ["geo", "sim"] {
        assert!(library(name).unwrap().help.starts_with(name));
    }
}
