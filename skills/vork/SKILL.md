---
name: vork
description: Make 3D stills, animation and video with vork. Use for rendering, animating, lighting or filming 3D scenes, product shots or visual effects, and vork commands or scene.json. Exclude unrelated code maintenance.
---

# vork

Start with `vork help`; use `vork init` for a new scene. Look up commands,
fields and defaults there. For parallel MP4 export, follow `vork help render`
and use the bundled [stitch script](scripts/chunk-export.py).

If `vork` is not installed, install it first: `curl -fsSL https://vork.world/install | sh`
(Windows PowerShell: `irm https://vork.world/install.ps1 | iex`).

Primitive-only stills are technical renders: do not open any reference. This
exception overrides the table. Otherwise read matching references before the first
scene edit, not after designing.

Check, render a cheap still, inspect it, fix the largest visible problem. Use std/previs for framing, blocking and AI-video reference clips.
Judge materials and lighting with std/path, std/final or the scene’s own profile (`vork help profiles`). Inspect animation across a contact sheet; revise, approve a better-quality still,
then render the full output. Budget from measured render time. Save each render for comparison.

Before approving a still, check it against each thing the request asked for, and
measure, do not trust your impression of your own picture: crop the subject and
compare its colour with the light it should carry (a face beside a red neon
sign reads red on that side), or describe the still in words first and only then
re-read the request and list what is missing.

Real things from nature (trees, rocks, ground, plants): use scanned or modelled
assets with a clear licence; a generated model is fine for an animal. Primitives
are for blocking and geometric styles.

Anything that stands on, holds or touches something: audit contact in code
before rendering. For every frame compute where feet, hands and props are, measured
in the frame of what they touch: a planted foot stays put on the floor, a hand
holding a prop moves with it, and nothing passes through anything else.

Fog: start at an optical depth of about 0.2 (density about 0.2 divided by the
fog's depth along the view in metres), expect to end between 0.2 and 0.6, and
compare with the same frame without fog. Shafts come from layout (a bright
source, dark surroundings, gaps that break the light), not from density.

Require exit zero and fresh metadata. Read warnings; report every omission or
substitution. Never silently drop a requested effect. Inspect actual outputs
before claiming quality. State what was checked, left unchecked, and whether playback was watched.

| Read when | Read |
|---|---|
| Before designing any shot a person will watch | [shot](references/shot.md) |
| Before using glass, fog, glow, hair or emissive light | [look](references/look.md) |
| Before building real-world objects from primitives; before choosing HDRIs, textures, models or fonts | [assets](references/assets.md) |
