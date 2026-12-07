// Green strain in a rest-space orthonormal tangent frame. Trace, difference
// and engineering shear diagonalize the isotropic plane-stress energy.
// Their compliances are 2/(A D (1+nu)), 2/(A D (1-nu)), and 1/(A G t).
void soft_project_membrane(uint k,float h,float rate) {
    uint3 id=membrane_load(k);
    float4 b=membrane_gradient_load(k);
    float3 w=float3(mass_load(id.x),mass_load(id.y),mass_load(id.z));
    float3 compliance=membrane_compliance_load(k)/(h*h);
    float3 lambda=membrane_lambda_load(k);
    float3 x=p_load(id.x),y=p_load(id.y),z=p_load(id.z);
    float3 oldY = old_load(id.y)-old_load(id.x), oldZ = old_load(id.z)-old_load(id.x);
    float3 oldU = oldY*b.x+oldZ*b.z, oldV = oldY*b.y+oldZ*b.w;
    float oldEu = (dot(oldU,oldU)-1)*0.5, oldEv = (dot(oldV,oldV)-1)*0.5;
    float3 oldC = float3(oldEu+oldEv, oldEu-oldEv, dot(oldU,oldV));
    for(uint mode=0;mode<3;++mode) {
        float3 u=(y-x)*b.x+(z-x)*b.z;
        float3 v=(y-x)*b.y+(z-x)*b.w;
        float eu=(dot(u,u)-1)*0.5,ev=(dot(v,v)-1)*0.5;
        float C=mode==0?eu+ev:mode==1?eu-ev:dot(u,v);
        float3 du=mode==2?v:u,dv=mode==2?u:mode==1?-v:v;
        float3 gy=b.x*du+b.y*dv,gz=b.z*du+b.w*dv,gx=-gy-gz;
        float inverseMass=dot(w,float3(dot(gx,gx),dot(gy,gy),dot(gz,gz)));
        float dl=soft_multiplier(C,C-oldC[mode],lambda[mode],compliance[mode],inverseMass,h,rate);
        lambda[mode]+=dl;
        x+=w.x*dl*gx;y+=w.y*dl*gy;z+=w.z*dl*gz;
    }
    p_store(id.x,x);p_store(id.y,y);p_store(id.z,z);
    membrane_lambda_store(k,lambda);
}
