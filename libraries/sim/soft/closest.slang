float3 cloth_unit(float3 x) {float l=length(x);if(l>0&&isfinite(l))return x/l;float scale=max(abs(x.x),max(abs(x.y),abs(x.z)));if(scale==0)return float3(0,1,0);x/=scale;return x/length(x);}
float3 cloth_closest(float3 p,float3 a,float3 b,float3 c,out float3 bary) {
 float3 ab=b-a,ac=c-a,ap=p-a;
 float ab2=dot(ab,ab),ac2=dot(ac,ac),bc2=dot(c-b,c-b),abac=dot(ab,ac);
 if(ab2*ac2-abac*abac<=1e-6*ab2*ac2) {
  // A collapsed triangle reduces to its longest edge, including a point.
  float3 start=a,edge=ab,first=float3(1,0,0),last=float3(0,1,0);float e2=ab2;
  if(ac2>e2){edge=ac;last=float3(0,0,1);e2=ac2;}
  if(bc2>e2){start=b;edge=c-b;first=float3(0,1,0);last=float3(0,0,1);e2=bc2;}
  float t=e2>0?saturate(dot(p-start,edge)/e2):0;bary=lerp(first,last,t);return start+t*edge;
 }
 float d1=dot(ab,ap),d2=dot(ac,ap);
 if(d1<=0&&d2<=0){bary=float3(1,0,0);return a;}
 float3 bp=p-b;float d3=dot(ab,bp),d4=dot(ac,bp);
 if(d3>=0&&d4<=d3){bary=float3(0,1,0);return b;}
 float vc=d1*d4-d3*d2;
 if(vc<=0&&d1>=0&&d3<=0){float v=d1/(d1-d3);bary=float3(1-v,v,0);return a+v*ab;}
 float3 cp=p-c;float d5=dot(ab,cp),d6=dot(ac,cp);
 if(d6>=0&&d5<=d6){bary=float3(0,0,1);return c;}
 float vb=d5*d2-d1*d6;
 if(vb<=0&&d2>=0&&d6<=0){float w=d2/(d2-d6);bary=float3(1-w,0,w);return a+w*ac;}
 float va=d3*d6-d5*d4;
 if(va<=0&&(d4-d3)>=0&&(d5-d6)>=0){float w=(d4-d3)/((d4-d3)+(d5-d6));bary=float3(0,1-w,w);return b+w*(c-b);}
 float denom=va+vb+vc;
 if(abs(denom)<=1e-6*dot(ab,ab)*dot(ac,ac)){bary=float3(1,0,0);return a;}
 float v=vb/denom,w=vc/denom;bary=float3(1-v-w,v,w);return a+v*ab+w*ac;
}

// Earliest time in [0,1] at which a point moving linearly from p0 to p1
// crosses a triangle moving linearly from (a0,b0,c0) to (a,b,c). The signed
// point-plane determinant is cubic for linear vertex trajectories. Its
// derivative partitions the step into at most three monotone intervals. A
// crossing runs from the front (the winding normal's side) to the back or,
// with either, the other way too. side is +1 when the point came from the
// front and -1 when it came from the back; normal is the unit winding normal
// at the crossing.
bool sim_face_crossing(float3 p0,float3 p1,float3 a0,float3 b0,float3 c0,
                       float3 a,float3 b,float3 c,bool either,out float time,out float3 weights,out float3 normal,out float side) {
    time=2; weights=0; normal=0; side=1;
    float3 u=b0-a0,v=c0-a0,r=p0-a0;
    float3 du=(b-a)-u,dv=(c-a)-v,dr=(p1-a)-r;
    float3 n0=cross(u,v),n1=cross(du,v)+cross(u,dv),n2=cross(du,dv);
    float h0=dot(r,n0),h1=dot(dr,n0)+dot(r,n1);
    float h2=dot(dr,n1)+dot(r,n2),h3=dot(dr,n2);
    float cuts[4]={0,1,1,1};
    if(h3!=0) {
        // Scale the derivative before taking its discriminant.
        float scale=max(abs(3*h3),max(abs(2*h2),abs(h1)));
        float A=3*h3/scale,B=2*h2/scale,C=h1/scale;
        float disc=B*B-4*A*C;
        if(disc>0) {
            float q=-0.5*(B+(B>=0?sqrt(disc):-sqrt(disc)));
            cuts[1]=saturate(min(q/A,C/q));
            cuts[2]=saturate(max(q/A,C/q));
        }
    } else if(h2!=0) cuts[1]=saturate(-0.5*h1/h2);
    for(uint interval=0;interval<3;++interval) {
        float lo=cuts[interval],hi=cuts[interval+1];
        if(lo==hi) continue;
        float left=((h3*lo+h2)*lo+h1)*lo+h0;
        float right=((h3*hi+h2)*hi+h1)*hi+h0;
        if(left==right) continue;
        // s is the side the point leaves: the interval must run from s to -s.
        float s=left>right?1.:-1.;
        if(s*left<0 || s*right>0 || (s<0 && !either)) continue;
        // A rigid translation leaves a fixed relative triangle.
        bool fixedFace=all(du==0) && all(dv==0);
        if(fixedFace) {
            // Enclose the linear root on both sides of the rounded division.
            float t=saturate(-h0/h1);
            uint bits=asuint(abs(t));
            lo=t>0 ? asfloat(bits-1u) : 0;
            hi=min(1.,asfloat(bits+1u));
        } else {
            // Retain the whole sign bracket, including when no further
            // representable time separates its endpoints.
            for(;;) {
                float t=lo+(hi-lo)*0.5;
                if(t==lo || t==hi) break;
                float h=dot(mad(t,dr,r),cross(mad(t,du,u),mad(t,dv,v)));
                if(s*h>0) lo=t; else hi=t;
            }
        }
        float3 U=mad(hi,du,u),V=mad(hi,dv,v),R=mad(hi,dr,r),N=cross(U,V);
        uint axis=abs(N.x)>abs(N.y)?0:1;
        if(abs(N.z)>abs(N[axis])) axis=2;
        if(N[axis]==0 || !all(isfinite(N))) continue;
        // Bound the projected oriented edge area throughout [lo,hi].
        // If e and q vary by at most de and dq, cross(e,q) varies by
        // cross(de,q) + cross(e,dq) + cross(de,dq), with absolute products.
        uint x=(axis+1)%3,y=(axis+2)%3;
        float winding=sign(N[axis]);
        float3 eHi[3]={V-U,-V,U}, qHi[3]={R-U,R-V,R};
        float3 areas;
        bool separated=false;
        for(uint k=0;k<3;k++) {
            float3 E=eHi[k],Q=qHi[k];
            float end=winding*(E[x]*Q[y]-E[y]*Q[x]);
            areas[k]=end;
            if(!fixedFace && end>=0) continue;
            float3 eRate=k==0?dv-du:(k==1?-dv:du);
            float3 qRate=k==0?dr-du:(k==1?dr-dv:dr);
            // Include rounding of endpoint differences, affine evaluation,
            // edge subtraction and products (at most eight binary32 ops
            // along a dependency chain). This also covers unfused multiply-add.
            const float gamma8=8.*5.96046448e-8/(1.-8.*5.96046448e-8);
            float3 uSize=abs(u)+hi*abs(du),vSize=abs(v)+hi*abs(dv);
            float3 rSize=abs(r)+hi*abs(dr);
            float3 eSize=k==0?uSize+vSize:(k==1?vSize:uSize);
            float3 qSize=rSize+(k==0?uSize:(k==1?vSize:float3(0)));
            float3 de=(hi-lo)*abs(eRate)+gamma8*eSize;
            float3 dq=(hi-lo)*abs(qRate)+gamma8*qSize;
            float bound=de[x]*(abs(Q[y])+dq[y])+de[y]*(abs(Q[x])+dq[x])
                       +abs(E[x])*dq[y]+abs(E[y])*dq[x];
            if(end < -bound){separated=true;break;}
            if(fixedFace && end<=bound) {
                // Translate each projected coordinate to the edge before
                // multiplying when both subtractions are exact (Sterbenz).
                // Otherwise carry its origin separately: a long sweep can
                // round away a whole face width when subtracting the origin.
                float3 origin=k==0?U:(k==1?V:float3(0)), r1=p1-a;
                // A constant projection has the same edge area at every time.
                // Scaling its coordinates by the root denominator can round
                // an exact slanted-edge hit to the outside.
                // Subtraction from the face origin can hide motion near another vertex.
                precise float3 q=p0-(k==0?b0:(k==1?c0:a0));
                precise float3 qEnd=p1-(k==0?b:(k==1?c:a));
                bool sameFaceProjection=r[x]==r1[x] && r[y]==r1[y];
                if(sameFaceProjection && q[x]==qEnd[x] && q[y]==qEnd[y]) {
                    precise float productY=E[y]*q[x];
                    precise float area=winding*(fma(E[x],q[y],-productY)-fma(E[y],q[x],-productY));
                    if(area<0){separated=true;break;}
                    areas[k]=area;
                    continue;
                }
                float3 plane=N/N[axis];
                float d0=dot(plane,r), d1=dot(plane,r1), denominator=d0-d1;
                if(denominator==0) {
                    // The endpoint projections rounded together. Evaluate the
                    // edge at the same displacement-based root used above.
                    float t=saturate(-h0/h1);
                    precise float3 offset=fma(float3(t),qEnd-q,q);
                    precise float productY=E[y]*offset[x];
                    precise float area=winding*(fma(E[x],offset[y],-productY)-fma(E[y],offset[x],-productY));
                    if(area<0){separated=true;break;}
                    areas[k]=area;
                    continue;
                }
                float3 halfOrigin=.5*origin, twiceOrigin=2.*origin;
                float3 lower=min(halfOrigin,twiceOrigin), upper=max(halfOrigin,twiceOrigin);
                float3 anchor=select(min(r,r1)>=lower && max(r,r1)<=upper,origin,float3(0));
                precise float3 q0=r-anchor, q1=r1-anchor;
                if(sameFaceProjection) {
                    // The face-relative offsets lost motion resolved at this edge.
                    q0=q; q1=qEnd; anchor=origin;
                }
                precise float3 product=q0*d1;
                precise float3 numerator=fma(q1,float3(d0),-product)-fma(q0,float3(d1),-product);
                precise float3 rootOffset=fma(anchor-origin,float3(denominator),numerator);
                precise float productY=E[y]*rootOffset[x];
                precise float area=winding*(fma(E[x],rootOffset[y],-productY)-fma(E[y],rootOffset[x],-productY));
                if(sign(denominator)*area<0){separated=true;break;}
                areas[k]=area/denominator;
            }
        }
        if(separated) continue;
        // Recover one weight by the partition of unity. At extreme travel
        // endpoint areas can lose an entire face width to rounding.
        float twiceArea=abs(N[axis]);
        weights=max(float3(twiceArea-areas.y-areas.z,areas.y,areas.z),0.);
        weights/=weights.x+weights.y+weights.z;
        // Scale before squaring so a tiny plane still has a unit normal.
        time=hi; normal=normalize(N/twiceArea); side=s; return true;
    }
    return false;
}
