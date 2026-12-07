// Point coefficients and segment numerics for sampled path transport.
// No lighting, camera, shadow, or attachment interface.
import vork_constants;
// Slang honours `precise` (no contraction) only on SPIR-V. Metal and WGSL
// ignore it and warn (E56005) on every compile, so it is named only for SPIR-V.
[ForceInline] float exact_product(float a,float b) {__target_switch {case spirv: {precise float r=a*b; return r;} default: return a*b;}}
[ForceInline] float3 exact_product(float3 a,float3 b) {__target_switch {case spirv: {precise float3 r=a*b; return r;} default: return a*b;}}
[ForceInline] float3 exact_sum(float3 a,float3 b) {__target_switch {case spirv: {precise float3 r=a+b; return r;} default: return a+b;}}
public extern uint medium_word(uint index);
public struct MediumTransportContext {
    public uint input_base;
    public float4x4 inverse;
};
// A point program binding; discovery is owned by the domain service.
public struct MediumInstance {
    public uint program;
    public uint object;
    public MediumTransportContext context;
};
public struct MediumSample { public float3 absorption; public float3 scattering; public float3 emission; public float anisotropy; };
// Rescale a quotient into the normal reciprocal range before division. Native
// GPU division may flush 1/denominator even when the final ratio is ordinary.
public float medium_ratio(float numerator,float denominator) {
    let exponent=int((asuint(denominator)>>23u)&255u)-127;
    let factor=asfloat(uint(127-exponent/2)<<23u);
    let scaled_numerator=exact_product(numerator,factor);
    let scaled_denominator=exact_product(denominator,factor);
    return scaled_numerator/scaled_denominator;
}
public float3 medium_ratio(float3 numerator,float3 denominator) {
    return float3(medium_ratio(numerator.x,denominator.x),medium_ratio(numerator.y,denominator.y),medium_ratio(numerator.z,denominator.z));
}
// Extinction stays normalized until optical depth is formed. Individually finite
// overlapping coefficients may have an unrepresentable sum, while source ratios
// and the integrated radiance remain finite. Path's coefficient API is unchanged.
public struct MediumExtinction {
    public float3 value;
    public float3 scale;
};
public float3 medium_optical_depth(MediumExtinction sum,float distance) {
    let sigma=sum.scale*sum.value;
    // Preserve tiny representable optical depths when scale*distance alone
    // would underflow. Only an overflowing coefficient sum needs reordered math.
    return select(isfinite(sigma),sigma*distance,(sum.scale*distance)*sum.value);
}
// Infinity is a transport endpoint, not the largest finite FP32 distance.
// Every positive extinction closes its infinite tail, however thin it is.
public float3 medium_infinite_transmittance(float3 extinction) {
    return select(extinction>float3(0.),float3(0.),float3(1.));
}
// Equilibrium source per unit extinction; the same ratio closes infinite tails.
public float3 medium_equilibrium(float3 coefficient,MediumExtinction sum) {
    let scale=select(sum.scale>float3(0.),sum.scale,float3(1.));
    let sigma=select(sum.value>float3(0.),sum.value,float3(1.));
    let raw=sum.scale*sum.value;
    let denominator=select(raw>float3(0.),raw,float3(1.));
    return select(isfinite(raw),medium_ratio(coefficient,denominator),(medium_ratio(coefficient,scale))/sigma);
}
public float3 medium_integrated_coefficient(float3 coefficient,MediumExtinction sum,float distance,float3 attenuation) {
    let tau=medium_optical_depth(sum,distance);
    let x=min(tau,float3(REG_MEDIUM_INTEGRAL_SERIES_LIMIT));
    let series=1.+x*(-.5+x*(1./6.+x*(-1./24.+x*(1./120.-x/720.))));
    let raw=sum.scale*sum.value;
    let denominator=select(raw>float3(0.),raw,float3(1.));
    let ratio=medium_equilibrium(coefficient,sum);
    let mass=float3(1.)-attenuation;
    // A finite extinction sum may be smaller than one: dividing by its scale
    // first can overflow even when division by the whole sum is representable.
    // If the equilibrium itself overflows, apply the finite segment mass first.
    let integrated=select(isfinite(ratio),ratio*mass,medium_ratio(coefficient*mass,denominator));
    return select(tau<=float3(REG_MEDIUM_INTEGRAL_SERIES_LIMIT),coefficient*distance*series,integrated);
}
// Scalar extinction is a view of the same scaled coefficient algebra.
public float3 medium_integrated_coefficient(float3 coefficient,float3 sigma,float distance,float3 attenuation) {
    return medium_integrated_coefficient(coefficient,MediumExtinction(float3(1.),sigma),distance,attenuation);
}

// Exact exponential-profile optical depth, evaluated in log space. There is no
// density floor or vacuum threshold; horizontal infinity is opaque for every
// positive amplitude, even when its point value underflows at the ray origin.
// Saturate after exp: exp(log(FP32_MAX)) can itself overflow because the
// rounded logarithm lies above the exact representable endpoint.
public float3 medium_log_extinction(float3 absorption,float3 scattering,float log_density) {
    let large=max(absorption,scattering)>float3(REG_FP32_MAX*.5);
    let scale=select(large,float3(.5),float3(1.));
    // Contracting the scale back out of this sum overflows before log.
    let scaled_absorption=exact_product(absorption,scale);
    let scaled_scattering=exact_product(scattering,scale);
    let amplitude=exact_sum(scaled_absorption,scaled_scattering);
    return log(amplitude)+(log_density+select(large,float3(log(2.)),float3(0.)));
}
public float3 medium_log_tau(float3 log_sigma,float slope,float distance,bool infinite) {
    let positive=log_sigma>float3(asfloat(0xff800000u));
    if(infinite && slope>=0.) {return select(positive,float3(asfloat(0x7f800000u)),float3(0.));}
    if(!infinite && distance==0.) {return float3(0.);}
    float log_length;
    if(infinite) {log_length=-log(-slope);}
    else {
        let x=slope*distance;
        if(abs(x)<.001) {log_length=log(distance)+log(1.+x*(.5+x*(1./6.+x/24.)));}
        else if(x>0.) {log_length=x+log(1.-exp(-x))-log(slope);}
        else {log_length=log(1.-exp(x))-log(-slope);}
    }
    return select(positive,min(exp(log_sigma+log_length),float3(REG_FP32_MAX)),float3(0.));
}
public float3 medium_exponential_tau(float3 amplitude,float log_density,float slope,float distance,bool infinite) {
    return medium_log_tau(medium_log_extinction(amplitude,float3(0.),log_density),slope,distance,infinite);
}
public float medium_exponential_tau(float amplitude,float log_density,float slope,float distance,bool infinite) {
    return medium_exponential_tau(float3(amplitude),log_density,slope,distance,infinite).x;
}
public float3 medium_exponential_coefficient(float3 amplitude,float log_density) {
    let positive=amplitude>float3(0.);
    let log_sigma=log(select(positive,amplitude,float3(1.)))+log_density;
    return select(positive,min(exp(log_sigma),float3(REG_FP32_MAX)),float3(0.));
}

// Store either HG anisotropy or Mie diameter in the existing path-state word.
public float medium_phase_parameter(float g,float diameter) {
    if (!(abs(g)<1.)) return asfloat(0x7fc00000u);
    if (diameter==0.) return g;
    return diameter>5. && diameter<50. ? diameter : asfloat(0x7fc00000u);
}

// Henyey–Greenstein response and proposal shared by all transport estimators.
public struct MediumPhaseSample {public float cosine;public float pdf;public bool delta;};
float hg_density(float g,float cosine) {
    if (abs(g)==1.) {return 0.;} // Directional delta, no solid-angle density.
    cosine=clamp(cosine,-1.,1.);
    let denominator=g>=0. ? (1.-g)*(1.-g)+2.*g*(1.-cosine)
        : (1.+g)*(1.+g)-2.*g*(1.+cosine);
    return (1.-g)*(1.+g)/(4.*REG_PI*denominator*sqrt(denominator));
}
MediumPhaseSample hg_sample(float g,float u) {
    MediumPhaseSample result;result.delta=abs(g)==1.;
    if (result.delta) {result.cosine=g;result.pdf=0.;return result;}
    let q=1.-g+2.*g*u;
    // Factored inverse CDF: stable at isotropy without a small-g approximation,
    // and at the forward/backward peaks without subtracting two squared terms.
    result.cosine=g>=0. ? 1.-2.*(1.-g)*(1.-g)*(1.-u)*(1.+g*u)/(q*q)
        : -1.+2.*(1.+g)*(1.+g)*u*(1.-g+g*u)/(q*q);
    result.cosine=clamp(result.cosine,-1.,1.);
    result.pdf=hg_density(g,result.cosine);return result;
}

/*
 * SPDX-FileCopyrightText: Copyright (c) <2023> NVIDIA CORPORATION & AFFILIATES. All rights reserved.
 * SPDX-License-Identifier: MIT
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sublicense,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
 * THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
 * FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
 * DEALINGS IN THE SOFTWARE.
 */

// [Jendersie and d'Eon 2023]
//   SIGGRAPH 2023 Talks
//   https://doi.org/10.1145/3587421.3595409

float sampleDraineCos(in float xi, in float g, in float a)
{
    const float g2 = g * g;
	const float g3 = g * g2;
	const float g4 = g2 * g2;
	const float g6 = g2 * g4;
	const float pgp1_2 = (1 + g2) * (1 + g2);
	const float T1 = (-1 + g2) * (4 * g2 + a * pgp1_2);
	const float T1a = -a + a * g4;
	const float T1a3 = T1a * T1a * T1a;
	const float T2 = -1296 * (-1 + g2) * (a - a * g2) * (T1a) * (4 * g2 + a * pgp1_2);
	const float T3 = 3 * g2 * (1 + g * (-1 + 2 * xi)) + a * (2 + g2 + g3 * (1 + 2 * g2) * (-1 + 2 * xi));
	const float T4a = 432 * T1a3 + T2 + 432 * (a - a * g2) * T3 * T3;
	const float T4b = -144 * a * g2 + 288 * a * g4 - 144 * a * g6;
	const float T4b3 = T4b * T4b * T4b;
	const float T4 = T4a + sqrt(-4 * T4b3 + T4a * T4a);
	const float T4p3 = pow(T4, 1.0 / 3.0);
	const float T6 = (2 * T1a + (48 * pow(2, 1.0 / 3.0) *
		(-(a * g2) + 2 * a * g4 - a * g6)) / T4p3 + T4p3 / (3. * pow(2, 1.0 / 3.0))) / (a - a * g2);
	const float T5 = 6 * (1 + g2) + T6;
	return (1 + g2 - pow(-0.5 * sqrt(T5) + sqrt(6 * (1 + g2) - (8 * T3) / (a * (-1 + g2) * sqrt(T5)) - T6) / 2., 2)) / (2. * g);
}

// Equations 4–7, Jendersie and d'Eon (2023).
struct MieFit { float peak; float bulk; float alpha; float weight; };
MieFit mie_fit(float d) {
    MieFit fit;
    fit.peak=exp(-0.0990567/(d-1.67154));
    fit.bulk=exp(-2.20679/(d+3.91029))-0.428934;
    fit.alpha=exp(3.62489-8.29288/(d+5.52825));
    fit.weight=exp(-0.599085/(d-0.641583))-0.665888;
    return fit;
}
float mie_density(MieFit fit,float cosine) {
    cosine=clamp(cosine,-1.,1.);
    let shape=(1.+fit.alpha*cosine*cosine)/(1.+fit.alpha*(1.+2.*fit.bulk*fit.bulk)/3.);
    return lerp(hg_density(fit.peak,cosine),shape*hg_density(fit.bulk,cosine),fit.weight);
}
public float medium_phase(float parameter,float cosine) {
    if (parameter<=1.) return hg_density(parameter,cosine);
    return mie_density(mie_fit(parameter),cosine);
}
public MediumPhaseSample medium_phase_sample(float parameter,float u) {
    if (parameter<=1.) return hg_sample(parameter,u);
    let fit=mie_fit(parameter);
    MediumPhaseSample result={};
    if (u<fit.weight) result.cosine=clamp(sampleDraineCos(u/fit.weight,fit.bulk,fit.alpha),-1.,1.);
    else result.cosine=hg_sample(fit.peak,(u-fit.weight)/(1.-fit.weight)).cosine;
    result.pdf=mie_density(fit,result.cosine);
    return result;
}

// Aggregate path coefficient accounting.
public struct MediumAggregate {
    public float3 extinction;
    public float3 emission;
    public float scattering_power;
};
public void medium_add(inout MediumAggregate sum,MediumSample m) {
    sum.extinction+=m.absorption+m.scattering;sum.emission+=m.emission;
    sum.scattering_power+=dot(m.scattering,REG_LUMINANCE);
}
