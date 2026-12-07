# Look: glass, fog, glow, hair

Render these with `std/path`. Raster profiles draw without fog and physical hair
and say so; a frame that looks wrong in `std/final` may only be missing them.

**Lights inside things.** Opaque housings block a lamp's direct light. A smooth
transmissive thin pane (`geometry_thin_walled`) passes tinted direct light in both
profiles. `std/path` blocks the straight connection through ordinary solid glass or
frosted thin glass. `std/final` approximates colored transmission through both and
accounts for absorption through solid glass.

To make one lamp bypass its housing, give the intended casters a tag such as
`room_casters` and set the lamp's `shadowed_by` to `["room_casters"]`. Keep the
housing outside that tag, including inherited membership. Omit `shadowed_by` to use
all eligible casters or use `[]` for no shadows. Keep a transmitting pane eligible
when you want its tint.

**Glass.** Use a closed solid for glass with thickness and `geometry_thin_walled`
for a thin pane. Use `std/path` for refracted caustics and allow time for them to
converge.

**Fog.** Start at an optical depth of about 0.2: density of about 0.2 divided by
the fog's depth in metres along the view (a 75 m box: about 0.003 per metre).
Expect to end between 0.2 and 0.6 for visible mist with the far side still
readable. Render the same frame without fog: the comparison shows what the fog is
hiding and whether shadows still reach near black. For shafts use strong forward
scattering (anisotropy 0.6 to 0.75) and a height falloff so the air above stays
clear. Visible shafts and beams come from layout, not density: a bright source,
dark surroundings, and something that breaks the light into narrow gaps (tree
crowns, slats, a window); put denser fog only in small closed volumes where the
light is, with the camera outside them. Read `vork help fog` before writing a
medium. Do not fake haze from the depth channel when depth of field is on: depth
ignores the blur and darkens out-of-focus objects.

**Fire.** Set the stock smoke medium’s emission tint and intensity with the background
exposure held fixed. Compare the Standard and AgX views on the same frame. See
`vork help fog` for the temperature response and `vork help sim/smoke` for source rates.

**Glow and practical lights.** An emissive mesh lights the scene, but a small
bright one is noisy at preview samples; pair it with a light of the same colour
when the pool of light matters. Bloom is a compositor step (`vork help
compositor`), not more emission.

**Hair and fur.** Use curves with `std/hair` (`vork help curves`), check with
`--profile std/path`, and confirm the mesh you grow them on faces outward. Dense
fur is the first thing to exceed memory: read `vork help limits` before raising
strand counts.

**Colour.** Highlights should come from the practical lights, not from
overexposure; read the exposure summary on every frame.

**Motion.** Small bright highlights on smooth metal, fine fur and lit fog can
shimmer between frames although every still looks clean. Before the full render,
render a short clip of those areas at the final sample count and raise samples
there if it shimmers.

## Known issues (delete each line when fixed)

- 2 Dec 2026: a point light with a radius and `visible_camera: false` still shows
  as a disc through glass and in fog. Radius 0 hides it, but also makes its shadows
  sharp and changes how it appears in reflections (`vork help lights`); use it only
  when the disc is the bigger problem.
