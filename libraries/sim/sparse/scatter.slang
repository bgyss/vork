// One lane per coarse cell in x-contiguous order. A row always owns 8^3 sites,
// including padding in a clipped edge tile. keys is one word per admitted row.
struct Inputs {};
void compute(ComputeContext ctx, Inputs inputs) {
    uint key = ctx.id.x;
    uint rank = page_load(key);
    if (rank == 0xffffffffu) return;
    uint row = blocks_load(key / 256u) + rank;
    // Init keeps seed counts visible on retry. Its generated store still
    // checks the admitted span, including any rows that init requested.
    if (ctx.dt > 0. && row >= keys_count) {
        page_store(key, 0xffffffffu);
        return;
    }
    page_store(key, row);
    keys_store(row, key);
}
