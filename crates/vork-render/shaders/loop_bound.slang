// Bounded kernel loops: one mechanism for every candidate, march or walk loop
// whose trip count the GPU compiler cannot prove. The loop keeps its unsigned
// induction variable in its own header and tests it first in its body:
//
//     for(uint trips=0u;query.Proceed();trips++) {
//         if(loop_exhausted(trips,REG_RAY_QUERY_CANDIDATE_ALLOWANCE,REG_LOOP_SITE_...)) break;
//
// `limit` iterations run in full; entering iteration limit+1 records
// REG_LOOP_EXHAUSTED and the site (vork-slang LOOP_SITES names it) and the caller
// takes its failure path. A normal exit touches no atomic, and the loop
// condition is evaluated once per iteration as before (Proceed is never called
// again to decide exhaustion). The host refuses the frame by the loop's name.
//
// A bound is required even where the loop always finishes: Apple's M2 compiler
// (macOS 26) turned the unbounded GI candidate walks over a cutout program into
// a dispatch that ran ~40 minutes (the masked-cutout regression scene at std/final), and the
// bounded form finishes in milliseconds without ever reaching the bound.
import vork_constants;
import material_bindings;

[ForceInline]
public bool loop_exhausted(uint trips,uint limit,uint site) {
    if(trips<limit) return false;
    loop_report(site);
    return true;
}

// The record alone, for a loop in a module without the diagnostics binding
// (implicit_grid.slang): the loop tests its limit in its header the same way,
// returns exhausted, and its caller reports the site here.
[ForceInline]
public void loop_report(uint site) {
    InterlockedMax(shader_errors[0],REG_LOOP_EXHAUSTED);
    InterlockedMax(shader_errors[REG_LOOP_SITE_WORD],site);
}
