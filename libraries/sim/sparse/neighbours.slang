#include "sim/sparse/grid.slang"
// Dispatch over the same coarse keys as scatter, after its barrier. The page
// buffer has tile-grid dimensions. The row arena owns six u32s per live key.
struct Inputs {};
void compute(ComputeContext ctx, Inputs inputs) {
    uint key = ctx.id.x;
    uint row = page_load(key);
    if (row == 0xffffffffu) return;
    uint3 dims = page_dims;
    uint plane = dims.x * dims.y;
    uint3 p = sparse_tile_coord(key, dims);
    uint3 stride = uint3(1, dims.x, plane);
    for (uint axis = 0; axis < 3; ++axis) {
        uint slot = row * 6 + axis * 2;
        uint low = 0xffffffffu;
        uint high = 0xffffffffu;
        if (p[axis] > 0) low = page_load(key - stride[axis]);
        if (p[axis] + 1 < dims[axis]) high = page_load(key + stride[axis]);
        neighbours_store(slot, low);
        neighbours_store(slot + 1, high);
    }
}
