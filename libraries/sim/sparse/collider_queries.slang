#ifndef VORK_SPARSE_COLLIDER_QUERIES
#define VORK_SPARSE_COLLIDER_QUERIES
// Evaluate the determinant once in canonical endpoint order. Even when a
// backend contracts multiply-subtract, reversing an edge negates its value.
float sparse_edge(float2 a,float2 b) {
    bool reverse=a.x>b.x || (a.x==b.x && a.y>b.y);
    float2 lo=reverse?b:a, hi=reverse?a:b;
    float determinant=lo.x*hi.y-lo.y*hi.x;
    return reverse ? -determinant : determinant;
}
bool sparse_accepts_edge(float value,float2 direction) {
    return value>0. || (value==0. && (direction.y>0. || (direction.y==0. && direction.x<0.)));
}
// The +x centre ray and the three negative-axis cut-face projections use
// these same swept bounds for every cell in the query tile.
bool sparse_boundary_candidate(float3 centre,float3 cell,float3 lo,float3 hi) {
    bool3 overlap=(lo<=centre+.5*cell) & (hi>=centre-.5*cell);
    return (overlap.y && overlap.z)
        || (overlap.x && overlap.z && lo.y<=centre.y+.5*cell.y)
        || (overlap.x && overlap.y && lo.z<=centre.z+.5*cell.z);
}
#ifdef SPARSE_BOUNDARY_BVH
bool sparse_next_boundary_leaf(inout uint index,float3 centre,float3 cell,out uint2 range) {
    range=0u;
    while(index<nodes_count) {
        uint3 node=nodes_load(index);
        bool keep=sparse_boundary_candidate(centre,cell,lower_load(index),upper_load(index));
        index=keep ? index+1u : node.z;
        if(keep && index==node.z) {range=node.xy;return true;}
    }
    return false;
}
#endif
#endif
