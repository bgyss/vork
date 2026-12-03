#!/usr/bin/env python3
"""Run the clay picture regressions with a packaged vork on a GPU."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from PIL import Image, ImageChops


def scene(inputs=None, **material):
    return {
        "version": 2,
        "materials": {"subject": {"inputs": inputs or {}, **material}},
        "nodes": [
            {
                "type": "camera", "name": "camera", "translation": [0, 0, 4],
                "material": {"program": "std/camera", "inputs": {
                    "use_dof": True, "aperture_fstop": 0.05, "focus_distance": 0.5,
                }},
            },
            {"type": "mesh", "name": "subject", "geometry": {"std": "box"},
             "materials": ["subject"]},
        ],
        "render": {"resolution": [64, 64], "camera": "camera", "background": "transparent", "duration": 2},
    }


class ClayPictures(unittest.TestCase):
    def setUp(self):
        evidence = os.environ.get("VORK_CLAY_OUTPUT_DIR")
        if evidence:
            self.root = Path(evidence)
            self.root.mkdir(parents=True, exist_ok=True)
        else:
            self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))

    def scene_lighting_profile(self):
        profile = self.root / "scene-clay.json"
        profile.write_text(json.dumps({
            "version": 1,
            "base": "std/previs",
            "raster": {
                "pinhole_instant": True,
                "max_direct_lights": 4,
                "scalar_coverage_only": False,
                "emissive_ray_lighting": False,
            },
            "settings": {"seed": 0, "denoise": False},
            "clay": {"albedo": 0.5, "lighting": "scene"},
        }))
        return str(profile)

    def render(self, name, document, samples=8, at=0, profile="std/previs"):
        source = self.root / f"{name}.json"
        output = source.with_suffix(".png")
        source.write_text(json.dumps(document))
        subprocess.run(
            [os.environ.get("VORK_BIN", "vork"), "render", str(source),
             "--profile", profile, "--at", str(at), "--out", str(output),
             "--set", "resolution=64x64", "--set", f"samples={samples}"],
            check=True,
        )
        with Image.open(output) as image:
            return image.convert("RGBA")

    def assert_same(self, first, second, tolerance=1):
        self.assertLessEqual(max(high for _, high in ImageChops.difference(first, second).getextrema()), tolerance)

    def test_capture_preserves_clay_and_pinhole(self):
        document = scene({"base_color": [1, 0, 0]})
        reference = self.render("main", document)
        backdrop = reference.getpixel((0, 0))
        self.assertEqual(backdrop[3], 255)
        self.assertGreater(backdrop[0], 0)
        self.assertNotEqual(reference.getpixel((32, 32)), backdrop)
        document["images"] = {"capture": {"render": {
            "camera": "camera", "resolution": [64, 64], "background": "transparent",
        }}}
        document["composition"] = {"space": "3d", "compositor": [{"material": {
            "program": {"source": """
                struct Inputs { Image capture; };
                float4 composite(CompositeContext c, Inputs i) {
                    return compositor_sample(i.capture, c.uv);
                }
            """},
            "inputs": {"capture": {"image": "capture"}},
        }}]}
        actual = self.render("capture", document)
        self.assert_same(reference, actual, tolerance=3)

    def test_clay_glass_normal_and_cutout(self):
        profile = self.scene_lighting_profile()
        matte = scene()
        world = {"type": "light", "shape": "environment", "color": [0.75, 0.1, 0.2], "energy": 2}
        sun = {"type": "light", "shape": "sun", "energy": 1, "angle": 0}
        matte["nodes"].extend([world, sun])
        reference = self.render("matte", matte, profile=profile)

        # A positive transmission track used to bypass clay's static table pruning.
        document = scene({
            "transmission_weight": 1, "base_color": [1, 0, 0],
            "geometry_opacity": 1, "alpha_cutoff": 0.5, "geometry_normal": [0, 1, 0],
        })
        document["nodes"].extend([world, sun])
        document["animation"] = [{"tracks": [
            {"path": ["materials", "subject", "inputs", "transmission_weight"],
             "keys": [[0, 1], [1, 1]]},
            {"path": ["materials", "subject", "inputs", "geometry_normal"],
             "keys": [[0, [0, 1, 0]], [1, [0, 1, 0]]]},
        ]}]
        self.assert_same(reference, self.render("glass", document, profile=profile))
        document["materials"]["subject"]["inputs"]["geometry_opacity"] = 0
        cutout = self.render("cutout", document, profile=profile)
        self.assertEqual(cutout.getchannel("A").getextrema(), (0, 0))

    def test_light_cap_skips_inactive_candidates(self):
        profile = self.scene_lighting_profile()
        document = scene()
        light = {"type": "light", "shape": "sun", "energy": 1}
        document["nodes"].append({"name": "live", **light})
        reference = self.render("live", document, profile=profile)
        self.assertGreater(reference.getpixel((32, 32))[0], 0)
        document["nodes"][2:2] = [
            {"name": "another-zero", **light, "energy": 0},
            {"name": "zero", **light, "energy": 0},
            {"name": "black", **light, "color": [0, 0, 0]},
            {"name": "hidden", **light, "visible": False},
            {"name": "animated-off", **light},
        ]
        document["animation"] = [{"tracks": [{
            "path": ["nodes", "animated-off", "energy"], "keys": [[0, 0], [1, 1]],
        }]}]
        self.assert_same(reference, self.render("capped", document, profile=profile))
        animated = self.render("capped-later", document, at=1, profile=profile)
        self.assertGreater(animated.getpixel((32, 32))[0], reference.getpixel((32, 32))[0])

    def test_authored_shutter_preserves_pinhole_sampling(self):
        document = scene()
        # Slanted edges cross the visibility lattice at different subpixel phases.
        document["nodes"][-1]["rotation"] = [0, 0, 0.258819, 0.965926]
        reference = self.render("closed-shutter", document, at=1)
        document["render"]["motion_blur"] = {"shutter": 1}
        actual = self.render("open-shutter", document, at=1)
        for name in ("open-shutter", "closed-shutter"):
            timings = json.loads((self.root / f"{name}.png.timings.json").read_text())
            self.assertEqual(timings["render_settings"]["samples"], 8)
            self.assertEqual(timings["samples"][0]["sample_count"], 1, name)
        self.assert_same(reference, actual)

    def test_uniform_grey_is_independent_of_object_identity(self):
        document = scene()
        subject = document["nodes"][-1]
        subject["translation"] = [-0.5, 0, 0]
        document["nodes"].append({**subject, "name": "other", "translation": [0.5, 0, 0]})
        image = self.render("uniform-grey", document)
        left, right = image.getpixel((21, 32)), image.getpixel((42, 32))
        self.assertEqual(left[3], 255)
        self.assertEqual(right[3], 255)
        self.assertLessEqual(max(abs(a - b) for a, b in zip(left, right)), 1)


if __name__ == "__main__":
    unittest.main()
