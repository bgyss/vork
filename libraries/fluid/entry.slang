// The entry every fluid module defines when included. The module first lists
// its passes once, as FLUID_PASSES(PASS) of PASS(stage, function) entries, and
// every way of choosing a pass reads that one table:
// - vork.fluid.build writes #define FLUID_PASS fluid_<pass> before the include.
//   Only that pass is reachable, so the driver compiles only its code. A name
//   outside the module's table does not compile.
// - A module with one pass runs it when the wrapper names none, whatever the
//   wrapper's Inputs declare (include-only wrappers written before 0.9).
// - Wrappers written for 0.4.0 to 0.8.0 declare struct Inputs {int stage=0;}
//   and choose by stage number at run time. FluidStage lists the numbers the
//   table defines; vork refuses any other stage when it loads the scene.
#define FLUID_PASS_ENUM(stage, pass) pass = stage,
#define FLUID_PASS_COUNT(stage, pass) +1
#define FLUID_PASS_CALL(stage, pass) pass(ctx);
#define FLUID_PASS_CASE(stage, pass) case stage: pass(ctx); return;
enum FluidPass { FLUID_PASSES(FLUID_PASS_ENUM) };
#ifdef FLUID_PASS
static const FluidPass fluid_selected_pass = FluidPass.FLUID_PASS;
void compute(ComputeContext ctx,Inputs inputs) {FLUID_PASS(ctx);}
#elif (0 FLUID_PASSES(FLUID_PASS_COUNT)) == 1
void compute(ComputeContext ctx,Inputs inputs) {FLUID_PASSES(FLUID_PASS_CALL)}
#else
enum FluidStage { FLUID_PASSES(FLUID_PASS_ENUM) };
void compute(ComputeContext ctx,Inputs inputs) {switch(inputs.stage) {FLUID_PASSES(FLUID_PASS_CASE)}}
#endif
