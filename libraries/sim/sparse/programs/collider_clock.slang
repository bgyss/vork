// This ledger is an ordinary retained solver column. A rejected attempt
// restores the count with the other state, including across seek or growth.
struct Inputs { uint display_frame; };
void compute(ComputeContext tick,Inputs i) {
    any_jump_store(0,0u);
    uint previous=budget_load(0);
    uint used=tick.dt>0. && previous==i.display_frame ? budget_load(1) : 0u;
    budget_store(0,i.display_frame);
    budget_store(1,used+uint(tick.dt>0.));
}
