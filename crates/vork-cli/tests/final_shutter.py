"""Compare a moving emissive edge at nominal time and across an exposure."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile


def check(binary, fixture, output):
    scene = json.loads(fixture.read_text())
    track = scene["animation"][0]["tracks"][0]
    track["keys"] = [[0, [-1, 0, 0]], [0.5, [5, 0, 0]]]
    counts = []
    for shutter in (0, 1):
        scene["render"]["motion_blur"]["shutter"] = shutter
        source = output / f"edge-{shutter}.json"
        source.write_text(json.dumps(scene))
        picture = source.with_suffix(".png")
        subprocess.run([binary, "render", str(source), "--profile", "std/final",
                        "--at", "0.25", "--set", "denoise=false", "--set", "samples=8",
                        "--out", str(picture)], check=True)
        pixels = subprocess.check_output([
            "ffmpeg", "-v", "error", "-i", str(picture), "-frames:v", "1",
            "-pix_fmt", "rgb24", "-f", "rawvideo", "-",
        ])
        assert len(pixels) == 97 * 97 * 3
        row = pixels[48 * 97 * 3 : 49 * 97 * 3 : 3]
        low, high = min(row), max(row)
        assert high - low > 80, "emissive edge is missing"
        counts.append(sum(low + 8 < value < high - 8 for value in row))
    print("Intermediate edge pixels, closed and open shutter:", counts, flush=True)
    assert counts[1] >= counts[0] + 4, "moving edge did not broaden during exposure"


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        check(sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3] if len(sys.argv) > 3 else tmp))
