//! Named static geometry operations, resolved before ordinary scene admission.
use crate::v2::Transform;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum GeometryOperand {
    Name(String),
    Placed {
        geometry: String,
        #[serde(flatten)]
        transform: Transform,
    },
}

impl GeometryOperand {
    pub fn name(&self) -> &str {
        match self {
            Self::Name(name) => name,
            Self::Placed { geometry, .. } => geometry,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum BooleanOperation {
    Union,
    Difference,
    Intersection,
}

// Each operation's payload owns its fields, defaults and schema constraints:
// decoding, encoding and the schema all use it (plain comments keep the
// published schema free of these notes).
// A boolean of two or more placed operands.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Boolean {
    pub operation: BooleanOperation,
    #[schemars(length(min = 2))]
    pub inputs: Vec<GeometryOperand>,
}

// A bevel of one operand's edges.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Bevel {
    pub input: GeometryOperand,
    #[schemars(extend("exclusiveMinimum" = 0))]
    pub width: f64,
    #[serde(default = "one")]
    #[schemars(range(min = 1, max = vork_limits::MAX_BEVEL_SEGMENTS))]
    pub segments: u32,
    #[serde(default = "edge_angle")]
    pub angle: f64,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(tag = "geo", rename_all = "lowercase")]
pub enum Modelling {
    Boolean(Boolean),
    Bevel(Bevel),
}

/// A derived internally tagged enum buffers its fields before reading them,
/// and with the workspace's arbitrary-precision JSON a buffered number
/// written with an exponent (`5e-05`, as Python writes small floats) arrives
/// as a map and is refused. Read the tag from a JSON value instead and the
/// fields, with the variant's own payload type, from what remains, so every
/// number parses as written.
impl<'de> Deserialize<'de> for Modelling {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut value = serde_json::Value::deserialize(deserializer)?;
        let fields = value
            .as_object_mut()
            .ok_or_else(|| D::Error::custom("a geometry operation is an object"))?;
        let tag = fields.remove("geo").ok_or_else(|| D::Error::missing_field("geo"))?;
        match tag.as_str() {
            Some("boolean") => Boolean::deserialize(value)
                .map(Modelling::Boolean)
                .map_err(D::Error::custom),
            Some("bevel") => {
                let bevel = Bevel::deserialize(value).map_err(D::Error::custom)?;
                vork_limits::check_bevel_segments(bevel.segments).map_err(D::Error::custom)?;
                Ok(Modelling::Bevel(bevel))
            }
            _ => Err(D::Error::unknown_variant(
                &tag.as_str().map_or_else(|| tag.to_string(), str::to_owned),
                &["boolean", "bevel"],
            )),
        }
    }
}

fn one() -> u32 {
    1
}
fn edge_angle() -> f64 {
    std::f64::consts::FRAC_PI_6
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Numbers written with an exponent parse as numbers (W5: Python writes
    /// 5e-05 for a 0.05 mm width).
    #[test]
    fn exponent_numbers_parse() {
        let text = r#"{"geo":"bevel","input":{"geometry":"g","translation":[1e-3,0,0]},"width":5e-05,"angle":5E-1}"#;
        let Modelling::Bevel(Bevel { width, angle, .. }) =
            serde_json::from_value(serde_json::from_str(text).unwrap()).unwrap()
        else {
            panic!()
        };
        assert_eq!((width, angle), (5e-5, 0.5));
        // One payload decodes, encodes and defaults (audit 328 kludge 2): a
        // bevel written with omitted defaults round-trips through it.
        let text = r#"{"geo":"bevel","input":"g","width":5e-05}"#;
        let decoded: Modelling = serde_json::from_value(serde_json::from_str(text).unwrap()).unwrap();
        let encoded = serde_json::to_value(&decoded).unwrap();
        assert_eq!(encoded["geo"], "bevel");
        let Modelling::Bevel(Bevel { width, segments, angle, .. }) = serde_json::from_value(encoded).unwrap() else {
            panic!()
        };
        assert_eq!((width, segments, angle), (5e-5, 1, std::f64::consts::FRAC_PI_6));
        let error = serde_json::from_value::<Modelling>(json!({"geo":"chamfer"}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown variant") && error.contains("bevel"), "{error}");
        let error = serde_json::from_value::<Modelling>(json!({"geo":"bevel","input":"g","width":1,"widht":2}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown field `widht`"), "{error}");
    }

    #[test]
    fn bevel_uses_node_trs_and_approved_defaults() {
        let Modelling::Bevel(Bevel {input:GeometryOperand::Placed {geometry,transform},segments,angle,..}) = serde_json::from_value(json!({"geo":"bevel","input":{"geometry":"wall","rotation":{"euler":[0,0,0]}},"width":0.008})).unwrap() else {panic!()};
        assert_eq!(geometry, "wall");
        assert_eq!(transform.scale, [1.; 3]);
        assert_eq!(transform.resolved_rotation(), [0., 0., 0., 1.]);
        assert_eq!(segments, 1);
        assert!((angle - std::f64::consts::PI / 6.).abs() < 1e-15);
        assert!(
            serde_json::from_value::<GeometryOperand>(
                json!({"geometry":"wall","position":[0,0,0]})
            )
            .is_err()
        );
    }
}
