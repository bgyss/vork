"""Compare sun through a saturated pane with ordinary spectral path continuation."""
import json
from pathlib import Path
from statistics import mean
import subprocess
import tempfile

from render_exr import read_exr


def check(work):
    # A white diffuse receiver in the sampled spectrum. Its RGB fallback is
    # black, so a nonzero reference also witnesses wavelength sampling.
    floor = """struct Inputs {};
        Closure surface(ShadingContext ctx, Inputs i) {
            Closure c = {}; c.base_weight=1.; c.base_color=float3(ctx.wavelength>0.);
            c.specular_weight=0.; c.specular_ior=1.; return c;
        }"""
    pane = {"type": "mesh", "name": "pane", "geometry": {"std": "box", "size": [8, 8, .02]},
            "translation": [0, 0, 1], "materials": ["glass"]}
    scene = {
        "version": 2, "render": {"resolution": [32, 32]},
        "materials": {
            "floor": {"program": {"source": floor}},
            "glass": {"inputs": {"transmission_weight": 1, "specular_roughness": 0,
                                 "specular_ior": 1.5, "transmission_color": [.05, .2, .95]}},
        },
        "nodes": [
            {"type": "camera", "translation": [0, 0, .5]},
            {"type": "mesh", "name": "floor", "geometry": {"std": "box", "size": [4, 4, .1]},
             "translation": [0, 0, -.05], "materials": ["floor"]},
            {"type": "light", "name": "sun", "shape": "sun", "energy": 3, "angle": 1.0},
            {"type": "light", "shape": "environment", "energy": 0}, pane,
        ],
    }
    profile = {"version": 2, "base": "std/path", "settings": {"samples": 512, "denoise": False},
               "path": {"adaptive": {"enabled": False}, "bounces": {"total": 3},
                        "sample_clamp": {"direct": 0, "indirect": 0}}}
    (work / "test.profile.json").write_text(json.dumps(profile))
    errors = []
    for name, depth in (("surface", 0), ("absorption", .04)):
        scene["materials"]["glass"]["inputs"]["transmission_depth"] = depth
        patches = []
        for seed, eligible in enumerate((False, True)):
            # At depth three only diffuse -> transmission -> transmission can
            # reach this disk. Glossy visibility is unused by that path, but
            # the pane estimator requires it at both crossings.
            pane["visible_glossy"] = eligible
            (work / "scene.json").write_text(json.dumps(scene))
            subprocess.run(["vork", "render", "scene.json", "--profile", "test.profile.json",
                            "--set", f"seed={17 + seed}", "--at", "0", "--exr-codec", "none",
                            "--out", "frame.%06d.exr"], cwd=work, check=True)
            channels, _, _ = read_exr(work / "frame.000000.exr")
            patches.append([mean(channels[c]) for c in "RGB"])
        ordinary, connected = patches
        assert max(ordinary) > .1, ordinary
        error = max(abs(a-b) for a, b in zip(ordinary, connected)) / max(ordinary)
        print(f"{name}: ordinary {ordinary}, pane {connected}, relative error {error:.6f}", flush=True)
        errors.append(error)
    assert max(errors) < .025, errors


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        check(Path(directory))
