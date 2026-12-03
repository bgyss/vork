"""Run from the fixture directory with vork on PATH. Outputs go to out/."""
import json
from pathlib import Path
import subprocess

scene = json.loads(Path("w_reflect.json").read_text())
output = Path("out")
output.mkdir(exist_ok=True)
failures = []
for profile in ("final", "previs", "path"):
    images = []
    for tint in ("red", "green"):
        scene["materials"]["ball"]["inputs"]["paint"] = (
            [0.9, 0.2, 0.1] if tint == "red" else [0.2, 0.9, 0.1]
        )
        scene["programs"]["w_lit"]["file"] = "../w_lit.slang"
        source = output / f"{tint}.json"
        source.write_text(json.dumps(scene))
        frame = output / f"{profile}-{tint}.png"
        subprocess.run(["vork", "render", str(source), "--profile", f"std/{profile}",
                        "--set", "seed=7", "--out", str(frame)], check=True)
        # Below the sphere's contact point, inside its mirror image.
        images.append(subprocess.check_output([
            "ffmpeg", "-v", "error", "-i", str(frame), "-vf", "crop=36:22:302:272",
            "-pix_fmt", "rgb24", "-f", "rawvideo", "-",
        ]))
        receipt = json.loads(Path(f"{frame}.meta.json").read_text())
        environment_only = any(w["code"] == "lit_environment_reflections"
                               for w in receipt["warnings"])
    red, green = images
    changes = [red[i] - green[i] + green[i+1] - red[i+1]
               for i in range(0, len(red), 3)]
    mean = sum(changes) / len(changes)
    print(f"{profile} reflected red-to-green change: {mean:.2f}", flush=True)
    if profile == "previs" and environment_only:
        if abs(mean) >= 5:
            failures.append(f"environment-only receipt disagrees with reflected change {mean:.2f}")
    elif mean <= 5:
        failures.append(f"{profile} lost the ball's reflection ({mean:.2f})")
if failures:
    raise AssertionError("\n".join(failures))
