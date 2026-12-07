// Installed only for straight medium stages with repeated homogeneous bindings.
// Membership, receiver links and spectral conversion remain per carrier.
static uint cached_medium_id = ~0u;
static uint cached_medium_base;
static float cached_wavelength;
static MediumSample cached_coefficients;

[noinline]
public MediumSample path_medium_coefficients(uint id,float3 p,MediumTransportContext context) {
    if(id!=cached_medium_id || context.input_base!=cached_medium_base || vork_path_wavelength!=cached_wavelength) {
        cached_coefficients=path_uncached_coefficients(id,p,context);
        cached_medium_id=id;
        cached_medium_base=context.input_base;
        cached_wavelength=vork_path_wavelength;
    }
    return cached_coefficients;
}
