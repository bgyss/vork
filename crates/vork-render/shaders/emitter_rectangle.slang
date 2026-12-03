// SPDX-FileCopyrightText: 2011-2022 Blender Foundation
// SPDX-License-Identifier: Apache-2.0
// Adapted from Cycles v5.2.1 kernel/light/area.h, area_light_rect_sample,
// commit 9e2066aef7ef7e20c142ad7bd3303138a4304c93 (Urena et al., spherical rectangles).
// Changes: Slang representation; explicit area-sampling fallback shared by
// sampling and PDF evaluation, instead of approximating a spherical PDF.

struct SphericalRectangle {
    float3 x; float3 y; float3 z;
    float4 bounds; float z0; float4 nz; float2 angles; float solid_angle;
};
SphericalRectangle spherical_rectangle(float3 center,float3 u,float3 v,float3 world) {
    SphericalRectangle r={};
    let lu=length(u);let lv=length(v);
    if(lu<=0. || lv<=0.) return r;
    r.x=u/lu;r.y=v/lv;
    // Sheared parallelograms retain their exact area proposal.
    if(abs(dot(r.x,r.y))>1e-6) return r;
    r.z=normalize(cross(r.x,r.y));
    let delta=center-world;r.z0=dot(delta,r.z);
    if(r.z0>0.) {r.z=-r.z;r.z0=-r.z0;}
    if(r.z0==0.) return r;
    let xc=dot(delta,r.x);let yc=dot(delta,r.y);
    r.bounds=float4(xc-.5*lu,xc+.5*lu,yc-.5*lv,yc+.5*lv);
    let b=r.bounds;
    r.nz=float4(-b.z,b.y,b.w,-b.x);
    r.nz/=sqrt(r.nz*r.nz+r.z0*r.z0);
    // A single near-unit edge term can push a corner product into the
    // singular part of asin, or lose precision in the inverse square root.
    // Decide for the whole rectangle before either proposal evaluates a PDF.
    let edge=abs(r.nz);
    if(max(max(edge.x,edge.y),max(edge.z,edge.w))>.9999) return r;
    let g=asin(clamp(-r.nz*r.nz.yzwx,float4(-1.),float4(1.)));
    let angle=-(g.x+g.y+g.z+g.w);
    // Make the fallback a source/receiver decision, never a sample decision.
    // Both strategies then use the true area PDF for the entire rectangle.
    if(!isfinite(angle) || angle<1e-4) return r;
    r.angles=g.zw;r.solid_angle=angle;
    return r;
}
float3 spherical_rectangle_direction(SphericalRectangle r,float2 random,out float distance) {
    let au=random.x*r.solid_angle+r.angles.x+r.angles.y;
    let sine=sin(au);let numerator=cos(au)*r.nz.x+r.nz.z;
    // Scale the inverse by |sin(au)|. At the midpoint of a centered
    // rectangle sin(au) vanishes and the limiting x coordinate is zero.
    let scaled=r.nz.x*sine;
    let norm=sqrt(numerator*numerator+scaled*scaled);
    let cu=norm>0. ? clamp((numerator<0. ? -sine : sine)/norm,-1.,1.) : 0.;
    let xu=clamp(-(cu*r.z0)/max(sqrt(max(1.-cu*cu,0.)),1e-7),r.bounds.x,r.bounds.y);
    let d2=xu*xu+r.z0*r.z0;
    let h0=r.bounds.z/sqrt(d2+r.bounds.z*r.bounds.z);
    let h1=r.bounds.w/sqrt(d2+r.bounds.w*r.bounds.w);
    let hv=lerp(h0,h1,random.y);
    let yv=clamp(hv*sqrt(d2/max(1.-hv*hv,1e-20)),r.bounds.z,r.bounds.w);
    let delta=xu*r.x+yv*r.y+r.z0*r.z;
    distance=length(delta);return delta/distance;
}
