struct Inputs {float4 row0; float4 row1; float4 row2;};
void compute(ComputeContext ctx, Inputs inputs) {
    uint i=ctx.id.x;
    uint3 id=ids_load(i);
    float3 a=boundary_load(id.x),b=boundary_load(id.y),c=boundary_load(id.z);
    float3 w=weights_load(i),p=w.x*a+w.y*b+w.z*c;
    float3 offset=offset_load(i);
    if(any(offset!=0)) {
        float3 e=b-a, n=cross(e,c-a);
        if(dot(e,e)>0 && dot(n,n)>0) {
            e=normalize(e); n=normalize(n);
            p+=offset.x*e+offset.y*cross(n,e)+offset.z*n;
        }
    }
    float4 q=float4(p,1);
    position_store(i,float3(dot(inputs.row0,q),dot(inputs.row1,q),dot(inputs.row2,q)));
}
