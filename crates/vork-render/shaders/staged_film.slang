#ifdef VORK_PATH_SAMPLING_CONTEXT
bool begin_path_sample(bool adaptive,uint2 xy,uint width,uint height,uint index,out PathMoment moment) {
    let pixel=xy.y*width+xy.x;
    moment = {};
    if (!adaptive) return true;
    if (index == 0u) return true;
    moment = path_moments[pixel];
    if (path_admitted(xy, moment.count, moment.required, uint(frame.temporal.y))) return true;
    // Each skipped exposure plane contributes this pixel's own admitted mean.
    // Monitor values influence future allocation only, never another pixel's film.
    path_output[xy] = moment.mean;
    if (path_settings.environment.w != 0u) {
        path_guides[pixel * 2u] *= float(index + 1u) / float(index);
        path_guides[pixel * 2u + 1u].xyz *= float(index + 1u) / float(index);
    }
    return false;
}
void add_walk_count(uint word,uint count) {
    uint previous;InterlockedAdd(shader_errors[word],count,previous);
    if(previous>0xffffffffu-count) InterlockedAdd(shader_errors[word+1u],1u);
}
float4 finish_path_sample(uint pixel, uint index, float4 value, PathMoment moment) {
    let delta = value - moment.mean;
    moment.count++;
    moment.mean += delta / float(moment.count);
    path_moments[pixel].count = moment.count;
    let pilot = path_pilot_count(uint(frame.temporal.y));
    let width = path_image_size().x;
    if (index < pilot || path_monitor(uint2(pixel % width, pixel / width))) {
        let variance = moment.variance + delta * (value - moment.mean);
        path_moments[pixel].variance = variance;
        if (index + 1u >= pilot) {
            let white = frame.params.z;
            let mean = max(moment.mean.xyz, float3(0.));
            let weighted = variance.xyz * white / (white + mean);
            let intensity = dot(mean, float3(1.));
            let rgb_noise = dot(max(weighted, float3(0.)), float3(1.)) /
                (float(index) * white * max(intensity, white * 1e-4));
            // A pilot whose squared mean is supported by fewer than four
            // effective samples cannot establish the rate of its bright paths.
            let power = dot(mean, mean);
            let sum_variance = dot(max(variance.xyz, float3(0.)), float3(1.));
            let unsupported = index + 1u == pilot &&
                sum_variance > float(pilot) * (float(pilot) / 4. - 1.) * power;
            path_moments[pixel].rgb_noise = unsupported ? -rgb_noise : rgb_noise;
            let alpha = max(abs(moment.mean.w), .01);
            path_moments[pixel].alpha_noise = max(variance.w, 0.) / (float(index) * alpha * alpha);
        }
    }
    path_moments[pixel].mean = moment.mean;
    // The exposure already contains index copies of the preceding mean.
    // Add exactly the change needed to give every admitted sample equal weight.
    return value + delta * (float(index + 1u - moment.count) / float(moment.count));
}

#ifdef VORK_TEST_POISON_PATH_SAMPLE
void poison_path_sample(uint pixel, uint index, inout float4 value) {
    if (VORK_TEST_POISON_PATH_SAMPLE == 2 || (pixel == 0u && index == 0u)) {
        value.x = asfloat(0x7fc00000u);
    }
}
#endif
#endif
