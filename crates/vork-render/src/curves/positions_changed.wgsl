fn curve_tangent(outer:vec3<f32>,delta:vec3<f32>)->vec3<f32> {
    let k=sqrt(length(outer));
    let h=sqrt(length(delta));
    if(k==0. || h==0.) {return delta;}
    return (outer*(h/k)*h+delta*k)/(k+h);
}
fn curve_control(i:u32)->vec4<f32> {
    let off=i*5u;
    let left=incidents[off+1u];
    let right=incidents[off+2u];
    let b=position(left);
    let c=position(right);
    let r=diameter(left)*0.5;
    let s=diameter(right)*0.5;
    switch incidents[off+4u] {
        case 0u: {return vec4<f32>(b,r);}
        case 1u: {return vec4<f32>(b+curve_tangent(b-position(incidents[off]),c-b)/3.,mix(r,s,1./3.));}
        case 2u: {return vec4<f32>(c-curve_tangent(position(incidents[off+3u])-c,c-b)/3.,mix(r,s,2./3.));}
        default: {return vec4<f32>(c,s);}
    }
}
