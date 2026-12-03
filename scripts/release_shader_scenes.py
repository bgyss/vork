"""Read the release shader workload as data from the revision being prepared."""

import json
from pathlib import Path

MANIFEST = Path("scripts/release-shader-scenes.json")


def release_shader_scenes(root, manifest=None):
    workload = json.loads((manifest or root / MANIFEST).read_text())
    scenes = []
    for name in workload["public"] + workload["private"]:
        path = Path(name)
        scene = root / path
        if path.is_absolute() or ".." in path.parts or not scene.resolve().is_relative_to(root.resolve()):
            raise ValueError(f"release shader fixture escapes the source tree: {name}")
        if not scene.is_file():
            raise ValueError(f"missing release shader fixture: {name}")
        scenes.append(scene)
    if not scenes:
        raise ValueError("empty release shader fixture manifest")
    return scenes
