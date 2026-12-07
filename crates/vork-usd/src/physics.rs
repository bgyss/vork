//! Record the composed inputs before display-purpose filtering. Source point
//! indices and named poses stay distinct from triangulated render corners.
use super::*;
use std::ffi::CString;

fn schema_known(name: &str) -> bool {
    matches!(
        schema_type(name),
        "MaterialBindingAPI" | "NodeDefAPI" | "SemanticsLabelsAPI" | "SkelBindingAPI"
    ) || physics_schema(name)
}

fn schema_type(name: &str) -> &str {
    name.split_once(':').map_or(name, |(schema, _)| schema)
}

fn physics_schema(name: &str) -> bool {
    matches!(
        schema_type(name),
        "PhysicsArticulationRootAPI"
            | "PhysicsMassAPI"
            | "PhysicsCollisionAPI"
            | "PhysicsRigidBodyAPI"
            | "PhysicsFilteredPairsAPI"
            | "PhysicsMaterialAPI"
            | "PhysicsMeshCollisionAPI"
            | "OmniPhysicsBodyAPI"
            | "OmniPhysicsBaseMaterialAPI"
            | "OmniPhysicsDeformableBodyAPI"
            | "OmniPhysicsDeformableMaterialAPI"
            | "OmniPhysicsSurfaceDeformableMaterialAPI"
            | "OmniPhysicsDeformablePoseAPI"
            | "OmniPhysicsSurfaceDeformableSimAPI"
            | "OmniPhysicsVolumeDeformableSimAPI"
            | "PhysxArticulationAPI"
            | "PhysxAutoDeformableAttachmentAPI"
            | "PhysxAutoDeformableBodyAPI"
            | "PhysxAutoDeformableHexahedralMeshAPI"
            | "PhysxAutoDeformableMeshSimplificationAPI"
            | "PhysxBaseDeformableBodyAPI"
            | "PhysxCollisionAPI"
            | "PhysxConvexDecompositionCollisionAPI"
            | "PhysxDeformableMaterialAPI"
            | "PhysxMaterialAPI"
            | "PhysxSurfaceDeformableBodyAPI"
            | "PhysxSurfaceDeformableMaterialAPI"
    )
}

#[cfg(test)]
#[test]
fn physics_schema_matches_the_applied_api_type() {
    assert!(physics_schema("PhysicsCollisionAPI"));
    assert!(physics_schema("OmniPhysicsDeformablePoseAPI:rest"));
    assert!(!physics_schema("MaterialBindingAPI:physics"));
    assert!(!physics_schema("MetaphysicalDecorationAPI"));
}

fn scalar(value: f64) -> Value {
    if value.is_finite() {
        json!(value)
    } else if value == f64::INFINITY {
        json!("inf")
    } else if value == f64::NEG_INFINITY {
        json!("-inf")
    } else {
        json!("nan")
    }
}

/// Stage-space source intent. The solver converts these quantities to SI using
/// the recorded units. Paths identify source rows across placements.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct PhysicsIntent {
    pub meters_per_unit: f64,
    pub kilograms_per_unit: f64,
    pub time_codes_per_second: f64,
    pub up_axis: String,
    pub prims: BTreeMap<String, PrimIntent>,
}
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct PrimIntent {
    pub prim_type: String,
    pub body: Option<String>,
    pub purpose: Option<String>,
    pub schemas: Vec<String>,
    pub fields: BTreeMap<String, Field>,
    pub world: [f64; 16],
    pub physics_material: Option<String>,
    pub unsupported: Vec<String>,
}
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Field {
    pub usd_type: String,
    pub authored: bool,
    pub value: Value,
}

pub(super) fn intent(
    scene: &Scene,
    loss: &mut impl FnMut(&str, &str, &str),
) -> Result<PhysicsIntent> {
    let stage = &scene.stage;
    let units = stage.units()?;
    let mut prims = BTreeMap::new();
    let mut owners = HashMap::<&str, &str>::new();
    let primary_count = stage.primary_count();
    for (i, path) in scene.paths.iter().enumerate() {
        let schemas = (0..).map_while(|j| stage.schema(i, j)).collect::<Vec<_>>();
        let mut unsupported = Vec::new();
        for name in &schemas {
            if !schema_known(name) {
                loss(
                    path,
                    name,
                    "This API is unsupported. Its behavior is omitted. Bake the behavior or supply a supported API.",
                );
                unsupported.push(name.clone());
            }
        }
        // Point-instancer prototypes outside the primary traversal can draw.
        // Their applied APIs can affect that result, while physics intent
        // remains scoped to the primary traversal.
        if i >= primary_count {
            continue;
        }
        let mut fields = BTreeMap::new();
        let prim_type = stage.prim_type(i).unwrap_or_default();
        let inherited = path
            .rsplit_once('/')
            .and_then(|(parent, _)| owners.get(parent))
            .copied();
        let owner = if schemas.iter().any(|s| {
            matches!(
                s.as_str(),
                "OmniPhysicsDeformableBodyAPI" | "PhysicsRigidBodyAPI"
            )
        }) {
            Some(path.as_str())
        } else {
            inherited
        };
        if let Some(body) = owner {
            owners.insert(path, body);
        }
        if prim_type.ends_with("Joint") && prim_type != "PhysicsFixedJoint" {
            loss(
                path,
                &prim_type,
                "This joint cannot drive the body. Bake its motion or use a fixed joint.",
            );
            unsupported.push(prim_type.clone());
        }
        let physical = owner.is_some()
            || schemas.iter().any(|s| physics_schema(s))
            || prim_type.starts_with("Physics")
            || prim_type == "TetMesh";
        for key in (0..).map_while(|j| stage.property(i, j)) {
            let physical_field = key.starts_with("physics:")
                || key.starts_with("physx")
                || key.contains("omniphysics:");
            let geometry = matches!(
                key.as_str(),
                "points"
                    | "faceVertexCounts"
                    | "faceVertexIndices"
                    | "tetVertexIndices"
                    | "surfaceFaceVertexIndices"
                    | "orientation"
                    | "radius"
                    | "size"
                    | "height"
                    | "axis"
            );
            if !(physical_field || (physical && geometry)) {
                continue;
            }
            let k = CString::new(key.as_str())?;
            let authored = stage.authored(i, &k);
            let ty = stage.field_type(i, &k).unwrap_or_default();
            let location = || format!("read USD physics input on {path}");
            let value = match ty.as_str() {
                "rel" => Some(json!(
                    (0..)
                        .map_while(|j| stage.target(i, &k, j))
                        .collect::<Vec<_>>()
                )),
                "bool" => stage.number(i, &k).map(|v| json!(v != 0.)),
                "float" | "double" | "int" | "uint" => stage.number(i, &k).map(scalar),
                "token" | "string" => stage.token(i, &k).map(|v| json!(v)),
                "token[]" => Some(json!(
                    (0..)
                        .map_while(|j| stage.token_item(i, &k, j))
                        .collect::<Vec<_>>()
                )),
                "quatf" => stage.quat(i, &k).with_context(location)?.map(|v| json!(v)),
                "point3f" | "float3" | "normal3f" | "vector3f" => {
                    stage.vec3(i, &k).with_context(location)?.map(|v| json!(v))
                }
                "float[]" => stage.float_array(i, &k).with_context(location)?.map(|v| json!(v)),
                "point3f[]" | "float3[]" | "vector3f[]" => {
                    stage.float3_array(i, &k).with_context(location)?.map(|v| json!(v))
                }
                "int[]" => stage.int_array(i, &k).with_context(location)?.map(|v| json!(v)),
                "int3[]" => stage.int3_array(i, &k).with_context(location)?.map(|v| json!(v)),
                "int4[]" => stage.int4_array(i, &k).with_context(location)?.map(|v| json!(v)),
                _ => None,
            };
            let recognized = super::known_fields::known(&key);
            if authored && (!recognized || value.is_none()) {
                unsupported.push(key.clone());
                loss(
                    path,
                    &key,
                    "The solver cannot use this field. Render this body at rest or bake its motion.",
                );
            }
            if let Some(value) = value {
                fields.insert(
                    key,
                    Field {
                        usd_type: ty,
                        authored,
                        value,
                    },
                );
            }
        }
        if let Some(points) = fields.get("points").and_then(|f| f.value.as_array()) {
            let count = points.len() / 3;
            for (name, f) in &fields {
                let Some(values) = f.value.as_array() else {
                    continue;
                };
                let invalid = if name == "omniphysics:restShapePoints"
                    || name.ends_with(":omniphysics:points")
                {
                    !values.is_empty()
                        && (values.len() != points.len()
                            || values
                                .iter()
                                .any(|v| v.as_f64().is_none_or(|x| !x.is_finite())))
                } else if matches!(
                    name.as_str(),
                    "omniphysics:restTetVtxIndices"
                        | "omniphysics:restTriVtxIndices"
                        | "tetVertexIndices"
                        | "faceVertexIndices"
                ) {
                    values
                        .iter()
                        .any(|v| v.as_u64().is_none_or(|x| x >= count as u64))
                } else {
                    false
                };
                if invalid {
                    loss(
                        path,
                        name,
                        "Invalid rest or bind topology. Displaying the static mesh. Repair the point rows and indices.",
                    );
                    unsupported.push(name.clone());
                }
            }
        }
        if !fields.is_empty() || physical || !unsupported.is_empty() {
            prims.insert(
                path.clone(),
                PrimIntent {
                    prim_type,
                    body: owner.map(str::to_owned),
                    purpose: stage.purpose(i),
                    schemas,
                    fields,
                    world: stage.world(i)?.to_cols_array(),
                    physics_material: stage.material(i, c"physics"),
                    unsupported,
                },
            );
        }
    }
    // Attachments name source bodies directly. A bad collision/simulation
    // child also makes the owning body unsuitable for coupling.
    let disabled = prims
        .iter()
        .filter(|(_, p)| !p.unsupported.is_empty())
        .filter_map(|(_, p)| p.body.as_deref())
        .map(str::to_owned)
        .collect::<std::collections::HashSet<_>>();
    for (path, p) in &mut prims {
        for endpoint in [
            "physxAutoDeformableAttachment:attachable0",
            "physxAutoDeformableAttachment:attachable1",
        ] {
            if p.fields
                .get(endpoint)
                .and_then(|f| f.value.as_array())
                .is_some_and(|targets| {
                    targets
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|t| disabled.contains(t))
                })
            {
                loss(
                    path,
                    endpoint,
                    "An attached body has unsupported physics. This attachment is inactive. Repair or bake its endpoint.",
                );
                p.unsupported.push(endpoint.into());
            }
        }
    }
    Ok(PhysicsIntent {
        meters_per_unit: units.meters,
        kilograms_per_unit: units.kilograms,
        time_codes_per_second: units.rate,
        up_axis: if units.z_up != 0 { "Z" } else { "Y" }.into(),
        prims,
    })
}
