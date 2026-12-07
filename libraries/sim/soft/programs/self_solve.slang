struct Inputs {};
void compute(ComputeContext ctx,Inputs inputs) {
    uint i=ctx.id.x, count=contact_count_load(i);
    if (count==0) return;
    float3 total=0;
    for (uint j=0;j<count;++j) {
        uint row=contact_start_load(i)+j;
        uint4 id=contact_ids_load(row);
        float4 w=contact_weights_load(row),plane=contact_plane_load(row);
        float3 separation=0;
        float den=0, own=0;
        uint multiplicity=1;
        for(uint k=0;k<4;++k) {
            separation+=w[k]*snapshot_load(id[k]);
            float m=mass_load(id[k]);
            den+=m*w[k]*w[k];
            if(w[k]!=0 && m>0) multiplicity=max(multiplicity,contact_count_load(id[k]));
            if(id[k]==i) own+=w[k];
        }
        if(den==0) continue;
        float lambda=contact_lambda_load(row);
        float gap=dot(separation,plane.xyz)-plane.w;
        // All incidences use the same snapshot and relaxation, so their
        // impulses sum to zero even for unequal vertex contact counts.
        float change=max(-lambda,-gap/den)/float(multiplicity);
        contact_lambda_store(row,lambda+change);
        total+=own*change*plane.xyz;
    }
    p_store(i,snapshot_load(i)+mass_load(i)*total);
}
