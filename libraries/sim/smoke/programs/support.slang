// One invocation per coarse coordinate. Preserve the old directory until all
// departures have read their donors. The mask is rebuilt before marking halos.
struct Inputs { uint full_domain; };
void compute(ComputeContext tick, Inputs i) {
    uint key = tick.id.x;
    old_page_store(key, tick.dt > 0. ? page_load(key) : 0xffffffffu);
    support_store(key, i.full_domain);
}
