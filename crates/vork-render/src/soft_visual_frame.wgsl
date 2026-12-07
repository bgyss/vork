// Transport the authored corner frame through each incident triangle and
// combine with rest-area weights. At rest every map is the identity.
let rest_n = rest_vec(i, 3u);
let rest_t = rest_vec(i, 6u);
var sum_n = vec3<f32>(0.);
var sum_t = vec3<f32>(0.);
for (var j = incidents[i]; j < incidents[i+1u]; j += 3u) {
    let a = incidents[j];
    let b = incidents[j+1u];
    let c = incidents[j+2u];
    let u = rest_vec(b,0u) - rest_vec(a,0u);
    let v = rest_vec(c,0u) - rest_vec(a,0u);
    let w = cross(u,v);
    let area = length(w);
    let U = position(b) - position(a);
    let V = position(c) - position(a);
    let W = cross(U,V);
    let deformed_area = length(W);
    if (area > 0. && deformed_area > 0.) {
        let Z = W / deformed_area;
        let z = w / area;
        let mapped_n = cross(V,Z)*dot(u,rest_n) + cross(Z,U)*dot(v,rest_n) + W*dot(z,rest_n);
        let mapped_t = U*dot(cross(v,z),rest_t) + V*dot(cross(z,u),rest_t) + Z*dot(w,rest_t);
        if (dot(mapped_n,mapped_n)>0.) { sum_n += area*normalize(mapped_n); }
        if (dot(mapped_t,mapped_t)>0.) { sum_t += area*normalize(mapped_t); }
    }
}
n = rest_n;
if (dot(sum_n,sum_n)>0.) { n = normalize(sum_n); }
sum_t -= n*dot(n,sum_t);
if (dot(sum_t,sum_t)>0.) { t = vec4<f32>(normalize(sum_t),rest_word(i,9u)); }
