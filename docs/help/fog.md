FOG AND VOLUMES
Author a Slang program with MediumCoefficients medium(MediumContext, Inputs).
Bind its material to light.medium on the single environment light for world fog,
or to a closed triangle mesh or volume grid for finite fog, smoke or fire.
Carriers need no surface stage. Bindings: vork help programs --all.
For a refracting surface with its own interior, export both surface and medium
from one program and bind its material to a static closed triangle mesh.
For independent fog beside an authored surface, bind a medium-only material to a static
closed mesh and the surface material to a separate mesh.
  vork render examples/recipes/fog-and-surface.json --profile std/path --out fog.png

Fog in shots and captures needs std/path. Raster profiles omit fog and report its node.
Coefficients, carriers, height fog and transport limits: vork help fog --all.
<!-- all -->
MediumCoefficients fields all default to zero:
  absorption: float3, nonnegative finite extinction per world metre.
  scattering: float3, nonnegative finite scattering per world metre.
  emission: float3, nonnegative finite scene-linear Rec.709 radiance added per world metre;
    independent of extinction, not surface emission_luminance in cd/m².
  anisotropy: float, finite, strictly (-1,1); Henyey–Greenstein phase,
    positive forward, zero isotropic, negative backward.
  diameter: Mean water droplet diameter in micrometres. Zero (default) uses
    Henyey–Greenstein with anisotropy. A finite value strictly between 5 and
    50 selects approximate Mie scattering for clouds and fog.
Extinction = absorption + scattering. Invalid values refuse.
MediumContext supplies position (carrier-local; world for the environment),
world_position (metres), time (seconds), wavelength (nm; zero in RGB).
Node scaling changes carrier bounds, not coefficient units.
For finite carriers, the extinction proof supports arithmetic, squares and
even integer powers, floor, abs, sqrt, exp, exp2, sin, cos, min, max, clamp, and
saturate, smoothstep with ordered edges, and squared lengths (dot(p,p)).
Animated numeric inputs use bounds over the render and shutter interval,
including cubic overshoot. Optional material.extinction_majorant replaces the finite-carrier proof (inverse world metres over position, shutter, wavelengths and channels). Observed excess refuses the frame.

Use std/height_fog on an environment light or closed carrier. Set density (per
metre), falloff (per metre), base_height (world Y in metres), unitless RGB color and absorption_color multipliers, and
anisotropy or diameter. Use density2, falloff2, base_height2, color2 and absorption_color2 for a second layer.
emission adds constant scene-linear Rec.709 RGB radiance per world metre, independent of both layer densities.
Authored spatial media need a closed carrier. Constant world media still work. FloatGrid and VectorGrid inputs (import std.grid; sample_grid) read a
dense buffer or a .vdb/.nvdb grid. `vork setup` installs the OpenVDB converter.
Raw NanoVDB grids load directly. Extinction is bounded by the grid's stored range.
A geometry with topology: volume is a carrier bounded by its grids. Program Inputs initializers define authored input defaults.

World segments end at mathematical infinity. Positive constant extinction closes
the world; uniform nonemitting fog cannot receive light from infinity.
Height fog can have finite optical depth toward the sky. A zero-extinction
emitting channel at infinity is refused, as is an unrepresentable collision position.
Independent carriers and world fog add, including inside glass; a vacuum carrier
cannot subtract fog. Material priority selects the solid IOR and its interior medium.

Builtin OpenPBR (including
glass and subsurface) and authored surface programs can coexist with fog, implicit
geometry and curved propagation, including world fog. Deformed carriers and finite-fog
subtree renders refuse. Fog samples free flights with compensated Russian roulette.
Long fog paths run to completion. If a fog interval cannot advance, the frame sidecar records the affected pixel and increments `terminated_medium_paths`.
Attachment field: vork help field light.medium.
For fog over a shadow catcher or haze already in the photograph, see `vork help field node.is_shadow_catcher`.
