struct BendConstraint {
 uint4 ids;
 float4 mass;
 float alpha,rest,lambda;
};
BendConstraint cloth_load_bend(uint k,float h) {
 BendConstraint c;
 c.ids=uint4(hinges_load(4*k),hinges_load(4*k+1),hinges_load(4*k+2),hinges_load(4*k+3));
 c.mass=float4(mass_load(c.ids.x),mass_load(c.ids.y),mass_load(c.ids.z),mass_load(c.ids.w));
 c.alpha=bend_compliance_load(k)/(h*h);c.rest=bend_rest_load(k);c.lambda=bend_lambda_load(k);
 return c;
}
void cloth_project_bend(inout BendConstraint constraint, float h, float rate) {
 uint a=constraint.ids.x,b=constraint.ids.y,c=constraint.ids.z,d=constraint.ids.w;
 float3 e=p_load(b)-p_load(a),u=p_load(c)-p_load(a),v=p_load(d)-p_load(a);
 float3 n1=cross(e,u),n2=cross(v,e);float e2=dot(e,e),n12=dot(n1,n1),n22=dot(n2,n2);
 if(e2<=1e-12*max(dot(u,u),dot(v,v))||n12<=1e-12*e2*dot(u,u)||n22<=1e-12*e2*dot(v,v))return;
 float el=sqrt(e2),normal_product=n12*n22;
 float cosine=normal_product>0&&isfinite(normal_product)?dot(n1,n2)/sqrt(normal_product):dot(n1/sqrt(n12),n2/sqrt(n22));
 float angle=atan2(dot(cross(n1/sqrt(n12),n2/sqrt(n22)),e/el),cosine);
 float error=angle-constraint.rest;error-=6.28318530718*floor((error+3.14159265359)/6.28318530718);
 float3 gc=-el*n1/n12,gd=-el*n2/n22;float tc=dot(u,e)/e2,td=dot(v,e)/e2;
 float3 ga=-(1-tc)*gc-(1-td)*gd,gb=-tc*gc-td*gd;
 float wa=constraint.mass.x,wb=constraint.mass.y,wc=constraint.mass.z,wd=constraint.mass.w,alpha=constraint.alpha;
 float den=wa*dot(ga,ga)+wb*dot(gb,gb)+wc*dot(gc,gc)+wd*dot(gd,gd)+alpha;
 if(den<=0)return;
 float dl=(-error-alpha*constraint.lambda)/den;
#ifdef SOFT_RATE_DAMPING
 if(rate>0) {
     float3 oldE=old_load(b)-old_load(a);
     float3 oldN1=cross(oldE,old_load(c)-old_load(a));
     float3 oldN2=cross(old_load(d)-old_load(a),oldE);
     if(dot(oldE,oldE)>0 && dot(oldN1,oldN1)>0 && dot(oldN2,oldN2)>0) {
         float oldAngle=atan2(dot(cross(oldN1,oldN2),normalize(oldE)),dot(oldN1,oldN2));
         float change=angle-oldAngle;
         change-=6.28318530718*floor((change+3.14159265359)/6.28318530718);
         dl=soft_multiplier(error,change,constraint.lambda,alpha,den-alpha,h,rate);
     }
 }
#endif
 constraint.lambda+=dl;
 p_store(a,p_load(a)+wa*dl*ga);p_store(b,p_load(b)+wb*dl*gb);p_store(c,p_load(c)+wc*dl*gc);p_store(d,p_load(d)+wd*dl*gd);
}
void cloth_bend(uint k,float h,float rate=0) {
 var constraint=cloth_load_bend(k,h);
 cloth_project_bend(constraint,h,rate);
 bend_lambda_store(k,constraint.lambda);
}
