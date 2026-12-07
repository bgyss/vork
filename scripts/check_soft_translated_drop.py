"""Check a sim/soft drop take with a node named particles exposing soft_p.

Run on a freely falling body placed at Y=8193 m with no collider or body drag.
Pass the expanded scene JSON and its take. Use the canonical 240 Hz step.
"""
import argparse
import json
import math
import struct


def center_y(stream, frame, masses):
    column = next(c for c in frame["columns"] if c["array"]["semantic"] == "POSITION")
    count = column["array"]["count"]
    if count != len(masses):
        raise ValueError("particle probe must expose every simulated particle")
    stream.seek(column["offset"])
    positions = struct.iter_unpack("<fff", stream.read(12 * count))
    return sum(p[1] * mass for p, mass in zip(positions, masses)) / sum(masses)


def check(scene, take):
    nodes = {node.get("name"): node for node in scene["nodes"]}
    probe = scene["geometry"][nodes["particles"]["geometry"]]
    particle_buffer = probe["attributes"]["POSITION"]
    if not particle_buffer.endswith("_p"):
        raise ValueError("particle probe must expose the assembly's particle buffer")
    assembly = particle_buffer.removesuffix("_p")
    surface = nodes[f"{assembly}_surface"]
    assert surface["geometry"] == f"{assembly}_boundary_mesh"
    assert surface["translation"][1] >= 8193, "simulated body must exercise large world coordinates"
    masses = [1 / inverse for inverse in scene["buffers"][f"{assembly}_mass"]["data"]]
    take.seek(-16, 2)
    footer = take.tell()
    index = struct.unpack("<Q", take.read(8))[0]
    take.seek(index)
    frames = json.loads(take.read(footer - index))["outputs"]["particles"]
    initial = center_y(take, frames[0], masses)
    checked = 0
    for frame in frames:
        t = frame["time"][0] / frame["time"][1]
        if not 0.04 <= t <= 0.17:
            continue
        ticks = round(240 * t)
        assert math.isclose(t, ticks / 240), "sample at a canonical tick"
        expected = 9.81 * ticks * (ticks + 1) / (2 * 240**2)
        drop = initial - center_y(take, frame, masses)
        print(f"{t:.5f} s: {drop:.6f} m, expected {expected:.6f} m")
        assert abs(drop - expected) < 0.001, "free-fall displacement exceeds 1 mm tolerance"
        checked += 1
    assert checked >= 2, "need at least two samples in the test interval"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scene", type=argparse.FileType("r"))
    parser.add_argument("take", type=argparse.FileType("rb"))
    args = parser.parse_args()
    check(json.load(args.scene), args.take)
