"""Render small witnesses for installed material bindings and camera controls."""
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[3]
FOG = """struct Inputs {};
MediumCoefficients medium(MediumContext c, Inputs i) {
    MediumCoefficients m={}; m.absorption=float3(.2); return m;
}
Closure surface(ShadingContext c, Inputs i) { return unlit(float3(1.,0.,0.)); }"""


class MaterialControls(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)

    def render(self, doc, profile, channel="color"):
        source = self.directory / "scene.json"
        frame = self.directory / "frame.png"
        source.write_text(json.dumps(doc))
        subprocess.run(["vork", "render", str(source), "--profile", "std/"+profile,
                        "--set", "resolution=32x32", "--set", "samples=1",
                        "--channels", channel, "--out", str(frame)], check=True)
        return frame

    @staticmethod
    def pixel(frame):
        data = subprocess.check_output(["ffmpeg", "-v", "error", "-i", str(frame),
                                        "-pix_fmt", "rgb24", "-f", "rawvideo", "-"])
        offset = 3*(16*32+16)
        return tuple(data[offset:offset+3])

    def plane(self):
        return {"version": 2, "geometry": {"g": {"std": "box", "size": [2, 2, .1]}},
                "materials": {"plain": {}}, "nodes": [
                    {"type": "camera", "translation": [0, 0, 3]},
                    {"type": "mesh", "geometry": "g", "materials": ["plain"]}]}

    def test_medium(self):
        for kind in ("implicit-unused", "computed-unused", "implicit-used"):
            with self.subTest(kind=kind):
                doc = self.plane()
                node = doc["nodes"][1]
                node["name"] = "carrier"
                if kind.startswith("implicit"):
                    implicit = json.loads((ROOT/"scenes/greenlight/implicit-emitter.json").read_text())
                    doc["buffers"] = implicit["buffers"]
                    doc["geometry"]["g"] = implicit["geometry"]["source"]
                else:
                    doc["buffers"] = {"translations": {"type":"vec3","data":[[0,0,0]]},
                                      "live":{"type":"u32","data":[1]}}
                    node["instances"] = {"attributes":{"TRANSLATION":"translations"},"count":"live"}
                doc["programs"] = {"fog":{"source":FOG}}
                if kind == "computed-unused":
                    doc["programs"]["place"] = {"schedule":"frame","dispatch":1,
                        "source":"""struct Inputs {};
void compute(ComputeContext ctx, Inputs i) { live_store(0,1); }"""}
                    doc["materials"]["place"] = {"program":"place","inputs":{"live":{"buffer":"live"}}}
                doc["materials"]["fog"] = {"program":"fog"}
                used = kind == "implicit-used"
                node["materials"] = ["fog"] if used else ["plain","fog"]
                frame = self.render(doc, "final")
                warnings = json.loads(Path(str(frame)+".meta.json").read_text())["warnings"]
                carriers = [w["requested"]["node"] for w in warnings
                            if w["code"] == "raster_approximation"
                            and w["requested"]["feature"] == "participating media"]
                self.assertEqual(carriers, ["`carrier`"] if used else [])
                if used:
                    red, green, blue = self.pixel(frame)
                    self.assertGreater(red, max(green, blue)+30)

    def test_normal(self):
        doc = self.plane()
        doc["programs"] = {"tilt":{"source":"""struct Inputs {};
Closure surface(ShadingContext ctx, Inputs i) {
    Closure c={}; c.geometry_normal=normalize(float3(.8,0,.6)); return c;
}"""}}
        doc["materials"]["plain"] = {"program":"tilt"}
        normals = []
        for profile in ("final", "path", "path", "path"):
            if len(normals) == 2:
                doc["nodes"].append({"type":"light","shape":"point","radius":.1,
                                     "visible_camera":True,"energy":1,"translation":[1000,1000,1000]})
            # Request coverage explicitly, then check that exporting the normal
            # alone carries the same internal depth and ID dependencies.
            channels = "color,view_normal" if len(normals) == 3 else "color,depth,object_index,view_normal"
            self.render(doc, profile, channels)
            normals.append(self.pixel(self.directory/"frame.view_normal.png"))
        self.assertGreater(normals[0][0], normals[0][1]+30)
        for candidate in normals[1:]:
            self.assertLessEqual(max(abs(a-b) for a,b in zip(normals[0],candidate)), 2, normals)

    def test_reflection(self):
        doc = self.plane()
        shader = ROOT/"scripts/tests/lit-reflection/w_lit.slang"
        doc["programs"] = {"paint":{"source":shader.read_text()}}
        doc["materials"] = {name:{"program":"paint","inputs":{"mode":mode}}
                            for name,mode in (("flat",0),("mirror",1))}
        doc["programs"]["flat"] = {"source": """struct Inputs {};
Closure surface(ShadingContext ctx, Inputs i) { Closure c={}; return c; }
Closure lit(ShadingContext ctx, Inputs i, Lighting l) { return unlit(float3(.5)); }"""}
        doc["materials"]["flat"] = {"program":"flat"}
        witness = ROOT/"crates/vork-render/tests/fixtures/gltf-conventions/s09/witness.gltf"
        (self.directory/"mesh.gltf").write_bytes(witness.read_bytes())
        doc["buffers"] = {"p":{"type":"vec3","data":[[-1,-1,0],[1,-1,0],[0,1,0]]}}
        doc["geometry"]["g"] = {"attributes":{"POSITION":"p"}}
        for imported in (False, True):
            for used in (False, True):
                with self.subTest(imported=imported, used=used):
                    if imported:
                        doc["nodes"][1] = {"type":"asset","file":"mesh.gltf",
                            "materials":{"*":"mirror","#0":"mirror" if used else "flat"}}
                    else:
                        doc["nodes"][1]["materials"] = ["flat","mirror"]
                        doc["geometry"]["g"]["material_ranges"] = [
                            {"start":0,"count":3,"material_index":int(used)}]
                    frame = self.render(doc, "previs")
                    warnings = json.loads(Path(str(frame)+".meta.json").read_text())["warnings"]
                    self.assertEqual(any(w["code"]=="lit_environment_reflections" for w in warnings), used)


if __name__ == "__main__":
    unittest.main()
