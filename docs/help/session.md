SESSION
vork session [--gpu N|cpu] [--gpu-memory-mib MIB] keeps the GPU, pipelines and the open
scene between requests. It reads one JSON request per line on stdin and writes one JSON
reply per line on stdout, in request order; progress and warnings go to stderr. This
framing is a public, versioned contract for programs that drive vork; SDK Session wraps
it (vork help sdk). Edit semantics: vork help render --all (SESSION).
  {"id":1,"op":"hello"}
  {"id":1,"ok":true,"protocol":1,"vork":"0.8.0","features":["rgba8","supersedes","progressive","view"]}
Check protocol and features, not the vork version. The whole contract: vork help session --all.
<!-- all -->
VERSIONS
protocol is an integer. It changes only when a request or reply it describes changes
meaning or loses a field. Additions (an op, an optional request field, a reply field)
leave it alone and add a name to features. A listed feature keeps its meaning within a
protocol. A vork that predates hello refuses it with kind usage.
Ignore reply fields you do not know; fields that start with _ are private.
Features: rgba8 (RGBA8 REPLY), supersedes (SUPERSEDES), progressive (PROGRESSIVE),
view (VIEW), ray (ask rays: vork help ask), extras (node extras: vork help nodes),
object_index (OBJECT INDEX REPLY).

REQUESTS
One JSON object per line with op; unknown fields refuse. id is any JSON value and is
echoed in the reply; supersedes and progressive renders need one. Requests run one at a
time in arrival order; a client may write the next before reading the reply.
  hello
  open    {"scene":PATH} or {"document":SCENE,"base":DIR}
  render  out, at, frame_start, frame_end, profile, set, view, channels, exr_codec,
          png_depth, provisional, supersedes, sample_budget, continue_from
  ask     {"questions":[...]} (vork help ask)
  close   ends the session after its reply.
render takes the vork render options as JSON: out is one destination or a list (a path,
{"file":PATH,...}, {"reply":"rgba8"} or {"reply":"object_index"}), at seconds or a rational string, set the --set
keys (resolution as [W,H] or "WxH", camera a node name), profile a name or file.

REPLIES
Every reply has id and ok. A failure is
  {"id":2,"ok":false,"kind":"scene","error":"..."}
with kind usage (the request), scene (the document or its files), io, device or
superseded. A reply with terminal_error means the GPU is lost: queued requests get the
same refusal and the process exits with code 4. Successful replies:
  hello   protocol, vork, features
  open    revision, reuse, changed
  render  revision, reuse, installs, provisional, device_reused, install_reused,
          result {warnings, exposure, sidecars, frames, samples?, pixels?, object_index?},
          timing {wall_ms, device_ms, install_ms, ready_ms, first_frame_ms, loop_wall_ms}
  ask     revision, answers
  close   nothing else
reuse is reused, updated, reinstalled, reloaded, replaced or recompiled.

RGBA8 REPLY
out {"reply":"rgba8"}, alone, renders one colour still to stdout instead of a file:
  {"id":3,"op":"render","out":{"reply":"rgba8"},"profile":"std/previs","at":0.5,"set":{"resolution":[640,360]}}
The reply line carries result.pixels and exactly bytes raw bytes follow its newline:
  "pixels":{"format":"rgba8","width":640,"height":360,"bytes":921600}
bytes = width*height*4. Rows run top to bottom, pixels left to right, each R,G,B,A. The
bytes are those a PNG of the same render holds: the view's display encoding (sRGB
unless output.display says otherwise), straight alpha, 255 opaque. A failed render
sends no bytes. The still takes at (default 0) and refuses frame_start, frame_end,
channels, png_depth and gpu_only.

VIEW
view renders through a camera given in the request instead of a scene node:
  {"id":4,"op":"render","out":{"reply":"rgba8"},"view":{"translation":[0,1.6,4],"rotation":[0,0,0,1],"lens":35,"fit":"vertical","clip_start":0.05,"clip_end":200}}
translation [x,y,z] (metres) and rotation ([x,y,z,w] quaternion or {"euler":[x,y,z]})
place it in world space like a root node: Y-up, looking along local -Z. Every other field
is a std/camera input, with that program's names, units, checks and defaults (vork help
cameras): projection persp|ortho, fit auto|horizontal|vertical, lens, sensor_width and
sensor_height (mm), ortho_scale (metres; the full height with fit vertical), shift,
clip_start and clip_end (metres) and the depth-of-field inputs. Aspect is the render's.
For a vertical field of view f with fit vertical: lens = sensor_height/(2*tan(f/2)).
A view selects a request-local camera, including in a world with no authored cameras.
It suppresses camera cuts and appears as ~view in sidecars. Open and ask see the authored
document. A render refuses view with set.camera or on a 2D canvas.
The first view render after an installation without one installs; later ones move it in
place (reuse updated) when only translation, rotation, lens, focus_distance or aperture
inputs change and the installation proves the move, as for a camera edit through open.
Other changes, and a render without view after one with it, install again.

OBJECT INDEX REPLY
out {"reply":"object_index"}, alone or listed with {"reply":"rgba8"}, returns the still's
object IDs instead of a file, for picking what each pixel shows:
  {"id":5,"op":"render","out":[{"reply":"rgba8"},{"reply":"object_index"}],"view":{...},"set":{"resolution":[640,360]}}
The reply line carries result.object_index:
  "object_index":{"format":"u16","width":640,"height":360,"bytes":460800,"object_ids":[{"pass_index":1,"node_index":0,"name":"box"}]}
bytes = width*height*2 follow the line, after the RGBA8 bytes when both are asked for:
one little-endian pass_index per pixel, rows top to bottom, 0 for the background.
object_ids maps each pass_index to its node as meta.json does (vork help outputs --all):
node_index and name, gltf_node_index and gltf_node_name for an imported node, and
instance_count for an instanced mesh. IDs sample the pixel centre (vork help outputs
--all). The still takes the RGBA8 reply's limits, refuses provisional and needs a 3D
world. The installation that draws it keeps the ID readback, so a render without it after
one with it installs again: a client that picks often asks for both on every render.

SUPERSEDES
{"id":6,"op":"render",...,"supersedes":5} stops render 5 if it is running or queued.
Render 5 then replies
  {"id":5,"ok":false,"kind":"superseded","superseded_by":6,"error":"render superseded by a later request"}
with no pixels and no files, or with its ordinary reply if it finished first; then 6
runs. Only a colour still (RGBA8 reply, or PNG files without channels, png_depth or
output settings) that passes the checks a request can get without the scene stops its
target early; anything else, or a render queued behind an open, waits its turn. A view
render can stop its target; one with set.camera cannot. A replacement refused by those
checks leaves its target running. A view input std/camera refuses (a negative lens) is
reported by the replacement after its target stopped.

PROGRESSIVE
An RGBA8 still with "sample_budget":N and "set":{"samples":K} starts a fixed-seed exposure
of N samples and returns its first K (result.samples K). Then
  {"id":8,"op":"render","out":{"reply":"rgba8"},"continue_from":7,"set":{"samples":M}}
adds M samples to the exposure request 7 delivered and returns the accumulated picture
(result.samples K+M), equal to one render of that many samples. continue_from names the
last delivered exposure; repeat its other options or omit them, as any change refuses;
the total stays within N. A new exposure, an open or another delivered render ends it.
Progressive renders need an id and refuse provisional.
