// Original XPBD cloth. Configuration, typed buffers and callbacks precede this include.
// Numerical predicates are dimensionless: divide by the matching power of a
// local edge length (rest length for stretch), or fabric thickness for contact gaps.
// SELF_MARGIN/3 is that thickness, available even without a body collider.
// Written as multiplied comparisons to avoid division by a collapsed scale.
// Lengths and directly computed angles use 1e-6 (squared: 1e-12);
// cancellation-prone Gram determinants use 1e-6 after normalization. Face-region
// distance uses 2.5e-5 of thickness, independent of collider tessellation.
// Normalization has no geometric cutoff. Preserve ordinary arithmetic; scale
// components only when a squared norm underflows or overflows. Weight and UV
// tolerances are unitless.

#include "sim/soft/closest.slang"
struct StretchConstraint {
 uint a,b;
 float wa,wb,alpha,rest,lambda;
};
StretchConstraint cloth_load_stretch(uint k,float h) {
 StretchConstraint c;
 c.a=edges_load(2*k);c.b=edges_load(2*k+1);
 c.wa=mass_load(c.a);c.wb=mass_load(c.b);
 c.alpha=stretch_compliance_load(k)/(h*h);c.rest=rest_load(k);c.lambda=lambda_load(k);
 return c;
}
void cloth_project_stretch(inout StretchConstraint c) {
 uint a=c.a,b=c.b;float3 d=p_load(b)-p_load(a);float l=length(d);
 if(l<=1e-6*c.rest||c.wa+c.wb==0)return;
 float dl=(-(l-c.rest)-c.alpha*c.lambda)/(c.wa+c.wb+c.alpha);
 c.lambda+=dl;float3 q=d*(dl/l);p_store(a,p_load(a)-c.wa*q);p_store(b,p_load(b)+c.wb*q);
}
void cloth_stretch(uint k,float h) {
 var constraint=cloth_load_stretch(k,h);
 cloth_project_stretch(constraint);
 lambda_store(k,constraint.lambda);
}
#include "sim/soft/hinge.slang"
// Each structural colour writes disjoint particle rows in a separate dispatch.
void cloth_integrate(ComputeContext ctx,Inputs inputs) {

 uint i=ctx.id.x;float h=ctx.dt;
 float3 p=h==0?geometry_POSITION_load(i):p_load(i),v=h==0?float3(0):velocity_load(i);
 old_store(i,p);
 v=exp(-DAMPING*h)*v+cloth_force(i,p,v,ctx.time)*h;
 float3 predicted=mass_load(i)==0?geometry_POSITION_load(i):p+v*h;
 velocity_store(i,v);predicted_store(i,predicted);p_store(i,predicted);
 for(uint k=i;k<CLOTH_EDGES;k+=CLOTH_VERTICES)lambda_store(k,0);
 for(uint k=i;k<CLOTH_HINGES;k+=CLOTH_VERTICES)bend_lambda_store(k,0);
}
void cloth_publish(ComputeContext ctx,Inputs inputs) {
 uint i=ctx.id.x;float3 p=p_load(i),n=0,t=0,b=0;
 for(uint j=incident_offsets_load(i);j<incident_offsets_load(i+1);j++) {
  uint f=incidents_load(j);uint3 ids=uint3(triangles_load(3*f),triangles_load(3*f+1),triangles_load(3*f+2));
  float3 e1=p_load(ids.y)-p_load(ids.x),e2=p_load(ids.z)-p_load(ids.x);
  n+=cross(e1,e2);
  float2 u=cloth_uv(ids.y)-cloth_uv(ids.x),v=cloth_uv(ids.z)-cloth_uv(ids.x);float det=u.x*v.y-u.y*v.x;
  if(CLOTH_HAS_UV&&abs(det)>1e-12){t+=(v.y*e1-u.y*e2)/det;b+=(-v.x*e1+u.x*e2)/det;}else t+=e1;
 }
 n=cloth_unit(n);float tangent_length2=dot(t,t);t-=dot(t,n)*n;if(dot(t,t)<=1e-12*tangent_length2)t=cross(abs(n.y)<.9?float3(0,1,0):float3(1,0,0),n);
 normal_store(i,n);tangent_store(i,float4(cloth_unit(t),dot(cross(n,t),b)<0?-1.:1.));
 // Preserve integrated velocity: subtracting two world positions each tick
 // loses small accelerations at metre-scale origins. Only projection corrects v.
 velocity_store(i,ctx.dt>0?(mass_load(i)==0?(p-old_load(i))/ctx.dt:velocity_load(i)+(p-predicted_load(i))/ctx.dt):float3(0));
}
