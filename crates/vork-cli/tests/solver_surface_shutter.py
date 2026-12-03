"""Render a solver's private temperature ramp and check scene-linear radiance."""
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile


def scene(shutter):
    return {
        "version": 2,
        "render": {"resolution": [32, 32], "duration": 2, "fps": 2,
                   "motion_blur": {"shutter": shutter, "position": "start"}},
        "buffers": {"p": {"type": "vec3", "data": [[-4,-4,0],[4,-4,0],[0,4,0]]},
                    "heat": {"type": "f32", "data": [0]}},
        "geometry": {"tri": {"attributes": {"POSITION": "p"}}},
        "programs": {
            "step": {"schedule": "simulation", "dispatch": 3, "source": """
                struct Inputs {};
                void compute(ComputeContext c, Inputs i) {
                    p_store(c.id.x, p_load(c.id.x));
                    if (c.id.x == 0) heat_store(0, heat_load(0) + c.dt * geometry_vertex_count() / 3.);
                }"""},
            "paint": {"source": """
                struct Inputs { float gain = 1.; };
                Closure surface(ShadingContext c, Inputs i) {
                    return unlit(float3(heat_load(0) * i.gain));
                }"""}},
        "materials": {"step": {"program": "step", "inputs": {
            "p": {"buffer": "p"}, "heat": {"buffer": "heat"}}},
            "paint": {"program": "paint", "inputs": {"heat": {"buffer": "heat"}}}},
        "simulation": {"t0": 0, "dt": "1/32", "state": ["p","heat"],
                       "seed": 1, "init": ["step"], "steps": ["step"]},
        "nodes": [{"type": "camera", "name": "camera", "translation": [0,0,3]},
                  {"type": "mesh", "geometry": "tri", "materials": ["paint"]}],
    }


def center_radiance(image):
    raw = subprocess.check_output(["ffmpeg", "-v", "error", "-i", str(image),
                                   "-pix_fmt", "gbrpf32le", "-f", "rawvideo", "-"])
    return struct.unpack_from("<f", raw, 4 * (16 * 32 + 16))[0]


def check(root, shutter, expected):
    source = root / "ramp.json"
    output = root / f"ramp-{shutter}-%06d.exr"
    source.write_text(json.dumps(scene(shutter)))
    subprocess.run([os.environ.get("VORK_BIN", "vork"), "render", str(source), "--at", "0.25", "--profile",
                    "std/path", "--set", "samples=8", "--set", "denoise=false",
                    "--out", str(output)], check=True)
    image, = root.glob(f"ramp-{shutter}-*.exr")
    value = center_radiance(image)
    print(f"shutter={shutter} radiance={value} reference={expected}", flush=True)
    assert abs(value - expected) < 0.015
    if shutter:
        assert 0.71875 - value > 0.20


def check_numeric_edit(root):
    document = scene(0)
    del document["simulation"], document["programs"]["step"], document["materials"]["step"]
    document["buffers"]["heat"]["data"] = [0.5]
    with subprocess.Popen([os.environ.get("VORK_BIN", "vork"), "session"],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as session:
        def send(op, **fields):
            session.stdin.write(json.dumps({"id": 1, "op": op, **fields}) + "\n")
            session.stdin.flush()
            reply = json.loads(session.stdout.readline())
            assert reply["ok"], reply
            return reply

        try:
            for gain in [1, 0.8]:
                document["materials"]["paint"]["inputs"]["gain"] = gain
                reply = send("open", document=document, base=str(root))
                if gain != 1:
                    assert reply["_internal"]["install_count"] == 0, reply
                output = root / f"edit-{gain}-%06d.exr"
                send("render", out=str(output), at=0.25, profile="std/path",
                     set={"samples": 1, "denoise": False})
                image, = root.glob(f"edit-{gain}-*.exr")
                assert abs(center_radiance(image) - 0.5 * gain) < 0.015
        finally:
            session.stdin.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        # Eight midpoints over [1/4, 3/4] land exactly on simulation ticks.
        check(Path(temp), 0, 0.25)
        check(Path(temp), 1, 0.5)
        check_numeric_edit(Path(temp))
