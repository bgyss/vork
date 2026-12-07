struct Inputs {};
void compute(ComputeContext ctx, Inputs inputs) {
    snapshot_store(ctx.id.x,p_load(ctx.id.x));
}
