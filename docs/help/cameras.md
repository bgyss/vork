CAMERAS
Omit camera.material for std/camera. To set optics, bind a material with
program:"std/camera" and set material.inputs (a material without program selects
std/openpbr). Use numeric material tracks. Custom rays: vork help light-paths.
std/camera follows Blender optics: lens/sensor in mm, clip/focus/ortho_scale in
metres, aperture_rotation in radians.
Set focus_object on the camera node beside material. At each sample vork takes
the target node's local origin (0,0,0) in world space, including parent transforms
and animation. Focus depth is the absolute projection from the camera origin
to that point onto the camera's unit forward axis, with a minimum of 0.00001 m.
These two entries in nodes set focus depth to 3 m.
<!-- help-example focus -->
  {"type":"node","name":"focus","translation":[1,0,-3]},
  {"type":"camera","name":"cam","focus_object":"focus","material":{"program":"std/camera","inputs":{"use_dof":true,"aperture_fstop":2.8}}}
<!-- /help-example -->
Exact fields: vork help field std/camera.lens, etc.
For DOF use perspective, use_dof:true, positive aperture_fstop and positive focus depth.
For macro framing, focus_distance or sampled focus_object depth may be shorter than the focal length.
For pinhole use use_dof:false.
In orthographic projection, Horizontal fit (horizontal) sets full width to
ortho_scale; Vertical (vertical) sets full height. The other axis follows image
aspect. Auto (auto) uses Horizontal at width/height > 1, otherwise Vertical.
Fit uses image aspect, independent of scene bounds.
<!-- all -->
Raster renders through a pinhole and reports open apertures. For DOF, use --profile std/path.
Optional camera_calibration declares projective acceleration; omission declares none.
See vork help light-paths --all for CameraRay clipping and
vork help camera-json for sidecar fields.

For a world picture in a canvas, set `composition.background` to `environment`, `transparent` (default), or RGB. Set `composition.camera` to a camera in that world or key `["composition","camera"]` in the world node’s animation for cuts on its clock.
