// Keep source triangles distinct even when adjacent patches are coplanar.
// The pinned C API can read face IDs, but its MeshGL64 constructor cannot set them.
#include "native/bindings/c/conv.h"
#include <numeric>

extern "C" uint32_t vork_manifold_tag_faces(ManifoldMeshGL64* handle) {
  auto& mesh = *from_c(handle);
  const uint32_t id = Manifold::ReserveIDs(1);
  mesh.runOriginalID = {id};
  mesh.runIndex = {0, mesh.triVerts.size()};
  mesh.faceID.resize(mesh.NumTri());
  std::iota(mesh.faceID.begin(), mesh.faceID.end(), uint64_t{0});
  return id;
}

// Import and tag in one scope so temporary arrays and handles unwind together.
extern "C" int vork_import_in(void* owner, bool (*acquire)(void*, size_t),
                              void (*release)(void*, size_t), const double* positions,
                              size_t points, const uint64_t* indices, size_t faces,
                              ManifoldManifold** out, uint32_t* source) noexcept {
  manifold::host::Scope scope(owner, acquire, release);
  try {
    MeshGL64 mesh;
    mesh.vertProperties.assign(positions, positions + 3 * points);
    mesh.triVerts.assign(indices, indices + 3 * faces);
    *source = vork_manifold_tag_faces(to_c(&mesh));
    auto alloc = manifold::host::Allocator<Manifold>{};
    auto solid = alloc.allocate(1);
    try { new (solid) Manifold(mesh); }
    catch (...) { alloc.deallocate(solid, 1); throw; }
    *out = to_c(solid);
    return 0;
  } catch (const std::bad_alloc&) { return 1; }
    catch (...) { return 2; }
}

// Simplify a boundary at the resolution binary32 has at its extent. An edge
// or triangle height below one f32 spacing there cannot be stored: rounding
// each point by up to half a unit in the last place collapses or folds it.
// Manifold's simplification removes such features (short-edge collapse,
// degenerate swap) up to its epsilon; stating that spacing as the epsilon
// lets it collapse any vertex, not only those a boolean created. Each
// surviving triangle keeps its face ID.
#include "native/src/impl.h"
extern "C" int vork_pack(ManifoldMeshGL64* handle, ManifoldManifold** out) noexcept {
  try {
    using manifold::Manifold;
    auto impl = std::make_shared<Manifold::Impl>(*from_c(handle));
    if (impl->status_ == Manifold::Error::NoError) {
      const double spacing = std::numeric_limits<float>::epsilon() * impl->bBox_.Scale();
      impl->epsilon_ = std::max(impl->epsilon_, spacing);
      impl->tolerance_ = std::max(impl->tolerance_, spacing);
      impl->SetNormalsAndCoplanar();
      impl->SimplifyTopology();
      impl->SortGeometry();
    }
    *out = to_c(new Manifold(Manifold::FromImpl(std::move(impl))));
    return 0;
  } catch (const std::bad_alloc&) { return 1; }
    catch (...) { return 2; }
}
