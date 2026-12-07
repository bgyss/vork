#include "terrain_stages.cpp"

extern "C" void vork_terrain_host(
    uint32_t columns, uint32_t rows, size_t steps, float rain, float spacing, float repose,
    float* ground, float* fluid, float* pipes, float* scratch, float* slide,
    double* reference, double* beds, uint32_t layers, bool wet
) {
    Params_0 params{columns, rows, layers, rain, spacing, repose, {}, 1};
    const size_t cells = size_t(columns) * rows;
    using Cell = Vector<float, 4>;
    using Bed = Vector<double, 2>;
    static_assert(sizeof(Cell) == 4 * sizeof(float) && alignof(Cell) == alignof(float));
    static_assert(sizeof(Bed) == 2 * sizeof(double) && alignof(Bed) == alignof(double));
    GlobalParams_0 state{
        &params,
        {reinterpret_cast<Cell*>(ground), cells},
        {reinterpret_cast<Cell*>(fluid), wet ? cells : 0},
        {reinterpret_cast<Cell*>(pipes), wet ? cells : 0},
        {reinterpret_cast<Cell*>(scratch), cells},
        {reinterpret_cast<Cell*>(slide), cells},
        {reinterpret_cast<Bed*>(reference), cells},
        {reinterpret_cast<Bed*>(beds), size_t(layers) + 1}
    };
    // Each stage reads the previous stage's whole grid, as on the GPU.
    ComputeVaryingInput dispatch{{0, 0, 0}, {(columns + 7) / 8, (rows + 7) / 8, 1}};
    for (size_t step = 0; step < steps; ++step) {
        if (wet) {
            outflux(&dispatch, nullptr, &state);
            exchange(&dispatch, nullptr, &state);
            gather(&dispatch, nullptr, &state);
        }
        weather(&dispatch, nullptr, &state);
        slump(&dispatch, nullptr, &state);
    }
}
