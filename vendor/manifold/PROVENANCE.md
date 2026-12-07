Manifold v3.5.5, revision 32271a1a999ce721ffaf5ab10e9746ceeb696547,
from https://github.com/elalish/manifold. The native directory contains upstream
src, include and bindings/c, excluding the Clipper2 implementation. Sources
and C headers are from the same revision. The Rust build compiles the C++17
static library directly using the target C++ compiler selected by cc.

Equivalent upstream options are MANIFOLD_PAR=OFF, MANIFOLD_CBIND=ON,
MANIFOLD_CROSS_SECTION=ON and MANIFOLD_CROSS_SECTION_BACKEND=boolean2.
The upstream C API compiles CrossSection entry points in the same binding.
The boolean2 backend at this pin is a stub for 2D operations. The Rust API
uses the separate 3D manifold implementation. No FetchContent, TBB, Clipper2,
Assimp, Tracy, Python or JS bindings are used.

The source licence is Apache-2.0 with embedded notices in svd.h,
disjoint_sets.h, tri_dist.h, quickhull.{cpp,h}, math.h, linalg.h and
cross_section.h. LICENSE-PhysX reproduces the BSD terms referenced in
tri_dist.h (https://github.com/NVIDIA-Omniverse/PhysX/blob/main/LICENSE.md).
The notice generator includes both standalone licences and native headers.

Vork supplies a scoped host allocator for the planar triangulator and solid
ingest. Allocation requests include the STL implementation’s actual rebound
node and bucket types. The bridge writes triangles into caller-owned storage
and transfers the live charge of an imported solid to its caller.
