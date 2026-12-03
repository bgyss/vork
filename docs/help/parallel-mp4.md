PARALLEL MP4
Render consecutive ranges from frame 0 in separate one-shot calls. Use --no-audio,
inclusive --frame-start/--frame-end, and a separate output directory per worker.
MP4 and WAV ranges include export identity automatically. Use --export-identity
for a full MP4 or for the full timeline with --out mix.wav. The flag conflicts
with --at. Keep each MP4 and WAV with its .meta.json.

Use the same scene, immutable assets, vork build and effective settings (profile
and --set included). The identity covers program sources and their resolved
imports. If an input cannot be identified, the render fails before producing
a chunk. Re-render 0.6.1 parts to get export_identity and payload_sha256.
Stateful cuts require deterministic replay or shared checkpoints.

For the join command and stream requirements use vork help parallel-mp4 --all.
<!-- all -->
vork skills add installs chunk-export.py under .agents/skills/vork/scripts/
and .claude/skills/vork/scripts/. Use Python 3.9+ and FFmpeg 5.1+:
  python3 .agents/skills/vork/scripts/chunk-export.py --frames TOTAL --out movie.mp4 [--audio mix.wav] CHUNK.mp4 ...
List chunks in timeline order. Each needs matching H.264 video-only stream
settings, no B-frames, an initial keyframe and exact timestamps/durations at
render fps. The joiner checks staged-file SHA-256, identities and frame coverage,
copies video and muxes audio once. Allow temporary space for all inputs and output.
Match encoder settings and inspect joins; independent rate control can change
decoded pixels. Compare PSNR when qualifying an encoder setup.
