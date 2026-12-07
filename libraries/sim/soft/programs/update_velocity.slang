struct Inputs {}; void compute(ComputeContext c,Inputs i){uint k=c.id.x;velocity_store(k,(p_load(k)-old_load(k)-split_shift_load(k))/c.dt);}
