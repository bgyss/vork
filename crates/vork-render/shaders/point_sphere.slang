// Leave the object-space ray direction unnormalized in the traversal contract.
// Ordered entry and exit, in the original ray parameterization.
public bool point_sphere_roots(float3 center, float radius, float3 origin, float3 direction,
    out float2 roots) {
    roots=0.;
    if(!(radius>0.)) return false;
    let offset=origin-center;
    let speed=length(direction);
    let unit=direction/speed;
    let perpendicular=cross(offset,unit);
    let chord2=radius*radius-dot(perpendicular,perpendicular);
    if(!(chord2>=0.)) return false;
    let mid=-dot(offset,unit);
    let half_chord=sqrt(chord2);
    roots=float2(mid-half_chord,mid+half_chord)/speed;
    return all(isfinite(roots));
}

public float point_sphere_exit(float4 pose,float3 origin,float3 direction,float limit) {
    float2 roots;
    if(point_sphere_roots(pose.xyz,pose.w,origin,direction,roots)
        && roots.y>roots.x && roots.y>0. && roots.y<=limit) return roots.y;
    return -1.;
}

public bool point_sphere_crossings(float3 center, float radius, float3 origin, float3 direction,
    float minimum, float maximum, out float t,out float next) {
    float2 roots;
    t=-1.;next=-1.;
    if(!point_sphere_roots(center,radius,origin,direction,roots)) return false;
    t=roots.x>=minimum ? roots.x : roots.y;
    if(roots.x>=minimum && roots.y>roots.x && roots.y<=maximum) next=roots.y;
    return t>=minimum && t<=maximum;
}
public bool intersect_point_sphere(float3 center,float radius,float3 origin,float3 direction,float minimum,float maximum,out float t) {
    float next;
    return point_sphere_crossings(center,radius,origin,direction,minimum,maximum,t,next);
}

public float2 point_sphere_uv(float3 normal) {
    let longitude=(normal.x==0. && normal.z==0.) ? 0. : atan2(normal.z,normal.x);
    return float2(frac(longitude*0.1591549430918953),acos(clamp(normal.y,-1.,1.))*0.3183098861837907);
}
