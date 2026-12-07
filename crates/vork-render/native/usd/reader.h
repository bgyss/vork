#pragma once
#include <stddef.h>
#include <stdint.h>

#ifdef _WIN32
#define VORK_USD_API __declspec(dllexport)
#else
#define VORK_USD_API __attribute__((visibility("default")))
#endif
#ifdef __cplusplus
extern "C" {
#endif
// Localize composition arcs before opening a captured revision. The caller
// supplies a private copy of a layer and maps each source reference to its
// captured filename. OpenUSD retains all reference offsets, paths and list ops.
typedef size_t (*VorkUsdResolve)(void *context, const char *reference, char *out, size_t capacity);
VORK_USD_API int vork_usd_localize_layer(const char *copy, VorkUsdResolve resolve, void *context,
                                      char *error, size_t capacity);
typedef struct VorkUsdStage VorkUsdStage;
VORK_USD_API uint32_t vork_usd_abi(void);
// Composition budget: the reader refuses a stage whose prims, counting every
// instance proxy, or whose summed prim path bytes would exceed it. It counts
// from the instance graph before retaining any occurrence.
typedef struct VorkUsdBudget {
    uint64_t prims;
    uint64_t path_bytes;
} VorkUsdBudget;
// Null on failure. A refusal by budget writes its reason to `error` (NUL-terminated,
// truncated to `capacity`); other failures leave it empty.
VORK_USD_API VorkUsdStage *vork_usd_open(const char *path, const VorkUsdBudget *budget, char *error, size_t capacity);
VORK_USD_API void vork_usd_close(VorkUsdStage *stage);
VORK_USD_API size_t vork_usd_prim_count(const VorkUsdStage *stage);
// Prims, point-instancer targets and target roots the admission walk visited,
// both passes. Diagnostics: lets tests bound its work without a clock.
VORK_USD_API uint64_t vork_usd_admission_steps(const VorkUsdStage *stage);
// Text queries return the required byte count including NUL. Zero means absent.
// An undersized buffer is left untouched.
VORK_USD_API size_t vork_usd_prim_path(const VorkUsdStage *stage, size_t prim, char *out, size_t capacity);
VORK_USD_API size_t vork_usd_schema(const VorkUsdStage *stage, size_t prim, size_t index, char *out, size_t capacity);
// Composed property names include unregistered extension fields. Forwarded
// relationship paths are resolved in the composed stage's namespace.
VORK_USD_API int vork_usd_authored(const VorkUsdStage *, size_t prim, const char *field);
VORK_USD_API size_t vork_usd_field_type(const VorkUsdStage *, size_t prim, const char *field, char *out, size_t capacity);
VORK_USD_API size_t vork_usd_token_item(const VorkUsdStage *, size_t prim, const char *field, size_t index, char *out, size_t capacity);
VORK_USD_API size_t vork_usd_quat(const VorkUsdStage *, size_t prim, const char *field, float *out, size_t capacity);
VORK_USD_API size_t vork_usd_property(const VorkUsdStage *, size_t prim, size_t index, char *out, size_t capacity);
VORK_USD_API size_t vork_usd_target(const VorkUsdStage *, size_t prim, const char *relationship, size_t index, char *out, size_t capacity);
// Returns 1 on success. Reads bool, int, uint, half, float or double at the evaluation time.
VORK_USD_API int vork_usd_number(const VorkUsdStage *, size_t prim, const char *attribute, double *value);
typedef struct VorkUsdUnits {
    double meters_per_unit;
    double kilograms_per_unit;
    double time_codes_per_second;
    int32_t z_up;
} VorkUsdUnits;
VORK_USD_API int vork_usd_units(const VorkUsdStage *, VorkUsdUnits *out);
VORK_USD_API size_t vork_usd_prim_type(const VorkUsdStage *, size_t prim, char *out, size_t capacity);
VORK_USD_API size_t vork_usd_purpose(const VorkUsdStage *, size_t prim, char *out, size_t capacity);
VORK_USD_API size_t vork_usd_material(const VorkUsdStage *, size_t prim, const char *purpose, char *out, size_t capacity);
// Evaluated world transform in stage coordinates. Gf row-vector order,
// equivalent to column-major storage with column-vector multiplication.
VORK_USD_API int vork_usd_world_transform(VorkUsdStage *, size_t prim, double out[16]);
VORK_USD_API size_t vork_usd_primary_count(const VorkUsdStage *);
VORK_USD_API double vork_usd_start_time(const VorkUsdStage *);
VORK_USD_API void vork_usd_set_time(VorkUsdStage *, double);
VORK_USD_API int vork_usd_local_transform(VorkUsdStage *, size_t prim, double out[16], int *reset);
// A null attribute queries the composed ordered transform operations.
VORK_USD_API size_t vork_usd_time_samples(const VorkUsdStage *, size_t prim, const char *attribute, double *out, size_t capacity);
// A proxy descendant's shared source path. Instance roots keep occurrence-local data.
VORK_USD_API size_t vork_usd_prototype_path(const VorkUsdStage *, size_t prim, char *out, size_t capacity);
typedef struct VorkUsdPlacement {
    double matrix[16];
    int64_t id;
    int32_t prototype;
    int32_t visible;
} VorkUsdPlacement;
VORK_USD_API size_t vork_usd_placements(const VorkUsdStage *, size_t prim, VorkUsdPlacement *out, size_t capacity);
// Typed *_array queries return the scalar count (including zero for empty),
// SIZE_MAX for an unavailable value, or SIZE_MAX - 1 on read failure.
VORK_USD_API size_t vork_usd_int3_array(const VorkUsdStage *, size_t prim, const char *attribute, int32_t *out, size_t capacity);
VORK_USD_API size_t vork_usd_int4_array(const VorkUsdStage *, size_t prim, const char *attribute, int32_t *out, size_t capacity);
VORK_USD_API size_t vork_usd_token(const VorkUsdStage *, size_t prim, const char *attribute, char *out, size_t capacity);
VORK_USD_API size_t vork_usd_connection(const VorkUsdStage *, size_t prim, const char *attribute, size_t index, char *out, size_t capacity);
VORK_USD_API size_t vork_usd_asset_anchor(const VorkUsdStage *, size_t prim, const char *attribute, char *out, size_t capacity);
VORK_USD_API size_t vork_usd_asset_path(const VorkUsdStage *, size_t prim, const char *attribute, char *out, size_t capacity);
VORK_USD_API size_t vork_usd_packaged_asset_path(const VorkUsdStage *, size_t prim, const char *attribute, char *out, size_t capacity);
VORK_USD_API size_t vork_usd_packaged_asset_bytes(const char *path, uint8_t *out, size_t capacity);
VORK_USD_API size_t vork_usd_used_layer(const VorkUsdStage *, size_t index, char *out, size_t capacity);
VORK_USD_API size_t vork_usd_float2_array(const VorkUsdStage *, size_t prim, const char *attribute, float *out, size_t capacity);
VORK_USD_API size_t vork_usd_float_array(const VorkUsdStage *, size_t prim, const char *attribute, float *out, size_t capacity);
// Evaluated float4 or half/float/double triple, returned as doubles.
VORK_USD_API size_t vork_usd_numeric_components(const VorkUsdStage *, size_t prim, const char *attribute, double *out, size_t capacity);
VORK_USD_API size_t vork_usd_vec3(const VorkUsdStage *, size_t prim, const char *attribute, float *out, size_t capacity);
VORK_USD_API size_t vork_usd_interpolation(const VorkUsdStage *, size_t prim, const char *attribute, char *out, size_t capacity);
// Evaluated arrays. Return scalar count (xyz triples for float3), or SIZE_MAX
// for a missing attribute, type mismatch, or read error. An empty array returns 0.
VORK_USD_API size_t vork_usd_float3_array(const VorkUsdStage *, size_t prim, const char *attribute, float *out, size_t capacity);
VORK_USD_API size_t vork_usd_int_array(const VorkUsdStage *, size_t prim, const char *attribute, int32_t *out, size_t capacity);
// UsdSkel as OpenUSD resolves it: UsdSkelCache populates each SkelRoot once,
// bindings inherit down namespace, and every array below is evaluated at the
// stage's evaluation time. Arrays follow the convention above (SIZE_MAX on failure).
typedef struct VorkUsdSkinning {
    // primvars:skel:geomBindTransform, Gf row-vector order.
    double geom_bind[16];
    // Influences per point after expanding rigid (constant) influences; 0 when
    // the prim has blend shapes only.
    int32_t influences;
    // Size of the prim's influence index space: skel:joints, or the skeleton's joints.
    int32_t joints;
    // Blend shape sub-shapes (null, inbetween and primary shapes of each target).
    int32_t sub_shapes;
    // 0 classicLinear, 1 dualQuaternion, -1 any other skel:skinningMethod.
    int32_t method;
    // Nonzero when a skinning property (influences, joint order, geomBindTransform,
    // blend shape order) has more than one time sample.
    int32_t varying;
} VorkUsdSkinning;
// 1 skinned (the skeleton prim path is vork_usd_skinning_skeleton), 0 no skinning
// properties. A prim with joint influences or blend shape targets that OpenUSD
// does not deform returns -1 outside every SkelRoot, -2 without an inherited
// skel:skeleton, -3 for a skeleton with invalid topology or bind pose, and -4
// when its influences or blend shapes are invalid.
VORK_USD_API int vork_usd_skinning(VorkUsdStage *, size_t prim, VorkUsdSkinning *out);
VORK_USD_API size_t vork_usd_skinning_skeleton(VorkUsdStage *, size_t prim, char *out, size_t capacity);
// The skeleton joint index of each influence index, -1 for a joint the skeleton lacks.
VORK_USD_API size_t vork_usd_skinning_joints(VorkUsdStage *, size_t prim, int32_t *out, size_t capacity);
typedef struct VorkUsdInfluence {
    int32_t joint;
    float weight;
} VorkUsdInfluence;
// `influences` entries for each of `points` points.
VORK_USD_API size_t vork_usd_skinning_influences(VorkUsdStage *, size_t prim, size_t points, VorkUsdInfluence *out, size_t capacity);
typedef struct VorkUsdSubShape {
    uint32_t shape;
    // 1 primary, 2 inbetween, 0 null (the shape's zero, with no offsets).
    int32_t kind;
    // The shape weight at which this sub-shape is fully applied.
    float weight;
} VorkUsdSubShape;
VORK_USD_API size_t vork_usd_skinning_sub_shapes(VorkUsdStage *, size_t prim, VorkUsdSubShape *out, size_t capacity);
// The blend shape target's name in skel:blendShapes, then ":" and the inbetween's name.
VORK_USD_API size_t vork_usd_skinning_sub_shape_name(VorkUsdStage *, size_t prim, size_t sub_shape, char *out, size_t capacity);
// Offsets of one sub-shape as xyz triples: kind 0 points, 1 normals (empty if unauthored).
VORK_USD_API size_t vork_usd_skinning_offsets(VorkUsdStage *, size_t prim, size_t sub_shape, int kind, float *out, size_t capacity);
// The point index of each offset of a blend shape; empty when its offsets are dense.
VORK_USD_API size_t vork_usd_skinning_point_indices(VorkUsdStage *, size_t prim, size_t shape, int32_t *out, size_t capacity);
// Weights from the skeleton's animation source: kind 0 per blend shape in the
// prim's order (0 where the animation names no weight), kind 1 per sub-shape.
VORK_USD_API size_t vork_usd_skinning_weights(VorkUsdStage *, size_t prim, int kind, float *out, size_t capacity);
// Parent joint index of each joint, -1 for a root.
VORK_USD_API size_t vork_usd_skeleton_parents(VorkUsdStage *, size_t skeleton, int32_t *out, size_t capacity);
// Joint matrices, 16 doubles each in Gf row-vector order: kind 0 the bind pose
// in skeleton space, 1 joint-local transforms from the animation source over the
// rest pose.
VORK_USD_API size_t vork_usd_skeleton_transforms(VorkUsdStage *, size_t skeleton, int kind, double *out, size_t capacity);
// Time samples of the skeleton's animation source: kind 0 joint transforms, 1 blend shape weights.
VORK_USD_API size_t vork_usd_skeleton_times(VorkUsdStage *, size_t skeleton, int kind, double *out, size_t capacity);
#ifdef __cplusplus
}
#endif
