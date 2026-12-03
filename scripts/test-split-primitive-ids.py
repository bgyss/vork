"""Render every face before and after an index edit, then reopen in a fresh worker.

Pass --blas with a vork-render/test-support build to force three BLAS parts.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from render_exr import read_exr


def scene(material_split, polygons=False):
    positions = []
    faces = []
    for face in range(6):
        x, y = face % 3 - 1, 0.5 - face // 3
        if polygons:
            positions.extend([[x-.47, y-.42, 0], [x+.47, y-.42, 0],
                              [x+.47, y+.42, 0], [x-.47, y+.42, 0]])
            faces.extend([face] * 4)
        else:
            positions.extend([[x-.47, y-.42, 0], [x+.47, y-.42, 0], [x, y+.42, 0]])
            faces.extend([face] * 3)
    geometry = {"attributes": {"POSITION": "positions", "face": "faces"}, "indices": "indices"}
    if polygons:
        geometry["face_vertex_counts"] = [4] * 6
    slots = ["first", "second", "third"] if material_split else ["first"]
    if material_split:
        geometry["material_ranges"] = [
            {"start": i*6, "count": 6, "material_index": i} for i in range(3)
        ]
    source = """
import vork;
struct Inputs { Attribute<float> face; Aov ordinal; Aov attribute_value; };
Closure surface(ShadingContext ctx, Inputs i) {
    return unlit(float3(read_attribute(i.face,ctx).value));
}
void aov(ShadingContext ctx, Inputs i, inout AovOutputs output) {
    write_aov(output,i.ordinal,float(ctx.primitive_id));
    write_aov(output,i.attribute_value,read_attribute(i.face,ctx).value);
}"""
    material = {"program": "probe", "inputs": {"face": {"attribute": "face"},
                "ordinal": {"aov": "ordinal"}, "attribute_value": {"aov": "face"}}}
    return {
        "version": 2,
        "render": {"resolution": [96, 96], "aovs": [
            {"name": name, "type": "value"} for name in ["ordinal", "face"]]},
        "programs": {"probe": {"source": source}},
        "materials": {name: material for name in slots},
        "geometry": {"mesh": geometry},
        "buffers": {"positions": {"type": "vec3", "data": positions},
                    "faces": {"type": "f32", "data": faces},
                    "indices": {"type": "u32", "data": list(range(len(positions)))}},
        "nodes": [{"type": "mesh", "geometry": "mesh", "materials": slots},
                  {"type": "camera", "name": "camera", "translation": [0, 0, 4],
                   "material": {"program": "std/camera", "inputs": {
                       "projection": "ortho", "ortho_scale": 3}}}],
    }


def capture(worker, document, folder, label):
    def call(op, **args):
        worker.stdin.write(json.dumps(dict(id=label, op=op, **args)) + "\n")
        worker.stdin.flush()
        reply = json.loads(worker.stdout.readline())
        assert reply["ok"], reply

    call("open", document=document, base=str(folder))
    call("render", out=str(folder / f"{label}-%06d.exr"), profile="std/path", at=0,
         channels=["color", "aov:ordinal", "aov:face"], exr_codec="none",
         set={"samples": 1, "denoise": False})
    image, width, height = read_exr(next(folder.glob(f"{label}*.exr")))
    assert (width, height) == (96, 96)
    return [(image["ordinal.X"][y * width + x], image["face.X"][y * width + x])
            for y in [32, 64] for x in [16, 48, 80]]


def test(blas, polygons=False):
    document = scene(not (blas or polygons), polygons)
    expected = [(i, i) for i in range(6)]
    env = os.environ.copy()
    if blas:
        env["VORK_TEST_BLAS_TRIANGLE_LIMIT"] = "2"
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        def captures(*labels):
            with tempfile.TemporaryFile(mode="w+") as log, subprocess.Popen(
                ["vork", "session"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=log, text=True, env=env,
            ) as worker:
                try:
                    images = []
                    for label in labels:
                        if label == "edited":
                            # Exchange the first and last face in the authored index stream.
                            indices = document["buffers"]["indices"]["data"]
                            indices[:3], indices[-3:] = indices[-3:], indices[:3]
                        images.append(capture(worker, document, folder, label))
                finally:
                    worker.stdin.close()
                    worker.wait()
                    log.seek(0)
                    install_log = log.read()
                    print(install_log, end="", file=sys.stderr)
            if blas:
                parts = [line for line in install_log.splitlines() if line.startswith("test BLAS part ")]
                expected_parts = [f"test BLAS part {start} 2" for start in (0, 2, 4)]
                assert parts == expected_parts * len(labels), (parts, expected_parts, labels)
            return images

        if polygons:
            # Triangulation produces two entries for each authored face.
            initial, = captures("polygon")
            assert initial == expected, (initial, expected)
            return
        initial, edited = captures("initial", "edited")
        fresh, = captures("fresh")
    assert initial == expected, (initial, expected)
    expected[0], expected[-1] = (5, 0), (0, 5)
    assert edited == fresh == expected, (edited, fresh, expected)


def test_compute_only():
    # The bake fixture checks analytic front and back hit IDs 4 and 6. Read
    # its success color through OpenPBR so compute is the only custom stage.
    fixture = Path(__file__).resolve().parents[1] / "crates/vork-render/tests/fixtures/compute-trace.json"
    document = json.loads(fixture.read_text())
    document["geometry"]["unit-box"]["material_ranges"] = [
        {"start": i * 12, "count": 12, "material_index": 0} for i in range(3)
    ]
    del document["programs"]["show"], document["programs"]["invisible"]
    document["materials"]["invisible"] = {"program": "std/openpbr", "inputs": {"geometry_opacity": 0}}
    document["materials"]["show"] = {"program": "std/openpbr", "inputs": {
        "base_weight": 0, "specular_weight": 0, "emission_luminance": 1,
        "emission_color": {"attribute": "COLOR_0", "channel": "rgb"},
    }}
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        (folder / "trace.json").write_text(json.dumps(document))
        subprocess.run(["vork", "render", "trace.json", "--profile", "std/path", "--at", "0",
                        "--set", "samples=1", "--set", "denoise=false", "--exr-codec", "none",
                        "--out", "trace-%06d.exr"], cwd=folder, check=True)
        image, width, height = read_exr(folder / "trace-000000.exr")
        center = (height // 2) * width + width // 2
        rgb = [image[channel][center] for channel in "RGB"]
        assert max(abs(actual - expected) for actual, expected in zip(rgb, [0, 1, 0])) < 0.001, rgb


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--blas", action="store_true")
    blas = parser.parse_args().blas
    test(blas)
    if not blas:
        test(False, polygons=True)
        test_compute_only()
