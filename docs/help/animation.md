ANIMATION
scene.animation is an ordered list of layers containing tracks or a glTF clip.
Track paths are arrays of scene path segments. Keys increase in seconds and hold
endpoints. Defaults: LINEAR for numeric and CSS/SVG, STEP for bools and resources.
CUBICSPLINE uses [time,value] (zero tangents) or [time,value,in_tangent,out_tangent];
tangents are value units per second, scaled by segment duration. Euler keys interpolate angles; quaternions
take the short arc. A loop repeats the layer span; combine composes rotations.
Bools and camera names switch at effective layer weight >=0.5; zero-weight cuts
are inactive. A render.camera cut can supply the initial camera.
Settings and topology are fixed. Nonstructural numeric scene fields and material/program inputs
use the same track format.

Camera tracks, exact clocks and canvas keys: vork help animation --all.
Recipes: vork help springs, sequences, captions.
<!-- all -->
For a camera with a world-space point target [x,y,z], key ["nodes", camera-name, "target"]
with three-number vectors. For a named target, animate the named node's translation.
Aiming and focus use evaluated poses at install, at each frame and at each shutter
sample. If an evaluated target coincides with the aiming node's origin, the error names
the node and sample time. Unused base poses may coincide.

Clock fields (duration, image.time, simulation t0/dt, key times) accept numeric
seconds or rational strings; FPS accepts numeric or rational rates. Transforms,
materials, speeds, offsets and weights remain numeric. Output frame and simulation
tick identities stay integer with FPS and t0/dt respectively. Numeric weights use the ordinary evaluator. Media clocks retain exact STEP/LINEAR/cubic results
through layer controls, loops and blends until source-frame selection. For a
numeric clock field, vork uses the fraction with the smallest denominator that
rounds to the same binary64 number. Ties go to the smallest absolute numerator.
Fraction strings give exact values.
Buffer clocks use their stored IEEE values. A left-side cut stays on that side
through retiming and previous-pose subtraction. Continuous animation uses the
endpoint value.

STEP changes at the key time and holds until the next key. For frame-aligned keys, cuts,
activation and footage boundaries, use the frame-time formula in vork help sequences.

Canvas paths/text key filter, d, fill, stroke, stroke-* and text styles with
ordinary track paths. CSS/SVG interpolates per property. Incompatible values switch halfway in LINEAR.
Structured CSS/SVG keys use LINEAR or STEP with replace; numeric keys also support
CUBICSPLINE and combine. Resource allocation and composition topology stay fixed.
