struct Inputs {};
void compute(ComputeContext ctx, Inputs inputs) {
    if(step_fraction_load(0)==0) return;
    uint i=ctx.id.x,start=contact_offsets_load(i),end=contact_offsets_load(i+1);
    uint count=0;
    for(uint j=start;j<end;++j) {
        uint row=contact_rows_load(j);
        if(any(collider_plane_load(row).xyz!=0)) {
            active_contact_rows_store(start+count,row);
            ++count;
        }
    }
    active_contact_count_store(i,count);
}
