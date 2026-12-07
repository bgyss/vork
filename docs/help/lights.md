LIGHTS
Area lights emit along local -Z; target rotates the whole emitter. Check the whole transformed
emitter against walls/glazing, not just its centre.
Rectangle and ellipse `spread` is the full emission angle in radians (default π). Narrowing it preserves total power and fades the beam to zero at the edge.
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
names emission_luminance in cd/m², but vork uses its value directly as scene-linear radiance;
emission_color is linear RGB. AgX exposure defaults
to 0 stops (multiplier 2^exposure); no auto-exposure. See vork help render --all.
Typical levels at exposure 0 in std/path, for a 4 m room with light walls:
  point bulb near the ceiling     energy 25-50 (W)
  1 m² ceiling panel              emission_luminance 5-10
  1 m TV as the only light        emission_luminance 3-10
  1.2 m window, uniform sky       environment energy 3-10
Daylight from vork std sky (a sun of about 120-150 W/m²) needs exposure about -2 to -3 stops.
Sky helpers, emitter visibility and shadow linking: vork help lights --all.
<!-- all -->
For a static sun in a scene without participating media, disabling both
`visible_diffuse` and `visible_glossy` also hides the disc.
Emissive meshes take the same switches as lights: `visible_diffuse: false` stops the mesh
lighting diffuse surfaces and `visible_glossy: false` removes it from glossy reflections.
AgX turns very bright saturated emitters toward white by design (a bright red lamp reads white). To keep the
colour, lower the emission or the exposure until the emitter sits below the shoulder.
A sun shines along its local -Z: unrotated, it shines horizontally toward -Z, not down. With target, it shines
from its translation toward the target; only that direction matters.
Path lighting reads the environment from a 2048x1024 lat-long bake (an environment image's own size if larger);
the camera sees the sky at full detail. The bake size is fixed.
<!-- help-reference -->
vork std environment preprocesses HDR into environment + sun; vork std sky
declares atmosphere + sun. Helper inputs: vork help std --all.
vork std environment fps is positive numeric or rational; SDK options are numeric.
<!-- /help-reference -->
Use a separate output directory/stem; EXRs cannot alias sources, even by symlink.
Invalid rates and aliases refuse before frame writes.

std/sky sun direction, pointing toward the sun, is [cos(el)*sin(rot),sin(el),-cos(el)*cos(rot)] in radians;
Rotation matches Blender: rot 0 = -Z, pi/2 = +X.
`illuminates` selects receivers and `shadowed_by` selects casters. Each list matches any listed tag. Omit a
list to select all eligible objects or use `[]` to select none. Objects inherit tags from their parents.
Objects with no effective tags match no explicit list.
Naming a medium's carrier in `illuminates` includes its medium: to light world fog, tag the environment light
that carries it and list that tag; a mesh-carried medium follows its mesh's tags.
`visible_shadow: false` on a fog mesh keeps its medium out of lights' shadow rays, as it does for a surface;
the camera and bounce light still see the fog.
Environment lights do not take `shadowed_by`: sky light also arrives along bounce rays that escape the scene,
and those rays cannot skip chosen blockers. To keep an object from shadowing the sky, set `visible_diffuse:
false` on it (diffuse bounce light then passes through it too).
Declaring an environment light: one light node with "shape": "environment" lights the scene from every
direction. color (linear RGB) times energy (a multiplier) gives a uniform sky; a material with
std/environment_image gives an image sky, tinted by color. medium carries world fog; light_link_tags and
illuminates link it. For an image sky, add "images":{"sky":{"file":"sky.exr"}} at the scene root and:
<!-- help-example environment -->
  {"type":"light","name":"sky","shape":"environment","energy":1,
   "material":{"program":"std/environment_image","inputs":{"image":{"image":"sky"}}}}
<!-- /help-example -->
A smooth transmissive thin pane (`geometry_thin_walled`) passes tinted direct light in std/final and std/path. Ordinary
solid glass and frosted thin glass block the straight connection in `std/path`. `std/final` approximates
colored transmission through both and accounts for absorption through solid glass. To bypass a housing for one
lamp, set its `shadowed_by` to a tag on the intended casters and keep the housing outside that tag, including
inherited membership.
In `std/path`, solid refracting glass can cast black shadows under point or spot lights. Small finite emitters can give faint or noisy caustics.
For smooth panes or windows, set `geometry_thin_walled: true`. Or replace the point or spot with an area light, or use `std/final` for approximate transmission.
In `std/path`, sunlight refracts through the parallel faces of a smooth solid OpenPBR pane.
