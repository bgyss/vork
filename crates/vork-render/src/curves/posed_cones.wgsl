@group(0) @binding(0) var<storage,read> controls: array<vec4<f32>>;
@group(0) @binding(1) var<storage,read> spans: array<u32>;
@group(0) @binding(2) var<storage,read_write> cones: array<u32>;
@group(0) @binding(3) var<storage,read_write> boxes: array<f32>;

fn center(a:vec4<f32>, b:vec4<f32>, c:vec4<f32>, d:vec4<f32>, t:f32)->vec4<f32> {
    let q=mix(b,c,t);
    return mix(mix(mix(a,b,t),q,t),mix(q,mix(c,d,t),t),t);
}
@compute @workgroup_size(64) fn main(@builtin(workgroup_id) group:vec3<u32>,@builtin(local_invocation_index) lane:u32) {
    let id=(group.y*65535u+group.x)*64u+lane;
    let span=id/12u;
    if(span>=arrayLength(&spans)/5u) {return;}
    let first=spans[span*5u];let left=spans[span*5u+3u];
    let a=controls[first];let b=controls[first+1u];let c=controls[first+2u];let d=controls[first+3u];
    let bend=max(length(a.xyz-2.*b.xyz+c.xyz),length(b.xyz-2.*c.xyz+d.xyz));
    var count=1u;
    if(bend>0.) {count=u32(clamp(ceil(sqrt(12.*bend/max(min(a.w,d.w),1e-30))),1.,12.));}
    let step=id%12u;
    let t0=f32(min(step,count))/f32(count);
    let t1=f32(min(step+1u,count))/f32(count);
    let p=center(a,b,c,d,t0);let q=center(a,b,c,d,t1);
    for(var i=0u;i<4u;i++) {cones[id*12u+i]=bitcast<u32>(p[i]);cones[id*12u+4u+i]=bitcast<u32>(q[i]);}
    cones[id*12u+8u]=span;
    let tip=f32(left+1u)*bitcast<f32>(spans[span*5u+4u])>=0.99999994;
    cones[id*12u+9u]=u32(left==0u && step==0u) | (u32(tip && step+1u==count)<<1u) | (u32(step>=count)<<2u);
    cones[id*12u+10u]=bitcast<u32>(t0);cones[id*12u+11u]=bitcast<u32>(t1);
    for(var k=0u;k<3u;k++) {
        boxes[id*6u+k]=select(min(p[k]-p.w,q[k]-q.w),d[k],step>=count);
        boxes[id*6u+3u+k]=select(max(p[k]+p.w,q[k]+q.w),d[k],step>=count);
    }
}
