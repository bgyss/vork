"""Compare canonical landing trajectories near zero and at a large translation.

Run in an empty working directory with vork on PATH and the USD reader installed.
"""
import json
import math
from pathlib import Path
import shutil
import struct
import subprocess

PATCH = Path(__file__).parent / "fixtures" / "soft-contact-patch.usda"


def landing(name, distance):
    # Sixteen small triangles exercise the bounds hierarchy as well as contact.
    points = [[(x - 2) * .0001, 0, (z - 1) * .0003] for x in range(5) for z in range(3)]
    indices = []
    for x in range(4):
        for z in range(2):
            i = 3 * x + z
            indices.extend([i, i + 1, i + 4, i, i + 4, i + 3])
    scene = {
        "version": 2,
        "buffers": {"positions": {"type": "vec3", "data": points},
                    "normals": {"type": "vec3", "data": [[0, 1, 0]] * len(points)},
                    "indices": {"type": "u32", "data": indices}},
        "geometry": {"platform": {"attributes": {"POSITION": "positions", "NORMAL": "normals"}, "indices": "indices"}},
        "nodes": [{"type": "asset", "name": "patch", "file": PATCH.name,
                   "translation": [distance, distance, 0]},
                  {"name": "placement", "translation": [distance, distance, 0],
                   "children": [{"type": "mesh", "name": "floor", "geometry": "platform",
                                 "translation": [0, -.01234, 0]}]},
                  {"type": "camera", "translation": [0, 0, 2]}],
        "animation": [{"tracks": [{"path": ["nodes", "floor", "translation"],
                                   "keys": [[0, [0, -.01234, 0]], [.1, [0, -.01210, 0]]]}]}],
        "render": {"duration": .1, "fps": 240, "resolution": [64, 64]},
    }
    request = Path(name + "-request.json")
    request.write_text(json.dumps({"scene": scene, "options": {
        "name": "soft", "body": "patch", "collider": "floor"}}))
    expanded = json.loads(subprocess.check_output(["vork", "sim", "soft", request]))["scene"]
    expanded["buffers"]["probe_indices"] = {"type": "u32", "data": [0, 1, 2]}
    expanded["geometry"]["probe"] = {"attributes": {"POSITION": "soft_p"}, "indices": "probe_indices"}
    expanded["nodes"].append({"type": "mesh", "name": "particles", "geometry": "probe"})
    source = Path(name + ".json")
    source.write_text(json.dumps(expanded))
    take = Path(name + ".vtake")
    subprocess.run(["vork", "take", "publish", source, "--output", take], check=True)
    with take.open("rb") as stream:
        stream.seek(-16, 2)
        end = stream.tell()
        offset, = struct.unpack("<Q", stream.read(8))
        stream.seek(offset)
        frames = json.loads(stream.read(end - offset))["outputs"]["particles"]
        trajectory = []
        for frame in frames:
            column = next(c for c in frame["columns"] if c["array"]["semantic"] == "POSITION")
            stream.seek(column["offset"])
            trajectory.append(list(struct.iter_unpack("<fff", stream.read(12 * column["array"]["count"]))))
    return trajectory


if __name__ == "__main__":
    shutil.copyfile(PATCH, PATCH.name)
    near = landing("near", 0)
    far = landing("far", 8193)
    assert len(near) == len(far) >= 24
    # Gravity alone drops 49 mm in 0.1 s. The support holds at about -10 mm.
    for trajectory in (near, far):
        assert all(-.012 < p[1] < -.008 for p in trajectory[-1]), trajectory[-1]
    error = max(math.dist(a, b) for left, right in zip(near, far, strict=True)
                for a, b in zip(left, right, strict=True))
    print(f"maximum near/far particle separation {error:.9f} m", flush=True)
    assert error < 0.00002, "translated landing differs by more than 20 micrometres"
