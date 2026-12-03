// Belcour & Barla 2017, spectral thin-film interference: Fourier-domain CIE
// sensitivity fits and the Airy multiple-reflection series. Thickness is µm,
// matching OpenPBR. Fresnel amplitudes retain s/p polarization and phase signs.
import vork_constants;
import vork_prelude;
import openpbr_core;
import dielectric_interface;
import closure;
float3 film_xyz_to_rgb(float3 xyz) {
    return float3(dot(xyz,float3(3.2404542,-1.5371385,-.4985314)),
                  dot(xyz,float3(-.969266,1.8760108,.041556)),
                  dot(xyz,float3(.0556434,-.2040259,1.0572252)));
}
float3 film_sensitivity(float opd, float phase) {
    let p=REG_TAU*opd*1e-9;
    let variance=float3(4.3278e9,9.3046e9,6.6121e9);
    let dc=float3(5.4856e-13,4.4201e-13,5.2481e-13)*sqrt(REG_TAU*variance);
    let extra=9.7470e-14*sqrt(REG_TAU*4.5282e9);
    let envelope=exp(-p*p*variance);let extra_envelope=exp(-4.5282e9*p*p);
    // Once the fitted observer is exactly zero in float, its oscillatory phase
    // contributes nothing. Avoid large-argument cosines of thick films.
    if(all(envelope==float3(0.)) && extra_envelope==0.) return float3(0.);
    var xyz=dc*cos(float3(1.6810e6,1.7953e6,2.2084e6)*p+phase)*envelope;
    xyz.x+=extra*cos(2.2399e6*p+phase)*extra_envelope;
    // Normalize the fitted observer's equal-energy white to scene-linear RGB
    // white. Otherwise the zero-optical-path limit acquires a spurious tint.
    return film_xyz_to_rgb(xyz)/film_xyz_to_rgb(dc+float3(extra,0.,0.));
}
// The Fourier observer depends on the film path, not the substrate IOR or
// polarization. Retain both phase forms (including their floating-point order)
// and share them across s/p and the effective RGB conductor interfaces.
// Keep the shared observer loops rolled: expanding their arrays and all RGB
// interfaces together causes pathological NVIDIA pipeline optimization.
struct FilmSpectrum {float3 same[3];float3 reversed[3];};
FilmSpectrum film_spectrum(float cosine,float film_ior,float thickness) {
    let c=clamp(cosine,0.,1.);let s2=max(1.-c*c,0.);
    let cf2=1.-s2/(film_ior*film_ior);
    FilmSpectrum spectrum={};
    if(cf2<=0.) return spectrum;
    let opd=2.*film_ior*thickness*1000.*sqrt(cf2);
    // Both phases use the same observer. A single rolled traversal keeps one
    // copy of its transcendental functions in every native film evaluation.
    [loop] for(uint i=0u;i<6u;i++) {
        let reversed=i>=3u;
        let harmonic=reversed ? i-3u : i;
        let m=float(harmonic+1u);
        let response=film_sensitivity(m*opd,reversed ? m*REG_PI : 0.);
        if(reversed) spectrum.reversed[harmonic]=response;
        else spectrum.same[harmonic]=response;
    }
    return spectrum;
}
// The optical path and the polarized amplitudes determine all three harmonics.
// An opaque dielectric and each effective conductor channel use the same series.
struct FilmInterface {
    float2 r12;
    float2 r23;
    float2 intensity;
    float2 coefficient;
    float2 attenuation;
    bool2 reversed;
};
bool film_interface(float cosine,float eta,float film_ior,out FilmInterface f,out float film_cosine) {
    f={};film_cosine=0.;
    let c=clamp(cosine,0.,1.);let s2=max(1.-c*c,0.);
    let cf2=1.-s2/(film_ior*film_ior);let cb2=1.-s2/(eta*eta);
    if(cf2<=0. || cb2<=0.) return false;
    let cf=sqrt(cf2);let cb=sqrt(cb2);film_cosine=cf;
    let r12=float2((c-film_ior*cf)/max(c+film_ior*cf,1e-20),(film_ior*c-cf)/max(film_ior*c+cf,1e-20));
    let r23=float2((film_ior*cf-eta*cb)/(film_ior*cf+eta*cb),(eta*cf-film_ior*cb)/(eta*cf+film_ior*cb));
    f.r12=r12;f.r23=r23;
    let R12=r12*r12;let R23=r23*r23;let product=min(R12*R23,.999999);
    let transmitted=1.-R12;let series=transmitted*transmitted*R23/(1.-product);
    f.intensity=R12+series;f.coefficient=series-transmitted;
    f.attenuation=sqrt(product);f.reversed=(-r12*r23)<0.;
    return true;
}
float3 film_series<let cached:bool>(FilmInterface f,float opd,FilmSpectrum spectrum) {
    if(vork_path_wavelength>0.) {
        // Airy reflectance for each polarization. Divide the squared modulus
        // of r12 + r23 exp(i phase) by that of 1 + r12 r23 exp(i phase).
        let phase=REG_TAU*(opd/vork_path_wavelength);
        let wave=float2(cos(phase),sin(phase));
        let product=f.r12*f.r23;
        let numerator=f.r12+f.r23*wave.x;
        let denominator=1.+product*wave.x;
        let imaginary=f.r23*wave.y;
        let imaginary_product=product*wave.y;
        let reflected=(numerator*numerator+imaginary*imaginary)
            /max(denominator*denominator+imaginary_product*imaginary_product,float2(1e-30));
        return float3(.5*(reflected.x+reflected.y));
    }
    var s=float3(f.intensity.x);var p=float3(f.intensity.y);
    var coefficient=f.coefficient;
    [loop] for(uint i=0u;i<3u;i++) {
        float3 observer_s,observer_p;
        if(cached) {
            observer_s=f.reversed.x ? spectrum.reversed[i] : spectrum.same[i];
            observer_p=f.reversed.y ? spectrum.reversed[i] : spectrum.same[i];
        } else {
            // Stream just the required phases into the dielectric response.
            // Most interfaces have the same phase sign for s and p.
            let m=float(i+1u);
            observer_s=film_sensitivity(m*opd,f.reversed.x ? m*REG_PI : 0.);
            observer_p=f.reversed.x==f.reversed.y ? observer_s : film_sensitivity(m*opd,f.reversed.y ? m*REG_PI : 0.);
        }
        coefficient*=f.attenuation;
        s+=2.*coefficient.x*observer_s;
        p+=2.*coefficient.y*observer_p;
    }
    return .5*(max(s,float3(0.))+max(p,float3(0.)));
}
#if defined(VORK_QUEUED_PATH) && defined(VORK_HIT_ATTRIBUTE_TABLE)
[noinline]
#endif
float3 film_dielectric(float cosine,float eta,float film_ior,float thickness) {
    FilmInterface f;float cf;
    if(!film_interface(cosine,eta,film_ior,f,cf)) return float3(1.);
    FilmSpectrum unused={};
    return film_series<false>(f,2.*film_ior*thickness*1000.*cf,unused);
}
struct FilmReflectance {float3 dielectric;float3 metal;};
#if defined(VORK_QUEUED_PATH) && defined(VORK_HIT_ATTRIBUTE_TABLE)
[noinline]
#endif
FilmReflectance film_metal_interfaces(float cosine,float eta,float film_ior,float thickness,float3 metal_eta) {
    FilmSpectrum spectrum={};
    if(vork_path_wavelength<=0.) spectrum=film_spectrum(cosine,film_ior,thickness);
    FilmReflectance result={};
    [loop] for(uint i=0u;i<4u;i++) {
        let channel=i==0u ? 0u : i-1u;
        FilmInterface f;float cf;
        let reflectance=film_interface(cosine,i==0u ? eta : metal_eta[channel],film_ior,f,cf)
            ? film_series<true>(f,2.*film_ior*thickness*1000.*cf,spectrum) : float3(1.);
        if(i==0u) result.dielectric=reflectance;
        else result.metal[channel]=reflectance[channel];
    }
    return result;
}
// VORK_NO_FILM: the kernel's installed key proves no material has a thin film
// (variant.slang has_film), so every closure here has zero film weight and
// takes the branches below that return the unfilmed response. Saying so in
// source keeps the film spectra out of the compile from the start; the key's
// constant alone folds them only after they have been inlined everywhere.
float3 film_reflection(Closure c,float cosine,float3 original,out float3 dielectric_film) {
    dielectric_film=float3(0.);
#ifdef VORK_NO_FILM
    return original;
#else
    if(c.thin_film_weight<=0. || c.thin_film_thickness<=0.) return original;
    if(c.base_metalness==0.) {
        dielectric_film=film_dielectric(cosine,dielectric_ior(c),c.thin_film_ior,c.thin_film_thickness);
        return lerp(original,dielectric_film*c.specular_color,c.thin_film_weight);
    }
    let base=c.base_weight*c.base_color;
    let root=sqrt(clamp(base,float3(0.),float3(.9999)));
    let response=film_metal_interfaces(cosine,dielectric_ior(c),c.thin_film_ior,c.thin_film_thickness,(1.+root)/(1.-root));
    dielectric_film=response.dielectric;
    let dielectric=dielectric_film*c.specular_color;
    let mu=1.-cosine;let schlick=base+(1.-base)*pow(mu,5.);
    let tinted=max(schlick-metal_edge_correction(base,c.specular_color)*cosine*pow(mu,6.),float3(0.));
    let metal=response.metal*(tinted/max(schlick,float3(1e-20)));
    return lerp(original,lerp(dielectric,c.specular_weight*metal,c.base_metalness),c.thin_film_weight);
#endif
}

float3 film_reflection(Closure c,float cosine,float3 original) {
    float3 dielectric;
    return film_reflection(c,cosine,original,dielectric);
}

// Coincident thin interfaces sum their internal reflection series. Keep this
// response shared by direct lighting, traced reflections and path evaluation.
float3 surface_reflection(Closure c, float cosine) {
    let original=reflection_fresnel_at_ior(c.base_color,c.base_weight,c.base_metalness,c.specular_weight,c.specular_color,cosine,dielectric_ior(c));
    float3 dielectric_film;
    var reflected=film_reflection(c,cosine,original,dielectric_film);
    if(c.geometry_thin_walled && c.transmission_weight>0.) {
        var f=float3(fresnel(cosine,dielectric_ior(c)));
#ifndef VORK_NO_FILM
        if(c.thin_film_weight>0. && c.thin_film_thickness>0.) {
            f=lerp(f,dielectric_film,c.thin_film_weight);
        }
#endif
        reflected+=c.specular_color*c.transmission_weight*(1.-c.base_metalness)*(2.*f/(1.+f)-f);
    }
    return reflected;
}
