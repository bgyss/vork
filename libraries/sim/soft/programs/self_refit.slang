struct Inputs {};
#define CLOTH_FACES (triangles_count / 3u)
#define SELF_LEAVES (self_lo_count / 2u)
#define CLOTH_SKIP_GENERATE
#define CLOTH_SKIP_SOLVE
#include "sim/soft/self.slang"
void compute(ComputeContext ctx, Inputs inputs) {
    cloth_self_refit(ctx.id.x);
}
