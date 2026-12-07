BUFFERS
Use inline data for small arrays or tightly packed little-endian binary for large
ones. Inline entries are typed elements; vectors/matrices nest all components
(2/3/4/16) in each entry.
A buffer a program fills starts zeroed and needs only its size: dims always takes
three sizes, so 12 floats is {"type":"f32","dims":[12,1,1]}. count is for files.
Fields: vork help buffers --all.
<!-- all -->
Compute can place unskinned meshes with opaque or alpha-coverage materials, and with transmissive ones in std/path.
TRANSLATION/ROTATION/SCALE are node-relative; ROTATION is a unit XYZW quaternion.
instances.count selects a live prefix from zero to installed capacity.
Computed instance material attributes follow GPU updates, shutter samples and
seeks. Displacement cannot read them. Raster profiles refuse computed placements with transmission or continuous
transmittance; use std/path or authored placements for those materials.
For growable simulation buffers, keep a separate count of live rows. After growth,
the reported dimensions include spare capacity and can differ between builds.
