SPRINGS
Bake easing or spring samples into [time,value] keys in the property's units.
Use exact frame times (vork help sequences) and numeric values. Use LINEAR between samples, including
shutter samples; STEP holds. A bake matches its source only at keys. Sample more densely for between-frame curves and
rebake when FPS or motion parameters change.
Keep overshoot for translation/scale; clamp bounded values such as opacity.
Pick an explicit end: tracks hold the last value. CUBICSPLINE tangents are
per second; convert per-frame derivatives.
examples/animation-recipes/spring.py uses Python math to bake a resting underdamped unit-step spring
and smoothstep. For exact library motion, bake that library's version, FPS and
parameters. Commands: examples/animation-recipes/README.md. See vork help animation.
