// One lane. Publish the full row demand even when the tile arena is short.
struct Inputs {};
void compute(ComputeContext ctx, Inputs inputs) {
    uint count = 0;
    for (uint block = 0; block < blocks_count; ++block) {
        uint size = blocks_load(block);
        blocks_store(block, count);
        count += size;
    }
    required_store(0, count);
}
