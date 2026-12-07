# Asset selection

For something that must look real, first inspect supplied assets and look for an
appropriate real asset. Do this before committing to geometry. For nature (trees,
rocks, ground, plants) scanned assets under CC0, such as Poly Haven's, give a
better picture than anything built from primitives. A generated model
(image-to-3D) is fine for an animal or a character.
Use primitives when their shape serves the brief, for blocking, or when the
reference calls for them. Match style across the whole scene.

Check the individual asset's source and licence before downloading or copying.
Public availability is not permission. Prefer supplied assets with known rights
or public assets whose licence explicitly permits the intended use and delivery.
Keep licence files beside assets. Check redistribution separately when delivering
source files. 

Never buy an asset. Ask before using an account, paid marketplace, restricted
licence or asset with unclear rights. An inaccessible licence is unresolved,
not permission. Do not claim a download, source inspection or licence check that
you did not perform.

Write a credits file as assets are acquired: source URL, asset name, author,
licence and changes made. Include textures, environments and fonts, even when
attribution is optional. Retain originals separately from adaptations.

After every import, read the model on the CPU before any render:
`vork ask scene.json '[{"asset":"model.glb","read":"info"}]'` gives its nodes, bounds,
counts, materials and clips. Set real scale and ground contact from those numbers;
generated models (image-to-3D) often arrive at arbitrary scale and facing. The
numbers cannot tell which way a face points: check facing in the cheap render
before committing a rotation or camera.
Then check normals, silhouette, material assignment and companion textures in a
cheap render. Check triangle counts and texture sizes against `vork help limits`:
the limit you meet first is usually one large buffer, not total memory. Reduce
unseen detail before reducing the subject's visible quality.

Use `vork help nodes` for model import, `vork help images` for textures, and
`vork help std --all` for actual font-file requirements. Keep scene-relative
dependencies together. Process HDRIs through `vork std environment`; read
`vork help lights --all` before merging its result and retain companion files.
Inspect the resulting illumination and reflections, not just the background.

Packed glTF textures keep roughness in green and metalness in blue. A scalar
input of the standard material reads red unless the input names a `channel`
(`vork help materials`); importing the model as an asset wires this for you.

For exposed terrain, choose a matched, unlit scan set such as
[Rock Face 04](https://polyhaven.com/a/rock_face_04) from Poly Haven. Copy its
physical width into the recipe once. Use the same scale for every view. Render albedo and roughness alone,
then turn on relief and check again under a turned light and camera. Watch
the rock-to-cover edge and bed contacts, and check the distant view during
a camera move for repeated motifs or shimmer.
