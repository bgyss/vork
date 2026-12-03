// Free-flight estimator over the shared point/domain service. Majorants and
// real/null-event weights are estimator state; all distances are world metres.
import vork_constants;
import vork_medium_point;
// Outward addition for nonnegative extinction bounds. Promote subnormals
// before arithmetic so optional GPU flush-to-zero cannot erase a bound.
float medium_majorant_normalize(float value) {
    let bits=asuint(value);
    return bits>0u && bits<0x00800000u ? asfloat(0x00800000u) : value;
}
float medium_majorant_add(float a,float b) {
    a=medium_majorant_normalize(a);b=medium_majorant_normalize(b);
    if(a==0.) {return b;}if(b==0.) {return a;}
    let sum=a+b;return isfinite(sum) ? asfloat(asuint(sum)+1u) : sum;
}
float medium_sample_majorant(float3 absorption,float3 scattering) {
    return max(medium_majorant_add(absorption.x,scattering.x),max(
        medium_majorant_add(absorption.y,scattering.y),
        medium_majorant_add(absorption.z,scattering.z)));
}
// Scale before adding when the sum of finite channels could overflow.
float medium_channel_mean(float3 density) {
    if(max(density.x,max(density.y,density.z)) > REG_FP32_MAX*.25) {
        let scaled=density*.25;
        return (scaled.x+scaled.y+scaled.z)*(4./3.);
    }
    return (density.x+density.y+density.z)/3.;
}
struct PathFreeFlight {
    float distance;
    float pdf;
    float3 weight; // RGB transmittance divided by the sampled distance measure.
    bool event;
};
PathFreeFlight medium_free_flight(float3 extinction,float limit,float2 u,bool infinite=false) {
    let channel=min(uint(u.x*3.),2u);
    let sigma=extinction[channel];
    let distance=sigma>0. ? -log(1.-u.y)/sigma : REG_FP32_MAX;
    PathFreeFlight result={};result.event=infinite ? sigma>0. : distance<limit;
    result.distance=result.event ? distance : limit;
    if(result.event && !isfinite(distance)) {result.weight=float3(0.);return result;}
    let transmission=infinite && !result.event ? medium_infinite_transmittance(extinction) : exp(-extinction*result.distance);
    // Uniform spectral-channel mixture, including zero-extinction channels.
    // Collision density and boundary survival are different measures.
    let density=result.event ? extinction*transmission : transmission;
    result.pdf=medium_channel_mean(density);
    result.weight=result.pdf>0. ? transmission/result.pdf : float3(0.);
    return result;
}

// A collision rate and its point coefficients share a logarithmic unit.
float3 medium_rescale(float3 value, float log_scale) {
    return log_scale == 0. ? value : sign(value)*exp(log(abs(value))-log_scale);
}
float3 medium_scaled_density(float3 amplitude, float log_density, float log_scale) {
    return exp(log(amplitude)+(log_density-log_scale));
}
struct MediumRate {
    float scaled;
    float log_scale;
    [mutating] void add_log(float log_rate) {
        if (log_rate == asfloat(0xff800000u)) return;
        if (scaled == 0.) {
            scaled=1.;log_scale=log_rate;
        } else if (log_rate > log_scale) {
            scaled=1.+scaled*exp(log_scale-log_rate);log_scale=log_rate;
        } else {
            scaled+=exp(log_rate-log_scale);
        }
    }
};
float3 medium_collision_ratio(float3 extinction, MediumRate rate) {
    // A channel cannot exceed the proposal bound. Clamp arithmetic noise at 1.
    return min(extinction/rate.scaled,float3(1.));
}

// Inverse integrated exponential extinction, in world metres. The small-ratio
// expansion uses a precision-derived switch, not a transport distance cutoff.
// Negative means the process survives forever. Positive infinity is a real
// event outside the representable coordinate range.
float medium_log_distance(float log_sigma,float slope,float optical) {
    if(log_sigma==asfloat(0xff800000u)) {return -1.;}
    let log_distance=log(optical)-log_sigma;
    if(slope==0.) {return exp(log_distance);}
    let log_ratio=log(abs(slope))+log_distance;
    if(log_ratio<log(sqrt(REG_FP32_EPSILON))) {
        let ratio=exp(log_ratio);
        return exp(log_distance)*(1.-sign(slope)*ratio*.5);
    }
    if(slope<0.) {
        if(log_ratio>=0.) {return -1.;}
        return log(1.-exp(log_ratio))/slope;
    }
    return (max(log_ratio,0.)+log(1.+exp(-abs(log_ratio))))/slope;
}
