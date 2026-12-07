"""Check scene-linear fog radiance against independent-seed physical controls."""
import json
import math
import os
from pathlib import Path
from statistics import mean
import subprocess
from tempfile import TemporaryDirectory

from render_exr import read_exr


def box(size, position, inputs):
    return {"type": "mesh", "geometry": {"std": "box", "size": size},
            "translation": position, "materials": [{"inputs": inputs}]}


def scene():
    fog = """import vork;
    struct Inputs {};
    MediumCoefficients medium(MediumContext ctx, Inputs i) {
        MediumCoefficients m = {}; m.scattering = float3(.12); return m;
    }"""
    return {"version": 2, "render": {"resolution": [32, 32]},
            "nodes": [{"type": "camera", "translation": [0, 0, 3], "target": [0, 0, 0],
                       "material": {"program": "std/camera", "inputs": {
                           "projection": "ortho", "ortho_scale": .02}}},
                      {"type": "light", "shape": "environment", "energy": 0},
                      {"type": "mesh", "geometry": {"std": "box", "size": [2, 2, .5]},
                       "materials": [{"program": {"source": fog}}]}]}


def render(name, model, seed, depth, indirect):
    profile = {"version": 3, "base": "std/path", "reconstruct": "none",
               "sampling": {"samples": 1024, "noise_target": None, "seed": seed},
               "secondary": {"bounces": depth, "indirect_clamp": indirect}}
    Path("fog.json").write_text(json.dumps(model))
    Path("fog.profile.json").write_text(json.dumps(profile))
    subprocess.run(["vork", "render", "fog.json", "--profile", "fog.profile.json",
                    "--at", "0", "--exr-codec", "none", "--out", name+".%06d.exr"], check=True)
    channels, _, _ = read_exr(name+".000000.exr")
    rgb = [mean(channels[c]) for c in "RGB"]
    assert all(map(math.isfinite, rgb)), rgb
    print(name, rgb, flush=True)
    return rgb


def glass():
    model = scene()
    model["nodes"].append({"type": "light", "shape": "point", "translation": [.6, 0, .6],
                           "radius": 0, "energy": 100, "color": [1, .03, .01]})
    inputs = {"base_weight": 0, "transmission_weight": 1, "specular_roughness": 0,
              "specular_ior": 1.5, "transmission_dispersion_abbe_number": 5}
    model["nodes"].append(box([2, 2, .1], [0, 0, -.4], inputs))
    # No continuation or finite emitter highlight can light the slab itself.
    inputs["transmission_dispersion_scale"] = 0
    reference = render("ordinary", model, 41, 0, 10)
    inputs["transmission_dispersion_scale"] = 1
    measured = render("dispersive", model, 79, 0, 10)
    assert reference[0] > .001
    return max(abs(a-b) for a, b in zip(reference, measured)) / max(reference)


def families():
    model = scene()
    # The camera looks away from the fog at a small perfect mirror. Every
    # fog vertex is indirect. The tilted sun and offset emitter miss the mirror.
    model["nodes"][0]["target"] = [0, 0, 4]
    model["nodes"].append(box([.2, .2, .02], [0, 0, 4], {
        "base_color": [1, 1, 1], "base_metalness": 1, "specular_roughness": 0}))
    model["nodes"].append({"type": "light", "shape": "sun", "angle": 0,
                           "rotation": [0, .1, 0, math.sqrt(.99)], "energy": 8*4*math.pi})
    # A 1 m² emitter viewed almost face-on from about 10 m subtends .01 sr.
    model["nodes"].append({"type": "mesh", "translation": [-2, 0, 10], "geometry": {
        "attributes": {"POSITION": {"type": "vec3", "data": [
            [-.5, -.5, 0], [-.5, .5, 0], [.5, .5, 0], [.5, -.5, 0]]}},
        "indices": {"type": "u32", "data": [0, 1, 2, 0, 2, 3]}},
        "materials": [{"inputs": {"base_weight": 0, "specular_weight": 0,
                                   "emission_color": [1, 1, 1], "emission_luminance": 10000}}]})
    reference = render("unclamped", model, 41, 1, 0)
    measured = render("clamped", model, 79, 1, 10)
    # The collision probability is 1-exp(-.12*.5). Either source alone
    # gives less than .5 in the image, so the control must see both.
    assert min(reference) > .7, reference
    return max(abs(a/b-1) for a, b in zip(measured, reference))


if __name__ == "__main__":
    with TemporaryDirectory() as directory:
        os.chdir(directory)
        spectral, clamp = glass(), families()
    print(f"Relative errors: spectrum={spectral:.6f}, families={clamp:.6f}", flush=True)
    assert spectral < .02 and clamp < .02
