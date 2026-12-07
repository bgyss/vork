struct Inputs {};
void compute(ComputeContext ctx, Inputs inputs) {
    if (step_fraction_load(0) != 0 && batches_load(0) == 0) tet_lambda_store(ctx.id.x, float2(0));
}
