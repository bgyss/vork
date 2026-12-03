// ASWF OpenPBR Surface, "Translucent base". Distances in vork are metres.
import vork;
#include "vork_spectral_basis.slang"
struct Inputs {
    float3 transmission_color = float3(1.);
    float transmission_depth = 0.;
    float3 transmission_scatter = float3(0.);
    float transmission_scatter_anisotropy = 0.;
};
MediumCoefficients medium(MediumContext ctx, Inputs inputs) {
    MediumCoefficients m = {};
    if (inputs.transmission_depth > 0.) {
        m.scattering = spectral_reflectance(inputs.transmission_scatter,ctx.wavelength) / inputs.transmission_depth;
        // Regularize the zero-colour limit at the smallest normal float.
        float3 absorption = -log(max(spectral_reflectance(inputs.transmission_color,ctx.wavelength), float3(1.17549435e-38)))
            / inputs.transmission_depth - m.scattering;
        m.absorption = absorption - min(0., min(absorption.x, min(absorption.y, absorption.z)));
        m.anisotropy = clamp(inputs.transmission_scatter_anisotropy, -0.99999994, 0.99999994);
    }
    return m;
}
