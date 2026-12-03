PROFILES
Choose with --profile; profile settings are separate from scene content.

Profile     Speed       Use                         Main omissions
std/previs  fastest     clay shot blocking          pinhole, lit curves, no fog
std/final   moderate    delivery (default)          approximate GI, 8 samples
std/path    slowest     interiors, glass, caustics  finite depth/budget, 64 samples

Send the std/previs clay clip as the reference video for camera, blocking and timing.
Start with about five seconds. Previs supplies 1280x720 and 24 fps for fields the scene omits.
Set render.resolution and render.fps in the scene or override either with --set. For a photographic look,
describe it in the prompt or supply a separate photograph as the look image.

Resolution leaves the per-pixel budget unchanged.

Final and previs report raster simplifications in the log and receipt. They omit fog
and media, draw physical hair as lit curves, and use a pinhole for open apertures.
Use std/path for these effects, multi-bounce lighting and caustics.
Final's approximate GI can omit bounced paths such as camera → diffuse → glossy → light.
When a custom surface disables spatial GI reconstruction, the whole view uses one-hit ray GI with whole-image denoising. The receipt names the material.
More samples cannot recover omitted paths; choose --profile std/path for full bounce lighting.
Path budget is independent of denoise. To set per-lobe bounce limits in a
custom path profile, see vork help profiles --all.
Previs and final use a cheaper implicit-field boundary test; exact zero
faces, edges and tangencies can differ. Use path to judge those shapes.
Final and path denoise with bundled OIDN by default. --set denoise=false uses the profile
reconstruction (raw path samples for path); --set seed=42 makes sampling repeatable with
unchanged evaluated scene inputs, frame identity, render settings and backend.
Compare on the same machine and build. Reauthoring a pose can change its float
transform; other GPUs/drivers can change numeric results.
<!-- generated-limits:start -->
--set samples=N overrides the budget (1..4096); more samples reduce noise at a time cost.
<!-- generated-limits:end -->
Small text, thin geometry and subpixel bevel highlights can need extra camera samples;
see vork help geometry for the spatial sampling limits.
Linux AMD supports GPU OIDN with HIP 7. Windows AMD and Linux/Windows Intel GPU denoising await hardware qualification.
Final normally renders eight samples with GPU OIDN. If it cannot open a supported
GPU denoiser, it uses 32 samples and film reconstruction. Soft shadows can look
grainy. A sample count in the custom profile takes precedence over the fallback.
--set samples=N takes precedence over both. For smoother shadows,
--set denoise=true allows CPU OIDN where available and can add seconds per frame.
See vork help limits --all for lighting approximations and scene-size limits.
<!-- all -->
PROFILE FILE REFERENCE
Use --profile FILE with a JSON profile such as
{"version":1,"base":"std/final","settings":{"samples":16,"denoise":true}}
version is the file's own revision. description and settings are optional.
base selects the execution strategy and its sample budget: std/previs,
std/final or std/path. The command-line spelling --profile std/draft selects std/final.
Set resolution and fps in scene.render or override them for one render with --set.
Omitted fields inherit the bundled base, including denoise and the previs studio rig.
settings accepts seed, samples and denoise. --set takes precedence.
Custom std/path profiles default to 64 samples, independent of denoise.
Adaptive path sampling stops converged pixels early; AOVs and catchers use the full budget.
Camera optics and render.motion_blur belong to the scene.

A profile with base "std/path" may supply a path block. Omit the block to use
the bundled path recipe. Override individual fields, for example {"version":1,"base":"std/path","path":{"bounces":{"total":8}}}.

path.bounces limits transport events. Defaults are total 12, diffuse 4,
glossy 4, transmission 12, volume 12 and transparent 8. Each is an integer
from 0 to 255. Transparent crossings have a separate budget from total.
path.sample_clamp limits direct and indirect sample contributions. Zero
disables the limit. Defaults are direct 0 and indirect 10.
path.caustics.reflective and .refractive allow glossy and transmission
continuations after diffuse scattering. Both default to true.
path.adaptive.enabled defaults to true. Lower noise_threshold (default 0.01)
requests cleaner pixels before stopping. AOVs and catchers use fixed sampling.
path.light_sampling_threshold defaults to 0.01 and controls weak-light
sampling. Thresholds and clamps must be finite and nonnegative.
path.specular_antialiasing defaults to true. Widen unresolved glossy highlights at the first camera hit to reduce animation shimmer. Preserve straight-through transmission on smooth thin glass.

path.animated_seed defaults to false. Set true for frame-dependent samples.
path.film_filter.method is "blackman_harris". width is the positive,
finite support radius in pixels, 1.5 by default.
path.subsurface selects "random_walk" (the default), "thickness", or "local"
for local reflection. Random walks require eligible closed solids.
