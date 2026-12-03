LIGHTS
Area lights emit along local -Z; target rotates the whole emitter. Check the whole transformed
emitter against walls/glazing, not just its centre.
Point and spot lights with a radius and suns with an angular diameter are hidden
from the camera by default. Set `visible_camera: true` to show the emitter.
A hidden sphere can still light fog or appear through refracting glass. A straight
camera path through a null interface uses the sphere's camera visibility.
Use `visible_glossy: false` to suppress glossy reflections of the light.
Transmission visibility on lights is reserved. Setting `radius: 0` removes the
sphere image through glass and gives the light sharp shadows.
Use one environment for sky/HDR; render.background is camera-only. Without an
environment the world is dim grey (0.05). std/environment_image takes an Image.
Sun angle is full diameter in radians; 0 gives sharp shadows.
Energy: W for local lights, W/m² for sun, multiplier for environment. OpenPBR
emission_luminance is cd/m²; emission_color is linear RGB. AgX exposure defaults
to 0 stops (multiplier 2^exposure); no auto-exposure. See vork help render --all.
Sky helpers, emitter visibility and shadow linking: vork help lights --all.
<!-- all -->
For a static sun in a scene without participating media, disabling both
`visible_diffuse` and `visible_glossy` also hides the disc.
vork std environment preprocesses HDR into environment + sun; vork std sky
declares atmosphere + sun. Helper inputs: vork help std --all.
vork std environment fps is positive numeric or rational; SDK options are numeric.
Use a separate output directory/stem; EXRs cannot alias sources, even by symlink.
Invalid rates and aliases refuse before frame writes.

std/sky sun direction is [cos(el)*sin(rot),sin(el),-cos(el)*cos(rot)] in radians;
Rotation matches Blender: rot 0 = -Z, pi/2 = +X.
`illuminates` selects receivers and `shadowed_by` selects casters. Each list matches any listed tag. Omit a
list to select all eligible objects or use `[]` to select none. Objects inherit tags from their parents.
Objects with no effective tags match no explicit list.
A smooth transmissive thin pane (`geometry_thin_walled`) passes tinted direct light in std/final and std/path. Ordinary
solid glass and frosted thin glass block the straight connection in `std/path`. `std/final` approximates
colored transmission through both and accounts for absorption through solid glass. To bypass a housing for one
lamp, set its `shadowed_by` to a tag on the intended casters and keep the housing outside that tag, including
inherited membership. Use `std/path` for refracted caustics. See `vork help limits`.
In `std/path`, sunlight refracts through the parallel faces of a smooth solid OpenPBR pane.
