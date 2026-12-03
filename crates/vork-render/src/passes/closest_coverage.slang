import vork_prelude;
import hit_geometry;
import vork_constants;
import vork_ray_alpha;
// The native triangle callback supplies candidate inputs in this order.
RWStructuredBuffer<uint> coverage_io : register(u29);
[shader("compute")][numthreads(1,1,1)]
void path_coverage() {
    let hit=RayIntersection(coverage_io[0],coverage_io[1],coverage_io[2],float2(asfloat(coverage_io[3]),asfloat(coverage_io[4])));
    if (path_words[hit.instance_index*REG_RAY_SLOT_WORDS]==REG_RAY_NO_ALPHA) {
        coverage_io[0]=1u;
        return;
    }
    let direction=float3(asfloat(coverage_io[5]),asfloat(coverage_io[6]),asfloat(coverage_io[7]));
    let pixel=float2(asfloat(coverage_io[8]),asfloat(coverage_io[9]));
    float3x4 inverse;
    [unroll] for(uint row=0;row<3;++row)
        [unroll] for(uint col=0;col<4;++col) inverse[row][col]=asfloat(coverage_io[10+4*row+col]);
    vork_path_wavelength=asfloat(coverage_io[22]);
    let g=PathGeometry(path_words,staged_hit_buffers);
    coverage_io[0]=uint(candidate_coverage<Programs,PathGeometry>(g,path_words,hit,inverse,direction,pixel)>0.);
}
