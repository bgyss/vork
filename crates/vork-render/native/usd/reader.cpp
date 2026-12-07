#include "reader.h"
#include <pxr/usd/ar/asset.h>
#include <pxr/usd/ar/packageUtils.h>
#include <pxr/usd/ar/resolver.h>
#include <pxr/usd/ar/resolverScopedCache.h>
#include <pxr/usd/sdf/fileFormat.h>
#include <pxr/usd/sdf/layerUtils.h>
#include <pxr/base/tf/errorMark.h>
#include <pxr/base/gf/vec3f.h>
#include <pxr/base/gf/vec3d.h>
#include <pxr/base/gf/vec3h.h>
#include <pxr/base/gf/vec4f.h>
#include <pxr/base/gf/vec2f.h>
#include <pxr/usd/usdGeom/primvar.h>
#include <pxr/usd/usdGeom/pointBased.h>
#include <pxr/usd/usdGeom/pointInstancer.h>
#include <pxr/base/vt/array.h>
#include <pxr/usd/usd/attribute.h>
#include <pxr/usd/usd/primRange.h>
#include <pxr/usd/usd/stage.h>
#include <pxr/usd/usd/relationship.h>
#include <pxr/usd/sdf/listOp.h>
#include <pxr/base/gf/vec3i.h>
#include <pxr/base/gf/vec4i.h>
#include <pxr/usd/usdGeom/metrics.h>
#include <pxr/usd/usdGeom/imageable.h>
#include <pxr/usd/usdGeom/xformCache.h>
#include <pxr/usd/usdPhysics/metrics.h>
#include <pxr/usd/usdShade/materialBindingAPI.h>
#include <pxr/usd/usdSkel/animMapper.h>
#include <pxr/usd/usdSkel/animQuery.h>
#include <pxr/usd/usdSkel/binding.h>
#include <pxr/usd/usdSkel/bindingAPI.h>
#include <pxr/usd/usdSkel/blendShapeQuery.h>
#include <pxr/usd/usdSkel/cache.h>
#include <pxr/usd/usdSkel/root.h>
#include <pxr/usd/usdSkel/skeletonQuery.h>
#include <pxr/usd/usdSkel/skinningQuery.h>
#include <pxr/usd/usdSkel/tokens.h>
#include <algorithm>
#include <cstring>
#include <iterator>
#include <map>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <memory>
#include <vector>

PXR_NAMESPACE_USING_DIRECTIVE

struct PrimRecord {
    UsdPrim prim;
    TfTokenVector schemas;
    TfTokenVector properties;
};

struct VorkUsdStage {
    UsdStageRefPtr stage;
    std::vector<PrimRecord> prims;
    size_t primary_count = 0;
    uint64_t admission_steps = 0;
    UsdTimeCode time = UsdTimeCode::Default();
    UsdGeomXformCache transforms;
    SdfLayerHandleVector layers;
    // Callers enumerate targets by ordinal; resolve a relationship once, not per ordinal.
    struct Targets {
        size_t prim = SIZE_MAX;
        TfToken relationship;
        bool resolved = false;
        SdfPathVector paths;
    };
    mutable Targets targets;
    // UsdSkel bindings of every SkelRoot a query has reached, by skinned prim.
    struct Skinned {
        // The bound Skeleton prim: an instance proxy keeps its own path, while
        // its query's prim is the prototype's.
        SdfPath path;
        UsdSkelSkeletonQuery skeleton;
        UsdSkelSkinningQuery skinning;
    };
    UsdSkelCache skel;
    std::unordered_set<SdfPath, SdfPath::Hash> skel_roots;
    std::unordered_map<SdfPath, Skinned, SdfPath::Hash> skinned;
    // Callers read one sub-shape at a time; compute a prim's shapes once.
    struct Shapes {
        size_t prim = SIZE_MAX;
        UsdSkelBlendShapeQuery query;
        std::vector<VtIntArray> indices;
        std::vector<VtVec3fArray> offsets, normals;
        std::vector<int32_t> kinds;
    };
    Shapes shapes;
};

static size_t copy_text(const std::string &value, char *out, size_t capacity) {
    const size_t size = value.size() + 1;
    if (out && capacity >= size) std::memcpy(out, value.c_str(), size);
    return size;
}

uint32_t vork_usd_abi(void) { return 8; }

namespace {
// Composed prims beneath a root, counting every instance proxy, and the bytes
// of their paths relative to that root. Saturates instead of wrapping.
struct Expansion {
    uint64_t prims = 0;
    uint64_t relative_bytes = 0;
};

uint64_t saturating_add(uint64_t a, uint64_t b) { return a > UINT64_MAX - b ? UINT64_MAX : a + b; }
uint64_t saturating_mul(uint64_t a, uint64_t b) { return a && b > UINT64_MAX / a ? UINT64_MAX : a * b; }

std::vector<SdfPath> prototype_targets(const UsdPrim &prim) {
    SdfPathVector paths;
    const UsdGeomPointInstancer instancer(prim);
    if (!instancer || !instancer.GetPrototypesRel().GetForwardedTargets(&paths)) return {};
    return paths;
}

// Counts what traversal with instance proxies retains, from the instance graph:
// each prototype is walked once, so nested instances cost their definitions,
// not their occurrences. It also records the point-instancer targets each
// prototype holds, so an occurrence's targets are known without expanding it.
class InstanceGraph {
public:
    InstanceGraph(Usd_PrimFlagsPredicate predicate, uint64_t &steps) : predicate_(predicate), steps_(steps) {}

    // Descendants of `prototype`, which itself is not counted.
    Expansion below(const UsdPrim &prototype) { return entry(prototype).expansion; }

    // Calls `emit` with the point-instancer targets inside one occurrence of
    // `prototype` placed at `occurrence`, as traversal with proxies forwards
    // them. Targets outside a prototype are the same for every occurrence, so
    // they are visited for its first occurrence only (`seen` holds prototypes
    // already visited); later occurrences visit only what maps per occurrence.
    template<typename Emit>
    void targets(const UsdPrim &prototype, const std::string &occurrence, const Emit &emit,
                 std::unordered_set<SdfPath, SdfPath::Hash> &seen) {
        const Entry &found = entry(prototype);
        if (!found.has_targets) return;
        const bool first = seen.insert(prototype.GetPath()).second;
        if (!first && found.inside.empty() && found.nested_inside.empty()) return;
        if (first) {
            for (const auto &target : found.outside) {
                ++steps_;
                emit(target);
            }
        }
        for (const auto &target : found.inside) {
            ++steps_;
            emit(SdfPath(occurrence + target));
        }
        for (const auto &nested : first ? found.nested : found.nested_inside) {
            ++steps_;
            targets(nested.prototype, occurrence + nested.path, emit, seen);
        }
    }

private:
    struct Nested { std::string path; UsdPrim prototype; };
    struct Entry {
        Expansion expansion;
        // Targets outside the prototype, the same for every occurrence.
        std::vector<SdfPath> outside;
        // Targets inside it, relative to it, as each occurrence maps them.
        std::vector<std::string> inside;
        // Nested instances holding targets, and those holding inside ones.
        std::vector<Nested> nested, nested_inside;
        bool has_targets = false;
    };

    const Entry &entry(const UsdPrim &prototype) {
        const auto key = prototype.GetPath();
        if (const auto found = memo_.find(key); found != memo_.end()) return found->second;
        Entry built;
        const std::string &root = key.GetString();
        auto range = UsdPrimRange(prototype, predicate_);
        for (auto it = std::next(range.begin()); it != range.end(); ++it) {
            ++steps_;
            const UsdPrim &prim = *it;
            const std::string relative = prim.GetPath().GetString().substr(root.size());
            built.expansion.prims = saturating_add(built.expansion.prims, 1);
            built.expansion.relative_bytes = saturating_add(built.expansion.relative_bytes, relative.size());
            for (const auto &target : prototype_targets(prim)) {
                ++steps_;
                if (target.HasPrefix(key)) built.inside.push_back(target.GetString().substr(root.size()));
                else built.outside.push_back(target);
            }
            if (!prim.IsInstance()) continue;
            const auto inner_prototype = prim.GetPrototype();
            const Entry &inner = entry(inner_prototype);
            built.expansion.prims = saturating_add(built.expansion.prims, inner.expansion.prims);
            built.expansion.relative_bytes = saturating_add(built.expansion.relative_bytes,
                saturating_add(saturating_mul(inner.expansion.prims, relative.size()), inner.expansion.relative_bytes));
            if (inner.has_targets) built.nested.push_back({relative, inner_prototype});
            if (!inner.inside.empty() || !inner.nested_inside.empty()) {
                built.nested_inside.push_back({relative, inner_prototype});
            }
        }
        built.has_targets = !built.outside.empty() || !built.inside.empty() || !built.nested.empty();
        return memo_.emplace(key, std::move(built)).first->second;
    }

    Usd_PrimFlagsPredicate predicate_;
    uint64_t &steps_;
    std::unordered_map<SdfPath, Entry, SdfPath::Hash> memo_;
};

// Truncates on a UTF-8 character boundary, so a cut message still decodes.
void write_error(const std::string &message, char *out, size_t capacity) {
    if (!out || !capacity) return;
    size_t size = std::min(message.size(), capacity - 1);
    while (size < message.size() && size && (static_cast<unsigned char>(message[size]) & 0xC0) == 0x80) --size;
    std::memcpy(out, message.data(), size);
    out[size] = 0;
}

// The prims the reader keeps: the default traversal with instance proxies,
// then every point-instancer prototype target beneath it, transitively, under
// the target predicate (prototypes may sit beneath an over).
//
// One walk both admits and keeps them. It runs twice over the same roots in the
// same order: first counting, where an instance is charged from the instance
// graph, then keeping, where the instance is expanded into its proxies. In both
// an instance's targets come from the graph. Every prim is charged before it
// is kept and is charged once, so admission sees exactly the set expansion
// keeps, and a refused stage keeps nothing. Each prim, target and queued root
// visited is counted as a step, so tests can bound the work without a clock.
class Retained {
public:
    Retained(VorkUsdStage &reader, const VorkUsdBudget &budget)
        : reader_(reader), budget_(budget),
          default_(UsdPrimDefaultPredicate),
          target_(UsdPrimIsActive && UsdPrimIsLoaded && !UsdPrimIsAbstract),
          in_default_(UsdTraverseInstanceProxies(default_)),
          default_graph_(default_, steps_), target_graph_(target_, steps_) {}

    // Empty on success; otherwise why the stage was refused.
    std::string collect() {
        // Both walks charge the same prims; the second refuses only if they ever disagree.
        const bool admitted = walk(false) && walk(true);
        reader_.admission_steps = steps_;
        return admitted ? std::string() : refusal();
    }

private:
    bool walk(bool keep) {
        keep_ = keep;
        total_ = {};
        instanced_prims_ = 0;
        largest_.clear();
        largest_prims_ = 0;
        walked_.clear();
        queue_.clear();
        queued_.clear();
        emitted_.clear();
        reader_.prims.clear();
        if (!walk_range(UsdPrimRange::Stage(reader_.stage, in_default_), nullptr, default_graph_, in_default_)) {
            return false;
        }
        reader_.primary_count = reader_.prims.size();
        const auto target = UsdTraverseInstanceProxies(target_);
        for (size_t i = 0; i < queue_.size(); ++i) {
            ++steps_;
            const auto root = reader_.stage->GetPrimAtPath(queue_[i]);
            if (!root || !target(root) || covered(root)) continue;
            Expansion &contribution = walked_[root.GetPath()];
            if (!walk_range(UsdPrimRange(root, target), &contribution, target_graph_, target,
                            in_default(root) ? &root : nullptr)) return false;
        }
        return true;
    }

    // A target already walked: itself, or beneath a walked target through
    // prims that pass the target predicate.
    bool covered(const UsdPrim &root) const {
        const auto in_target = UsdTraverseInstanceProxies(target_);
        for (UsdPrim prim = root; prim && !prim.IsPseudoRoot(); prim = prim.GetParent()) {
            if (walked_.count(prim.GetPath())) return true;
            if (!in_target(prim)) return false;
        }
        return false;
    }

    // Whether the default traversal keeps `root`.
    bool in_default(const UsdPrim &root) const {
        return reaches(reader_.stage->GetPseudoRoot().GetPath(), root, in_default_);
    }

    bool charge(Expansion &contribution, uint64_t prims, uint64_t bytes) {
        total_.prims = saturating_add(total_.prims, prims);
        total_.relative_bytes = saturating_add(total_.relative_bytes, bytes);
        contribution.prims = saturating_add(contribution.prims, prims);
        contribution.relative_bytes = saturating_add(contribution.relative_bytes, bytes);
        return total_.prims <= budget_.prims && total_.relative_bytes <= budget_.path_bytes;
    }

    bool charge_instance(Expansion &contribution, uint64_t prims, uint64_t bytes) {
        instanced_prims_ = saturating_add(instanced_prims_, prims);
        return charge(contribution, prims, bytes);
    }

    // Each target is queued once per pass.
    void enqueue(const SdfPath &target) {
        if (queued_.insert(target).second) queue_.push_back(target);
    }

    // A prim charged one by one: its own targets are queued; an instance's
    // proxies take theirs from the instance graph instead (see `expand`).
    void keep(const UsdPrim &prim, bool own_targets = true) {
        if (own_targets) {
            for (const auto &target : prototype_targets(prim)) {
                ++steps_;
                enqueue(target);
            }
        }
        if (!keep_) return;
        SdfTokenListOp schemas;
        prim.GetMetadata(TfToken("apiSchemas"), &schemas);
        reader_.prims.push_back({prim, schemas.GetAppliedItems(), prim.GetPropertyNames()});
    }

    // In a preorder range, all ancestors between the root and the current
    // prim have already been visited. Pruned branches have no later children.
    struct DefaultReach {
        size_t root_depth;
        std::vector<bool> reached;

        bool visit(const UsdPrim &prim, const Usd_PrimFlagsPredicate &predicate) {
            const size_t depth = prim.GetPath().GetPathElementCount() - root_depth;
            if (!depth) return true;
            reached.resize(depth - 1);
            const bool kept = (reached.empty() || reached.back()) && predicate(prim);
            reached.push_back(kept);
            return kept;
        }
    };

    // Charges and keeps a range. A target walk passes `walked`, its entry in
    // `walked_`, and `kept_root` when the default traversal kept its root: what
    // that traversal reached beneath it is passed over, and only what the
    // target predicate adds (prims beneath an over) is charged and kept.
    bool walk_range(UsdPrimRange range, Expansion *walked, InstanceGraph &graph,
                    const Usd_PrimFlagsPredicate &predicate, const UsdPrim *kept_root = nullptr) {
        Expansion unused;
        Expansion &contribution = walked ? *walked : unused;
        DefaultReach default_reach{kept_root ? kept_root->GetPath().GetPathElementCount() : 0u};
        for (auto it = range.begin(); it != range.end(); ++it) {
            ++steps_;
            const UsdPrim &prim = *it;
            const auto &path = prim.GetPath();
            // A target walked earlier is already charged and kept.
            if (const auto earlier = walked_.find(path); earlier != walked_.end() && &earlier->second != walked) {
                it.PruneChildren();
                continue;
            }
            const bool kept = kept_root && default_reach.visit(prim, in_default_);
            if (!kept) {
                if (!charge(contribution, 1, path.GetString().size())) return false;
                keep(prim);
            }
            if (!prim.IsInstance()) continue;
            it.PruneChildren();
            if (!expand(prim, contribution, graph, predicate, kept)) return false;
        }
        return true;
    }

    // Charges and keeps what an instance expands to under `predicate`, less
    // what is already kept: targets walked earlier inside it, and, when the
    // default traversal kept the instance, the expansion it kept.
    bool expand(const UsdPrim &instance, Expansion &contribution, InstanceGraph &graph,
                const Usd_PrimFlagsPredicate &predicate, bool kept) {
        const auto &path = instance.GetPath();
        const auto prototype = instance.GetPrototype();
        const Expansion inner = graph.below(prototype);
        const uint64_t bytes = path.GetString().size();
        const auto absolute = [&](const Expansion &e) {
            return Expansion{e.prims, saturating_add(saturating_mul(e.prims, bytes), e.relative_bytes)};
        };
        Expansion charged = absolute(inner);
        Expansion already = kept ? absolute(default_graph_.below(prototype)) : Expansion{};
        for (auto [begin, end] = SdfPathFindPrefixedRange(walked_.begin(), walked_.end(), path,
                 [](const auto &entry) -> const SdfPath & { return entry.first; });
             begin != end; ++begin) {
            if (begin->first == path || !reaches(path, reader_.stage->GetPrimAtPath(begin->first), predicate)) {
                continue;
            }
            already.prims = saturating_add(already.prims, begin->second.prims);
            already.relative_bytes = saturating_add(already.relative_bytes, begin->second.relative_bytes);
        }
        if (saturating_add(inner.prims, 1) > largest_prims_) {
            largest_prims_ = saturating_add(inner.prims, 1);
            largest_ = path.GetString();
        }
        if (!charge_instance(contribution, charged.prims - std::min(charged.prims, already.prims),
                    charged.relative_bytes - std::min(charged.relative_bytes, already.relative_bytes))) return false;
        // Both passes queue the expansion's targets from the graph, in the same order.
        graph.targets(prototype, path.GetString(), [&](const SdfPath &target) { enqueue(target); },
                      emitted_[&graph]);
        if (!keep_) return true;
        auto proxies = UsdPrimRange(instance, predicate);
        DefaultReach default_reach{path.GetPathElementCount()};
        for (auto it = std::next(proxies.begin()); it != proxies.end(); ++it) {
            ++steps_;
            if (walked_.count(it->GetPath())) {
                it.PruneChildren();
                continue;
            }
            if (!kept || !default_reach.visit(*it, in_default_)) keep(*it, false);
        }
        return true;
    }

    // Whether traversal from `ancestor` under `predicate` reaches `prim`:
    // every prim below `ancestor`, down to `prim`, passes.
    static bool reaches(const SdfPath &ancestor, UsdPrim prim, const Usd_PrimFlagsPredicate &predicate) {
        for (; prim && prim.GetPath() != ancestor; prim = prim.GetParent()) {
            if (!predicate(prim)) return false;
        }
        return true;
    }

    // Names the limit the composed stage exceeds; instances only when they make up most of it.
    std::string refusal() const {
        std::string message = total_.prims > budget_.prims
            ? "the composed stage has more than " + std::to_string(budget_.prims) + " prims"
            : "the composed stage has more than " + std::to_string(budget_.path_bytes) + " bytes of prim paths";
        if (instanced_prims_ <= total_.prims / 2) return message + "; split the asset";
        return message + " (instance " + largest_ + " alone expands to " + std::to_string(largest_prims_) +
            " prims); reduce instance nesting or split the asset";
    }

    VorkUsdStage &reader_;
    const VorkUsdBudget &budget_;
    // Declared before the graphs, which count into it.
    uint64_t steps_ = 0;
    Usd_PrimFlagsPredicate default_, target_, in_default_;
    InstanceGraph default_graph_, target_graph_;
    bool keep_ = false;
    Expansion total_;
    // Target roots walked so far, each with what its walk charged.
    std::map<SdfPath, Expansion> walked_;
    std::vector<SdfPath> queue_;
    std::unordered_set<SdfPath, SdfPath::Hash> queued_;
    // Per graph, prototypes whose outside targets this pass has queued.
    std::map<const InstanceGraph *, std::unordered_set<SdfPath, SdfPath::Hash>> emitted_;
    std::string largest_;
    uint64_t largest_prims_ = 0;
    // Prims charged from instance expansions, rather than one by one.
    uint64_t instanced_prims_ = 0;
};
}

VorkUsdStage *vork_usd_open(const char *path, const VorkUsdBudget *budget, char *error, size_t capacity) {
    write_error("", error, capacity);
    if (!path || !budget) return nullptr;
    try {
        auto reader = std::make_unique<VorkUsdStage>();
        reader->stage = UsdStage::Open(path, UsdStage::LoadAll);
        if (!reader->stage) return nullptr;
        if (const auto refusal = Retained(*reader, *budget).collect(); !refusal.empty()) {
            write_error(refusal, error, capacity);
            return nullptr;
        }
        reader->layers = reader->stage->GetUsedLayers();
        return reader.release();
    } catch (...) {
        return nullptr;
    }
}

void vork_usd_close(VorkUsdStage *stage) { delete stage; }

uint64_t vork_usd_admission_steps(const VorkUsdStage *stage) { return stage ? stage->admission_steps : 0; }

size_t vork_usd_prim_count(const VorkUsdStage *stage) {
    return stage ? stage->prims.size() : 0;
}

size_t vork_usd_prim_path(const VorkUsdStage *stage, size_t prim, char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size()) return 0;
    try {
        return copy_text(stage->prims[prim].prim.GetPath().GetString(), out, capacity);
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_schema(const VorkUsdStage *stage, size_t prim, size_t index, char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size()) return 0;
    const auto &schemas = stage->prims[prim].schemas;
    if (index >= schemas.size()) return 0;
    return copy_text(schemas[index].GetString(), out, capacity);
}

size_t vork_usd_property(const VorkUsdStage *stage, size_t prim, size_t index, char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size()) return 0;
    const auto &names = stage->prims[prim].properties;
    if (index >= names.size()) return 0;
    return copy_text(names[index].GetString(), out, capacity);
}

size_t vork_usd_target(const VorkUsdStage *stage, size_t prim, const char *relationship,
                       size_t index, char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size() || !relationship) return 0;
    try {
        auto &cache = stage->targets;
        const TfToken name(relationship);
        if (cache.prim != prim || cache.relationship != name) {
            cache.prim = prim;
            cache.relationship = name;
            cache.paths.clear();
            const auto rel = stage->prims[prim].prim.GetRelationship(name);
            cache.resolved = rel && rel.GetForwardedTargets(&cache.paths);
        }
        if (!cache.resolved || index >= cache.paths.size()) return 0;
        return copy_text(cache.paths[index].GetString(), out, capacity);
    } catch (...) {
        return 0;
    }
}

int vork_usd_number(const VorkUsdStage *stage, size_t prim, const char *attribute, double *value) {
    if (!stage || prim >= stage->prims.size() || !attribute || !value) return 0;
    try {
        const auto attr = stage->prims[prim].prim.GetAttribute(TfToken(attribute));
        VtValue raw;
        if (!attr || !attr.Get(&raw, stage->time)) return 0;
        if (raw.IsHolding<double>()) *value = raw.UncheckedGet<double>();
        else if (raw.IsHolding<float>()) *value = raw.UncheckedGet<float>();
        else if (raw.IsHolding<GfHalf>()) *value = raw.UncheckedGet<GfHalf>();
        else if (raw.IsHolding<int>()) *value = raw.UncheckedGet<int>();
        else if (raw.IsHolding<unsigned>()) *value = raw.UncheckedGet<unsigned>();
        else if (raw.IsHolding<bool>()) *value = raw.UncheckedGet<bool>();
        else return 0;
        return 1;
    } catch (...) {
        return 0;
    }
}

template<typename Element, typename Scalar, size_t Width>
static size_t copy_array(const VorkUsdStage *stage, size_t prim, const char *attribute,
                         Scalar *out, size_t capacity) {
    static_assert(sizeof(Element) == Width * sizeof(Scalar));
    constexpr size_t failed = SIZE_MAX - 1;
    if (!stage || prim >= stage->prims.size() || !attribute) return failed;
    try {
        const auto attr = stage->prims[prim].prim.GetAttribute(TfToken(attribute));
        if (!attr) return SIZE_MAX;
        TfErrorMark errors;
        // Read the composed value before checking its type. A schema can
        // declare the correct type even when a layer authored a different one.
        VtValue value;
        const bool read = attr.Get(&value, stage->time);
        if (!errors.IsClean()) {
            errors.Clear();
            return failed;
        }
        if (!read) return SIZE_MAX;
        if (!value.IsHolding<VtArray<Element>>()) {
            // Optional queries may ask for a different storage type than a
            // valid attribute declares. An opinion that violates its composed
            // declaration is a failed read.
            return value.GetType() == attr.GetTypeName().GetType() ? SIZE_MAX : failed;
        }
        const auto &values = value.UncheckedGet<VtArray<Element>>();
        if (values.size() > (SIZE_MAX - 2) / sizeof(Element)) return failed;
        const size_t count = values.size() * Width;
        if (out && capacity >= count && count) {
            std::memcpy(out, values.cdata(), values.size() * sizeof(Element));
        }
        return count;
    } catch (...) {
        return failed;
    }
}

size_t vork_usd_float3_array(const VorkUsdStage *stage, size_t prim, const char *attribute,
                             float *out, size_t capacity) {
    return copy_array<GfVec3f, float, 3>(stage, prim, attribute, out, capacity);
}

size_t vork_usd_int_array(const VorkUsdStage *stage, size_t prim, const char *attribute,
                          int32_t *out, size_t capacity) {
    return copy_array<int, int32_t, 1>(stage, prim, attribute, out, capacity);
}

int vork_usd_units(const VorkUsdStage *stage, VorkUsdUnits *out) {
    if (!stage || !out) return 0;
    try {
        *out = {UsdGeomGetStageMetersPerUnit(stage->stage),
                UsdPhysicsGetStageKilogramsPerUnit(stage->stage),
                stage->stage->GetTimeCodesPerSecond(),
                UsdGeomGetStageUpAxis(stage->stage) == UsdGeomTokens->z};
        return 1;
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_prim_type(const VorkUsdStage *stage, size_t prim, char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size()) return 0;
    try {
        return copy_text(stage->prims[prim].prim.GetTypeName().GetString(), out, capacity);
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_purpose(const VorkUsdStage *stage, size_t prim, char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size()) return 0;
    try {
        const UsdGeomImageable imageable(stage->prims[prim].prim);
        return imageable ? copy_text(imageable.ComputePurpose().GetString(), out, capacity) : 0;
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_material(const VorkUsdStage *stage, size_t prim, const char *purpose, char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size() || !purpose) return 0;
    try {
        const UsdShadeMaterialBindingAPI binding(stage->prims[prim].prim);
        const auto material = binding.ComputeBoundMaterial(TfToken(purpose));
        return material ? copy_text(material.GetPath().GetString(), out, capacity) : 0;
    } catch (...) {
        return 0;
    }
}

int vork_usd_world_transform(VorkUsdStage *stage, size_t prim, double out[16]) {
    if (!stage || prim >= stage->prims.size() || !out) return 0;
    try {
        stage->transforms.SetTime(stage->time);
        const auto matrix = stage->transforms.GetLocalToWorldTransform(stage->prims[prim].prim);
        std::memcpy(out, matrix.GetArray(), 16 * sizeof(double));
        return 1;
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_primary_count(const VorkUsdStage *stage) {
    return stage ? stage->primary_count : 0;
}

double vork_usd_start_time(const VorkUsdStage *stage) {
    return stage->stage->GetStartTimeCode();
}

void vork_usd_set_time(VorkUsdStage *stage, double time) {
    stage->time = UsdTimeCode(time);
}

size_t vork_usd_time_samples(const VorkUsdStage *stage, size_t prim, const char *attribute,
                             double *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size()) return SIZE_MAX;
    try {
        const auto &p = stage->prims[prim].prim;
        std::vector<double> times;
        if (attribute) {
            const auto attr = p.GetAttribute(TfToken(attribute));
            if (attr && !attr.GetTimeSamples(&times)) return SIZE_MAX;
        } else {
            const UsdGeomXformable xform(p);
            if (xform && !xform.GetTimeSamples(&times)) return SIZE_MAX;
        }
        if (out && capacity >= times.size() && !times.empty()) {
            std::memcpy(out, times.data(), times.size() * sizeof(double));
        }
        return times.size();
    } catch (...) {
        return SIZE_MAX;
    }
}

int vork_usd_local_transform(VorkUsdStage *stage, size_t prim, double out[16], int *reset) {
    if (!stage || prim >= stage->prims.size() || !out || !reset) return 0;
    try {
        bool resets_stack = false;
        GfMatrix4d matrix(1.);
        const UsdGeomXformable xform(stage->prims[prim].prim);
        if (xform && !xform.GetLocalTransformation(&matrix, &resets_stack, stage->time)) return 0;
        std::memcpy(out, matrix.GetArray(), 16 * sizeof(double));
        *reset = resets_stack;
        return 1;
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_prototype_path(const VorkUsdStage *stage, size_t prim, char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size()) return 0;
    try {
        const auto &p = stage->prims[prim].prim;
        // Only proxy descendants share authored values. Two instance roots can
        // share a prototype and still have different attributes on their roots.
        if (!p.IsInstanceProxy()) return 0;
        const auto prototype = p.GetPrimInPrototype();
        return prototype ? copy_text(prototype.GetPath().GetString(), out, capacity) : 0;
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_placements(const VorkUsdStage *stage, size_t prim, VorkUsdPlacement *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size()) return SIZE_MAX;
    try {
        const UsdGeomPointInstancer instancer(stage->prims[prim].prim);
        if (!instancer) return SIZE_MAX;
        VtIntArray indices;
        if (!instancer.GetProtoIndicesAttr().Get(&indices, stage->time)) return SIZE_MAX;
        const size_t count = indices.size();
        if (!out || capacity < count || count == 0) return count;
        VtInt64Array ids;
        instancer.GetIdsAttr().Get(&ids, stage->time);
        if (!ids.empty() && ids.size() != indices.size()) return SIZE_MAX;
        const auto mask = instancer.ComputeMaskAtTime(stage->time, ids.empty() ? nullptr : &ids);
        if (!mask.empty() && mask.size() != indices.size()) return SIZE_MAX;
        VtMatrix4dArray matrices;
        if (!instancer.ComputeInstanceTransformsAtTime(&matrices, stage->time, stage->time,
                UsdGeomPointInstancer::ExcludeProtoXform, UsdGeomPointInstancer::IgnoreMask)
            || matrices.size() != indices.size()) return SIZE_MAX;
        for (size_t i = 0; i < count; ++i) {
            std::memcpy(out[i].matrix, matrices[i].GetArray(), 16 * sizeof(double));
            out[i].id = ids.empty() ? static_cast<int64_t>(i) : ids[i];
            out[i].prototype = indices[i];
            out[i].visible = mask.empty() || mask[i];
        }
        return count;
    } catch (...) {
        return SIZE_MAX;
    }
}

size_t vork_usd_int3_array(const VorkUsdStage *stage, size_t prim, const char *attribute,
                           int32_t *out, size_t capacity) {
    return copy_array<GfVec3i, int32_t, 3>(stage, prim, attribute, out, capacity);
}

size_t vork_usd_int4_array(const VorkUsdStage *stage, size_t prim, const char *attribute,
                           int32_t *out, size_t capacity) {
    return copy_array<GfVec4i, int32_t, 4>(stage, prim, attribute, out, capacity);
}

size_t vork_usd_token(const VorkUsdStage *stage, size_t prim, const char *attribute, char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size() || !attribute) return 0;
    try {
        const auto attr = stage->prims[prim].prim.GetAttribute(TfToken(attribute));
        VtValue value;
        if (!attr || !attr.Get(&value, stage->time)) return 0;
        if (value.IsHolding<TfToken>()) return copy_text(value.UncheckedGet<TfToken>().GetString(), out, capacity);
        if (value.IsHolding<std::string>()) return copy_text(value.UncheckedGet<std::string>(), out, capacity);
        return 0;
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_connection(const VorkUsdStage *stage, size_t prim, const char *attribute, size_t index,
                           char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size() || !attribute) return 0;
    try {
        const auto attr = stage->prims[prim].prim.GetAttribute(TfToken(attribute));
        SdfPathVector paths;
        if (!attr || !attr.GetConnections(&paths) || index >= paths.size()) return 0;
        return copy_text(paths[index].GetString(), out, capacity);
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_asset_path(const VorkUsdStage *stage, size_t prim, const char *attribute,
                           char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size() || !attribute) return 0;
    try {
        const auto attr = stage->prims[prim].prim.GetAttribute(TfToken(attribute));
        SdfAssetPath value;
        if (!attr || !attr.Get(&value, stage->time)) return 0;
        return copy_text(value.GetAssetPath(), out, capacity);
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_packaged_asset_path(const VorkUsdStage *stage, size_t prim, const char *attribute,
                                   char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size() || !attribute) return 0;
    try {
        const auto attr = stage->prims[prim].prim.GetAttribute(TfToken(attribute));
        SdfAssetPath value;
        if (!attr || !attr.Get(&value, stage->time)) return 0;
        const auto &path = value.GetResolvedPath();
        if (!ArIsPackageRelativePath(path)) return 0;
        const auto outer = ArSplitPackageRelativePathOuter(path).first;
        if (std::none_of(stage->layers.begin(), stage->layers.end(), [&](const SdfLayerHandle &layer) {
                return ArSplitPackageRelativePathOuter(layer->GetRealPath()).first == outer;
            })) return 0;
        return copy_text(path, out, capacity);
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_packaged_asset_bytes(const char *path, uint8_t *out, size_t capacity) {
    try {
        if (!path || !ArIsPackageRelativePath(path)) return SIZE_MAX;
        const auto asset = ArGetResolver().OpenAsset(ArResolvedPath(path));
        if (!asset) return SIZE_MAX;
        const size_t size = asset->GetSize();
        if (!out) return size;
        if (capacity < size || asset->Read(out, size, 0) != size) return SIZE_MAX - 1;
        return size;
    } catch (...) {
        return SIZE_MAX - 1;
    }
}

size_t vork_usd_used_layer(const VorkUsdStage *stage, size_t index, char *out, size_t capacity) {
    if (!stage) return 0;
    try {
        for (const auto &layer : stage->layers) {
            if (layer->IsAnonymous()) continue;
            if (index-- == 0) return copy_text(layer->GetRealPath(), out, capacity);
        }
        return 0;
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_interpolation(const VorkUsdStage *stage, size_t prim, const char *attribute,
                              char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size() || !attribute) return 0;
    try {
        const auto &p = stage->prims[prim].prim;
        const auto attr = p.GetAttribute(TfToken(attribute));
        if (!attr) return 0;
        if (attr.GetName() == UsdGeomTokens->normals) {
            return copy_text(UsdGeomPointBased(p).GetNormalsInterpolation().GetString(), out, capacity);
        }
        const UsdGeomPrimvar var(attr);
        return var ? copy_text(var.GetInterpolation().GetString(), out, capacity) : 0;
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_vec3(const VorkUsdStage *stage, size_t prim, const char *attribute, float *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size() || !attribute) return SIZE_MAX;
    try {
        const auto attr = stage->prims[prim].prim.GetAttribute(TfToken(attribute));
        GfVec3f value;
        if (!attr || !attr.Get(&value, stage->time)) return SIZE_MAX;
        if (out && capacity >= 3) std::memcpy(out, value.data(), sizeof(value));
        return 3;
    } catch (...) {
        return SIZE_MAX;
    }
}

template <class Vec>
static size_t numeric_components(const Vec &value, double *out, size_t capacity) {
    const size_t count = Vec::dimension;
    if (out && capacity >= count) {
        for (size_t i = 0; i < count; ++i) out[i] = value[i];
    }
    return count;
}

size_t vork_usd_numeric_components(const VorkUsdStage *stage, size_t prim, const char *attribute,
                                   double *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size() || !attribute) return SIZE_MAX;
    try {
        const auto attr = stage->prims[prim].prim.GetAttribute(TfToken(attribute));
        VtValue value;
        if (!attr || !attr.Get(&value, stage->time)) return SIZE_MAX;
        if (value.IsHolding<GfVec2f>()) return numeric_components(value.UncheckedGet<GfVec2f>(), out, capacity);
        if (value.IsHolding<GfVec3d>()) return numeric_components(value.UncheckedGet<GfVec3d>(), out, capacity);
        if (value.IsHolding<GfVec3f>()) return numeric_components(value.UncheckedGet<GfVec3f>(), out, capacity);
        if (value.IsHolding<GfVec3h>()) return numeric_components(value.UncheckedGet<GfVec3h>(), out, capacity);
        if (value.IsHolding<GfVec4f>()) return numeric_components(value.UncheckedGet<GfVec4f>(), out, capacity);
        return SIZE_MAX;
    } catch (...) {
        return SIZE_MAX;
    }
}

size_t vork_usd_float2_array(const VorkUsdStage *stage, size_t prim, const char *attribute,
                             float *out, size_t capacity) {
    return copy_array<GfVec2f, float, 2>(stage, prim, attribute, out, capacity);
}

size_t vork_usd_float_array(const VorkUsdStage *stage, size_t prim, const char *attribute,
                            float *out, size_t capacity) {
    return copy_array<float, float, 1>(stage, prim, attribute, out, capacity);
}

size_t vork_usd_asset_anchor(const VorkUsdStage *stage, size_t prim, const char *attribute,
                             char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size() || !attribute) return 0;
    try {
        const auto attr = stage->prims[prim].prim.GetAttribute(TfToken(attribute));
        if (!attr) return 0;
        const auto source = attr.GetResolveInfo(stage->time).GetSource();
        for (const auto &spec : attr.GetPropertyStack(stage->time)) {
            if ((source == UsdResolveInfoSourceDefault && spec->HasInfo(SdfFieldKeys->Default)) ||
                ((source == UsdResolveInfoSourceTimeSamples || source == UsdResolveInfoSourceValueClips) &&
                 spec->GetLayer()->GetNumTimeSamplesForPath(spec->GetPath()) != 0)) {
                return copy_text(spec->GetLayer()->GetRealPath(), out, capacity);
            }
        }
        return 0;
    } catch (...) {
        return 0;
    }
}

int vork_usd_localize_layer(const char *copy, VorkUsdResolve resolve, void *context,
                            char *error, size_t capacity) {
    if (!copy || !resolve) return 0;
    write_error("", error, capacity);
    try {
        SdfLayerRefPtr layer;
        {
            TfErrorMark errors;
            layer = SdfLayer::FindOrOpen(copy);
            if (!layer && !errors.IsClean()) {
                // Sdf can post the same parse failure again with its source
                // position. Prefer that diagnostic when it is available.
                std::string identifier(copy);
#ifdef _WIN32
                std::replace(identifier.begin(), identifier.end(), '\\', '/');
#endif
                const auto located = std::find_if(errors.begin(), errors.end(), [&](const TfError &notice) {
                    return notice.GetCommentary().find(identifier) != std::string::npos;
                });
                const auto chosen = located == errors.end() ? errors.begin() : located;
                write_error(chosen->GetCommentary(), error, capacity);
                errors.Clear();
            }
        }
        if (!layer) return 0;
        // Packages are immutable. OpenUSD already resolves their member paths;
        // check the composition closure before allowing the stage to read it.
        if (layer->GetFileFormat()->IsPackage()) {
            ArResolverScopedCache cache;
            const auto package = ArSplitPackageRelativePathOuter(layer->GetRealPath()).first;
            std::vector<SdfLayerRefPtr> pending{layer};
            std::unordered_set<std::string> visited{layer->GetIdentifier()};
            while (!pending.empty()) {
                const auto current = pending.back();
                pending.pop_back();
                for (const auto &path : current->GetCompositionAssetDependencies()) {
                    if (path.empty()) continue;
                    const auto identifier = SdfComputeAssetPathRelativeToLayer(current, path);
                    if (!ArIsPackageRelativePath(identifier) ||
                        ArSplitPackageRelativePathOuter(identifier).first != package) {
                        write_error("USD package composition must use members of the same archive: " + path,
                                    error, capacity);
                        return 0;
                    }
                    if (visited.insert(identifier).second) {
                        const auto child = SdfLayer::FindOrOpen(identifier);
                        if (!child) {
                            write_error("could not open USD package member " + path, error, capacity);
                            return 0;
                        }
                        pending.push_back(child);
                    }
                }
            }
            return 1;
        }
        const auto dependencies = layer->GetCompositionAssetDependencies();
        for (const auto &path : dependencies) {
            if (path.empty()) continue; // Internal references already point into this layer.
            const size_t length = resolve(context, path.c_str(), nullptr, 0);
            if (!length) return 0;
            std::vector<char> target(length);
            if (resolve(context, path.c_str(), target.data(), length) != length) return 0;
            if (!layer->UpdateCompositionAssetDependency(path, target.data())) return 0;
        }
        return !layer->IsDirty() || layer->Save();
    } catch (...) {
        return 0;
    }
}

int vork_usd_authored(const VorkUsdStage *stage, size_t prim, const char *field) {
    if (!stage || prim >= stage->prims.size() || !field) return 0;
    try {
        const auto &p = stage->prims[prim].prim;
        const auto attr = p.GetAttribute(TfToken(field));
        if (attr) return attr.HasAuthoredValueOpinion();
        const auto rel = p.GetRelationship(TfToken(field));
        return rel && rel.HasAuthoredTargets();
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_field_type(const VorkUsdStage *stage, size_t prim, const char *field, char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size() || !field) return 0;
    try {
        const auto &p = stage->prims[prim].prim;
        const auto attr = p.GetAttribute(TfToken(field));
        if (attr) return copy_text(attr.GetTypeName().GetAsToken().GetString(), out, capacity);
        if (p.GetRelationship(TfToken(field))) return copy_text("rel", out, capacity);
        return 0;
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_token_item(const VorkUsdStage *stage, size_t prim, const char *field, size_t index, char *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size() || !field) return 0;
    try {
        const auto attr = stage->prims[prim].prim.GetAttribute(TfToken(field));
        VtTokenArray values;
        if (!attr || !attr.Get(&values, stage->time) || index >= values.size()) return 0;
        return copy_text(values[index].GetString(), out, capacity);
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_quat(const VorkUsdStage *stage, size_t prim, const char *field, float *out, size_t capacity) {
    if (!stage || prim >= stage->prims.size() || !field) return SIZE_MAX;
    try {
        const auto attr = stage->prims[prim].prim.GetAttribute(TfToken(field));
        GfQuatf value;
        if (!attr || !attr.Get(&value, stage->time)) return SIZE_MAX;
        if (out && capacity >= 4) {
            const auto v = value.GetImaginary();
            out[0] = v[0]; out[1] = v[1]; out[2] = v[2]; out[3] = value.GetReal();
        }
        return 4;
    } catch (...) {
        return SIZE_MAX;
    }
}

namespace {
// The binding OpenUSD resolves for `prim`, populating its SkelRoot on first use.
// Sets `root` when the prim lies beneath a SkelRoot.
const VorkUsdStage::Skinned *skel_binding(VorkUsdStage &stage, const UsdPrim &prim, bool &root) {
    UsdPrim scope = prim;
    while (scope && !scope.IsPseudoRoot() && !scope.IsA<UsdSkelRoot>()) scope = scope.GetParent();
    root = scope && !scope.IsPseudoRoot();
    if (!root) return nullptr;
    if (stage.skel_roots.insert(scope.GetPath()).second) {
        const UsdSkelRoot skel_root(scope);
        const auto predicate = UsdTraverseInstanceProxies();
        std::vector<UsdSkelBinding> bindings;
        if (stage.skel.Populate(skel_root, predicate) &&
            stage.skel.ComputeSkelBindings(skel_root, &bindings, predicate)) {
            for (const auto &binding : bindings) {
                const auto skeleton = stage.skel.GetSkelQuery(binding.GetSkeleton());
                const auto path = binding.GetSkeleton().GetPrim().GetPath();
                for (const auto &target : binding.GetSkinningTargets()) {
                    stage.skinned.emplace(target.GetPrim().GetPath(), VorkUsdStage::Skinned{path, skeleton, target});
                }
            }
        }
    }
    const auto found = stage.skinned.find(prim.GetPath());
    return found == stage.skinned.end() ? nullptr : &found->second;
}

const VorkUsdStage::Skinned *skinned(VorkUsdStage *stage, size_t prim) {
    if (!stage || prim >= stage->prims.size()) return nullptr;
    bool root = false;
    const auto *found = skel_binding(*stage, stage->prims[prim].prim, root);
    return found && found->skeleton && found->skinning ? found : nullptr;
}

UsdSkelSkeletonQuery skeleton_query(VorkUsdStage *stage, size_t prim) {
    if (!stage || prim >= stage->prims.size()) return {};
    const UsdSkelSkeleton skeleton(stage->prims[prim].prim);
    return skeleton ? stage->skel.GetSkelQuery(skeleton) : UsdSkelSkeletonQuery();
}

const VorkUsdStage::Shapes *shapes(VorkUsdStage *stage, size_t prim) {
    const auto *found = skinned(stage, prim);
    if (!found || !found->skinning.HasBlendShapes()) return nullptr;
    auto &cache = stage->shapes;
    if (cache.prim != prim) {
        cache = {};
        cache.query = UsdSkelBlendShapeQuery(UsdSkelBindingAPI(stage->prims[prim].prim));
        if (!cache.query) return nullptr;
        cache.indices = cache.query.ComputeBlendShapePointIndices();
        cache.offsets = cache.query.ComputeSubShapePointOffsets();
        cache.normals = cache.query.ComputeSubShapeNormalOffsets();
        // Fully weighting every target resolves each one to its primary sub-shape.
        const std::vector<float> ones(cache.query.GetNumBlendShapes(), 1.f);
        VtFloatArray weights;
        VtUIntArray targets, primaries;
        if (!cache.query.ComputeSubShapeWeights(ones, &weights, &targets, &primaries)) return nullptr;
        cache.kinds.assign(cache.query.GetNumSubShapes(), 0);
        for (size_t i = 0; i < cache.kinds.size(); ++i) {
            if (cache.query.GetInbetween(i)) cache.kinds[i] = 2;
        }
        for (const unsigned i : primaries) {
            if (i < cache.kinds.size()) cache.kinds[i] = 1;
        }
        cache.prim = prim;
    }
    return &cache;
}

template<typename T>
size_t copy_out(const T *values, size_t count, T *out, size_t capacity) {
    if (out && capacity >= count && count) std::memcpy(out, values, count * sizeof(T));
    return count;
}

size_t copy_matrices(const VtMatrix4dArray &matrices, double *out, size_t capacity) {
    static_assert(sizeof(GfMatrix4d) == 16 * sizeof(double));
    return copy_out(reinterpret_cast<const double *>(matrices.cdata()), matrices.size() * 16, out, capacity);
}
}

int vork_usd_skinning(VorkUsdStage *stage, size_t prim, VorkUsdSkinning *out) {
    if (!stage || prim >= stage->prims.size() || !out) return 0;
    try {
        const UsdPrim &source = stage->prims[prim].prim;
        bool root = false;
        const auto *found = skel_binding(*stage, source, root);
        if (!found || !found->skeleton || !found->skinning) {
            const UsdSkelBindingAPI binding(source);
            const auto indices = binding.GetJointIndicesAttr();
            const auto targets = binding.GetBlendShapeTargetsRel();
            if (!(indices && indices.HasAuthoredValue()) && !(targets && targets.HasAuthoredTargets())) return 0;
            if (!root) return -1;
            const auto skeleton = binding.GetInheritedSkeleton();
            if (!skeleton) return -2;
            if (!stage->skel.GetSkelQuery(skeleton)) return -3;
            return -4;
        }
        const auto &query = found->skinning;
        const GfMatrix4d bind = query.GetGeomBindTransform(stage->time);
        std::memcpy(out->geom_bind, bind.GetArray(), sizeof(out->geom_bind));
        out->influences = query.HasJointInfluences() ? query.GetNumInfluencesPerComponent() : 0;
        VtTokenArray order;
        out->joints = static_cast<int32_t>(query.GetJointOrder(&order) ? order.size()
                                                                       : found->skeleton.GetJointOrder().size());
        out->sub_shapes = 0;
        if (query.HasBlendShapes()) {
            const auto *cached = shapes(stage, prim);
            if (!cached) return -4;
            out->sub_shapes = static_cast<int32_t>(cached->kinds.size());
        }
        const TfToken method = query.GetSkinningMethod();
        out->method = method == UsdSkelTokens->classicLinear ? 0 : method == UsdSkelTokens->dualQuaternion ? 1 : -1;
        // UsdSkelSkinningQuery::GetTimeSamples reads absent joint primvars, which
        // throws for a prim with blend shapes only.
        const auto varies = [](const UsdAttribute &attr) { return attr && attr.GetNumTimeSamples() > 1; };
        out->varying = varies(query.GetJointIndicesPrimvar().GetAttr()) ||
                       varies(query.GetJointWeightsPrimvar().GetAttr()) ||
                       varies(query.GetGeomBindTransformAttr());
        return 1;
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_skinning_skeleton(VorkUsdStage *stage, size_t prim, char *out, size_t capacity) {
    try {
        const auto *found = skinned(stage, prim);
        return found ? copy_text(found->path.GetString(), out, capacity) : 0;
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_skinning_joints(VorkUsdStage *stage, size_t prim, int32_t *out, size_t capacity) {
    try {
        const auto *found = skinned(stage, prim);
        if (!found) return SIZE_MAX;
        const VtTokenArray skeleton = found->skeleton.GetJointOrder();
        VtTokenArray order;
        std::vector<int32_t> map;
        if (found->skinning.GetJointOrder(&order)) {
            std::unordered_map<TfToken, int32_t, TfToken::HashFunctor> index;
            for (size_t i = 0; i < skeleton.size(); ++i) index.emplace(skeleton[i], static_cast<int32_t>(i));
            for (const auto &joint : order) {
                const auto it = index.find(joint);
                map.push_back(it == index.end() ? -1 : it->second);
            }
        } else {
            for (size_t i = 0; i < skeleton.size(); ++i) map.push_back(static_cast<int32_t>(i));
        }
        return copy_out(map.data(), map.size(), out, capacity);
    } catch (...) {
        return SIZE_MAX;
    }
}

size_t vork_usd_skinning_influences(VorkUsdStage *stage, size_t prim, size_t points, VorkUsdInfluence *out,
                                    size_t capacity) {
    try {
        const auto *found = skinned(stage, prim);
        if (!found || !found->skinning.HasJointInfluences()) return SIZE_MAX;
        VtIntArray indices;
        VtFloatArray weights;
        if (!found->skinning.ComputeVaryingJointInfluences(points, &indices, &weights, stage->time) ||
            indices.size() != weights.size()) {
            return SIZE_MAX;
        }
        if (out && capacity >= indices.size()) {
            for (size_t i = 0; i < indices.size(); ++i) out[i] = {indices[i], weights[i]};
        }
        return indices.size();
    } catch (...) {
        return SIZE_MAX;
    }
}

size_t vork_usd_skinning_sub_shapes(VorkUsdStage *stage, size_t prim, VorkUsdSubShape *out, size_t capacity) {
    try {
        const auto *cached = shapes(stage, prim);
        if (!cached) return SIZE_MAX;
        const size_t count = cached->kinds.size();
        if (out && capacity >= count) {
            for (size_t i = 0; i < count; ++i) {
                float weight = static_cast<float>(cached->kinds[i] == 1);
                if (cached->kinds[i] == 2) cached->query.GetInbetween(i).GetWeight(&weight);
                out[i] = {static_cast<uint32_t>(cached->query.GetBlendShapeIndex(i)), cached->kinds[i], weight};
            }
        }
        return count;
    } catch (...) {
        return SIZE_MAX;
    }
}

size_t vork_usd_skinning_sub_shape_name(VorkUsdStage *stage, size_t prim, size_t sub_shape, char *out,
                                        size_t capacity) {
    try {
        const auto *cached = shapes(stage, prim);
        VtTokenArray order;
        if (!cached || sub_shape >= cached->kinds.size() ||
            !skinned(stage, prim)->skinning.GetBlendShapeOrder(&order)) {
            return 0;
        }
        const size_t shape = cached->query.GetBlendShapeIndex(sub_shape);
        if (shape >= order.size()) return 0;
        std::string name = order[shape].GetString();
        if (const auto inbetween = cached->query.GetInbetween(sub_shape)) {
            name += ":" + inbetween.GetAttr().GetBaseName().GetString();
        }
        return copy_text(name, out, capacity);
    } catch (...) {
        return 0;
    }
}

size_t vork_usd_skinning_offsets(VorkUsdStage *stage, size_t prim, size_t sub_shape, int kind, float *out,
                                 size_t capacity) {
    try {
        const auto *cached = shapes(stage, prim);
        const auto *offsets = !cached ? nullptr : kind == 0 ? &cached->offsets : kind == 1 ? &cached->normals : nullptr;
        if (!offsets || sub_shape >= offsets->size()) return SIZE_MAX;
        const auto &values = (*offsets)[sub_shape];
        return copy_out(reinterpret_cast<const float *>(values.cdata()), values.size() * 3, out, capacity);
    } catch (...) {
        return SIZE_MAX;
    }
}

size_t vork_usd_skinning_point_indices(VorkUsdStage *stage, size_t prim, size_t shape, int32_t *out,
                                       size_t capacity) {
    try {
        const auto *cached = shapes(stage, prim);
        if (!cached || shape >= cached->indices.size()) return SIZE_MAX;
        const auto &values = cached->indices[shape];
        return copy_out(values.cdata(), values.size(), out, capacity);
    } catch (...) {
        return SIZE_MAX;
    }
}

size_t vork_usd_skinning_weights(VorkUsdStage *stage, size_t prim, int kind, float *out, size_t capacity) {
    try {
        const auto *found = skinned(stage, prim);
        const auto *cached = shapes(stage, prim);
        const auto &mapper = found ? found->skinning.GetBlendShapeMapper() : UsdSkelAnimMapperRefPtr();
        if (!cached || !mapper || (kind != 0 && kind != 1)) return SIZE_MAX;
        VtFloatArray weights(cached->query.GetNumBlendShapes(), 0.f);
        const auto &anim = found->skeleton.GetAnimQuery();
        VtFloatArray source;
        if (anim && anim.ComputeBlendShapeWeights(&source, stage->time) && !mapper->Remap(source, &weights)) {
            return SIZE_MAX;
        }
        if (weights.size() != cached->query.GetNumBlendShapes()) return SIZE_MAX;
        if (kind == 1) {
            VtFloatArray sub;
            if (!cached->query.ComputeFlattenedSubShapeWeights(weights, &sub)) return SIZE_MAX;
            weights = sub;
        }
        return copy_out(weights.cdata(), weights.size(), out, capacity);
    } catch (...) {
        return SIZE_MAX;
    }
}

size_t vork_usd_skeleton_parents(VorkUsdStage *stage, size_t skeleton, int32_t *out, size_t capacity) {
    try {
        const auto query = skeleton_query(stage, skeleton);
        if (!query) return SIZE_MAX;
        const auto &topology = query.GetTopology();
        std::vector<int32_t> parents(topology.size());
        for (size_t i = 0; i < parents.size(); ++i) parents[i] = topology.GetParent(i);
        return copy_out(parents.data(), parents.size(), out, capacity);
    } catch (...) {
        return SIZE_MAX;
    }
}

size_t vork_usd_skeleton_transforms(VorkUsdStage *stage, size_t skeleton, int kind, double *out, size_t capacity) {
    try {
        const auto query = skeleton_query(stage, skeleton);
        VtMatrix4dArray matrices;
        if (!query || !(kind == 0 ? query.GetJointWorldBindTransforms(&matrices)
                        : kind == 1 && query.ComputeJointLocalTransforms(&matrices, stage->time))) {
            return SIZE_MAX;
        }
        return copy_matrices(matrices, out, capacity);
    } catch (...) {
        return SIZE_MAX;
    }
}

size_t vork_usd_skeleton_times(VorkUsdStage *stage, size_t skeleton, int kind, double *out, size_t capacity) {
    try {
        const auto query = skeleton_query(stage, skeleton);
        if (!query || (kind != 0 && kind != 1)) return SIZE_MAX;
        const auto &anim = query.GetAnimQuery();
        std::vector<double> times;
        if (anim && !(kind == 0 ? anim.GetJointTransformTimeSamples(&times)
                                : anim.GetBlendShapeWeightTimeSamples(&times))) {
            return SIZE_MAX;
        }
        return copy_out(times.data(), times.size(), out, capacity);
    } catch (...) {
        return SIZE_MAX;
    }
}
