PARALLEL MP4
Render consecutive ranges from frame 0. In one-shot calls use --no-audio and
inclusive --frame-start/--frame-end. In a Session with a silent scene use
frame_start and frame_end. Give each chunk its own output path. MP4 ranges
from either route and one-shot WAV ranges include export identity automatically.
Use --export-identity for a full one-shot MP4 or for the full timeline with
--out mix.wav. The flag conflicts with --at. Keep each MP4 and WAV with its .meta.json.

Use the same picture inputs, vork build and effective render settings (profile
and --set included) on every worker. The picture identity covers program
sources and resolved imports. A soundtrack-only edit can reuse the picture
chunks. An inferred clock span can still depend on the duration of a sound
source, and a movie used as a texture is a picture input. Use the current
scene and freshly exported WAV to join after changing the mix.
Stateful cuts require deterministic replay or shared checkpoints.
A live simulation re-runs in every chunk and diverges across GPU models, so
chunks from different machines differ at the joins. If vork take publish
captures its outputs (vork help take), publish a take and render the chunks
from it; otherwise render every chunk on one GPU model.

<!-- all -->
<!-- help-reference -->
vork skills add installs chunk-export.py under .agents/skills/vork/scripts/
<!-- /help-reference -->
and .claude/skills/vork/scripts/. Use Python 3.9+ (python, or python3 on some
systems) and FFmpeg 5.1+.
<!-- help-example silent with-audio -->
  python .agents/skills/vork/scripts/chunk-export.py --frames TOTAL --out movie.mp4 [--audio mix.wav] CHUNK.mp4 ...
<!-- /help-example -->
List chunks in timeline order. Each needs matching H.264 video-only stream
settings, no B-frames, an initial keyframe and exact timestamps/durations at
render fps. The joiner checks staged-file SHA-256, picture identity and frame
coverage, copies video and muxes audio once. It does not check that the WAV
comes from the same scene; export it from the scene the chunks were rendered
from. Allow temporary space for all inputs and output.
Match encoder settings and inspect joins; independent rate control can change
decoded pixels. Compare PSNR when qualifying an encoder setup.
