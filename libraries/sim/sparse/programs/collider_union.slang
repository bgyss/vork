// One dispatch per dependency level, from leaf parents to the root.
struct Inputs { uint offset; };
void compute(ComputeContext tick,Inputs i) {
    uint node=refit_order_load(i.offset+tick.id.x);
    uint left=node+1u,right=nodes_load(left).z;
    lower_store(node,min(lower_load(left),lower_load(right)));
    upper_store(node,max(upper_load(left),upper_load(right)));
}
