#!/usr/bin/env python3
"""Compare lit emission, cutout misses and colored glass prefixes in linear RGB."""
import argparse
import cmath
import copy
import json
import math
import subprocess
import sys
import tempfile
import traceback
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from itertools import islice
from pathlib import Path
from statistics import mean

from render_exr import read_exr


FIXTURE = (Path(__file__).resolve().parents[1] / "crates/vork-render/tests/fixtures"
           / "path-dispersion/sensor-lit-reads.json")


def render(binary, directory, name, scene, samples, seed=17):
    source = directory / (name + ".json")
    source.write_text(json.dumps(scene))
    subprocess.run([binary, "render", source, "--profile", "std/path", "--exr-codec", "none",
                    "--set", f"samples={samples}", "--set", f"seed={seed}", "--set", "denoise=false",
                    "--out", directory / (name + ".%06d.exr"), "--at", "0"], check=True)
    picture, = directory.glob(name + ".*.exr")
    channels, _, _ = read_exr(picture)
    return list(zip(*(channels[key] for key in "RGB")))


def means(pixels):
    return tuple(map(mean, zip(*pixels)))


def test_lit_sensor(binary, directory, scene):
    _, card, env = scene["nodes"]
    env["energy"] = 0
    card["materials"] = ["lit-reads"]
    program = scene["programs"]["lit-reads"]
    program["source"] = program["source"].replace(
        "struct Inputs {};", "struct Inputs { float attempted_dispersion; };"
    ).replace("return unlit(.7*light.direct);", """
        Closure c=unlit(float3(1.,.1,.01));
        c.transmission_weight=1.;
        c.transmission_dispersion_scale=i.attempted_dispersion;
        return c;""")
    inputs = {"attempted_dispersion": 1.}
    scene["materials"]["lit-reads"]["inputs"] = inputs
    scene["nodes"].append(dict(type="mesh", name="offscreen", geometry="quad",
                               translation=[10000, 0, 0], materials=["dispersion"]))
    sensor = means(render(binary, directory, "sensor", scene, 1024))
    camera_program = scene["programs"]["sensor-camera"]
    camera_program["source"] = camera_program["source"].replace(
        "float3 sensor(SensorContext c,Inputs i) {\n    return float3(1.);\n}", "")
    default = means(render(binary, directory, "default", scene, 1024))
    assert default[0] > default[1] + .2, default
    assert max(abs(a-b) for a, b in zip(sensor, default)) < .03, (sensor, default)

    # Reading wavelength at the detector starts spectral transport at the camera.
    eager_program = scene["programs"]["sensor-camera"]
    eager_program["source"] += "\nfloat3 sensor(SensorContext c, Inputs i) { return float3(c.wavelength>0. ? 1.:0.); }"
    eager = means(render(binary, directory, "eager-lit", scene, 1024, seed=41))
    # The lit ABI discards transmission. Removing its attempted dispersion
    # must give the same emission even with spectral transport already active.
    inputs["attempted_dispersion"] = 0.
    eager_control = means(render(binary, directory, "eager-control", scene, 1024, seed=41))
    assert max(eager) > .5 and eager == eager_control, (eager, eager_control)
    print("lit RGB and camera-spectral means", sensor, eager, flush=True)


def test_hole(binary, directory, scene):
    for thin in (True, False):
        case = copy.deepcopy(scene)
        camera, card, _ = case["nodes"]
        shape = "sheet" if thin else "solid"
        if not thin:
            # Clip between the entry and exit faces so a miss cannot encounter
            # another independently sampled surface on the back of the box.
            camera["material"] = {"program": "std/camera", "inputs": {"clip_end": 5}}
            card.update(geometry={"std": "box", "size": [24, 24, 1]}, scale=[1, 1, 1])
        glass = case["materials"]["dispersion"]
        glass["inputs"].update(geometry_thin_walled=thin, geometry_opacity=.5)
        holes = render(binary, directory, shape, case, 1)
        glass["inputs"] = dict(base_weight=0, specular_weight=0,
                               geometry_opacity=.5, geometry_thin_walled=thin)
        mask = render(binary, directory, shape + "-mask", case, 1)
        rejected = [p for p, m in zip(holes, mask) if min(m) > .5]
        accepted = [p for p, m in zip(holes, mask) if max(m) < .01]
        assert min(len(accepted), len(rejected)) > len(mask) // 4, shape
        assert all(max(p)-min(p) < .0001 and min(p) > .5 for p in rejected), shape
        assert any(max(p)-min(p) > .1 for p in accepted), shape


def test_prefix(binary, directory, scene):
    camera, card, env = scene["nodes"]
    env["energy"] = 0
    scene["materials"]["dispersion"]["inputs"].update(
        geometry_thin_walled=True, emission_color=[1, 1, 1], emission_luminance=1)
    for z, (name, tint) in enumerate([("red", [1, 0, 0]), ("green", [0, 1, 0])], 1):
        scene["materials"][name] = {"inputs": dict(
            base_weight=0, transmission_weight=1, transmission_color=tint,
            geometry_thin_walled=True, specular_roughness=0, specular_ior=1)}
        scene["nodes"].append(dict(card, name=name, materials=[name], translation=[0, 0, z]))
    camera["material"] = {"program": "sensor-camera"}
    prefix = means(render(binary, directory, "prefix", scene, 1024))
    program = scene["programs"]["sensor-camera"]
    program["source"] = program["source"].replace("return float3(1.);",
                                                  "return float3(c.wavelength>0. ? 1.:0.);")
    control = means(render(binary, directory, "control", scene, 1024, seed=41))
    assert max(control) > .01, control
    assert max(abs(a-b) for a, b in zip(prefix, control)) < .005, (prefix, control)


def test_participating_slab_prefix(binary, directory, scene):
    camera, _, env = scene["nodes"]
    env["energy"] = 0
    scene["materials"]["dispersion"]["inputs"].update(
        geometry_thin_walled=True, emission_color=[1, 1, 1], emission_luminance=1)
    scene["materials"]["slab"] = {"inputs": dict(transmission_weight=1, specular_ior=1,
        specular_roughness=0, transmission_color=[.01, .81, .36], transmission_depth=1)}
    scene["nodes"].append(dict(type="mesh", name="slab", materials=["slab"],
        geometry={"std": "box", "size": [10, 10, 1]}, translation=[0, 0, 2]))
    camera["material"] = {"program": "sensor-camera"}
    clear = means(render(binary, directory, "beer", scene, 1024))
    scene["materials"]["slab"]["inputs"]["transmission_scatter"] = [1e-6]*3
    participating = means(render(binary, directory, "participating", scene, 1024))
    # Independent spectral transport from the camera through the same solid.
    program = scene["programs"]["sensor-camera"]
    program["source"] = program["source"].replace("return float3(1.);",
                                                  "return float3(c.wavelength>0. ? 1.:0.);")
    reference = means(render(binary, directory, "spectral", scene, 1024, seed=41))
    assert max(reference) > .1, reference
    for beam in (clear, participating):
        assert max(abs(a-b) for a, b in zip(beam, reference)) < .02, (beam, reference)


def test_far_clip_prefix(binary, directory, _scene):
    # The camera starts inside a neutral participating solid. Only world fog
    # remains beyond 5 cm. A scattered ray can then hit the second shell and
    # promote its deferred prefix before seeing the surrounding emitter.
    glass = dict(base_weight=0, transmission_weight=1, specular_roughness=0, specular_ior=1.01)
    shell = dict(glass)
    scene = {"version": 2, "render": {"resolution": [48, 48], "background": [0, 0, 0]},
             "materials": {
                 "owner": {"inputs": dict(glass, transmission_depth=1, transmission_color=[.1]*3,
                                          transmission_scatter=[1e-6]*3)},
                 "shell": {"inputs": shell},
                 "lamp": {"inputs": dict(base_weight=0, specular_weight=0, emission_luminance=1)},
                 "world": {"program": {"source": """struct Inputs {};
                     MediumCoefficients medium(MediumContext c, Inputs i) {
                         MediumCoefficients m={}; m.scattering=float3(.45); m.absorption=float3(.05); return m;
                     }"""}},
             },
             "nodes": [dict(type="camera", material={"program": "std/camera", "inputs": {
                           "clip_start": .001, "clip_end": .05}}),
                       dict(type="light", shape="environment", medium="world", energy=0)]}
    for material, radius in (("owner", 2), ("lamp", 3), ("shell", 2.2)):
        scene["nodes"].append(dict(type="mesh", materials=[material],
                                   geometry=dict(std="sphere", radius=radius, segments=32, rings=16)))
    # Negligible dispersion selects the wavelength route while preserving the
    # achromatic scene's irradiance. The RGB render never uses a spectral prefix.
    reference = mean(means(render(binary, directory, "far-rgb", scene, 128, seed=17)))
    shell["transmission_dispersion_scale"] = 1e-6
    deferred = mean(means(render(binary, directory, "far-deferred", scene, 128, seed=41)))
    print("clipped interior RGB and deferred means", reference, deferred, flush=True)
    assert reference > .01 and abs(deferred / reference - 1) < .1, (reference, deferred)


def test_coloured_owner_prefix(binary, directory, _scene):
    # Start inside glass. World scattering can redirect a clipped camera ray
    # toward the emissive dispersive shell, promoting the prefix after the clip.
    # Forward scattering keeps its transmitted light measurable at both distances.
    sensor = json.loads(FIXTURE.read_text())["programs"]["sensor-camera"]["source"]
    sensor = sensor.replace("struct Inputs {};", "struct Inputs { float clip_end; };")
    sensor = sensor.replace("1000.0/dot", "i.clip_end/dot")
    eager_sensor = sensor.replace(
        "return float3(1.);", "return float3(c.wavelength>0. ? 1.:0.);")
    glass = dict(base_weight=0, transmission_weight=1, specular_roughness=0, specular_ior=1.01)
    scene = {"version": 2, "render": {"resolution": [32, 32]},
             "programs": {"camera": {"source": sensor}},
             "materials": {
                 "owner": {"inputs": dict(glass, transmission_depth=1,
                     transmission_color=[.06, .81, .36], transmission_scatter=[1e-6]*3)},
                 "shell": {"inputs": dict(glass, transmission_dispersion_scale=1e-6, geometry_thin_walled=True, emission_luminance=1)},
                 "opaque": {"inputs": dict(base_weight=1)},
                 "world": {"program": {"source": """struct Inputs {};
                     MediumCoefficients medium(MediumContext c, Inputs i) {
                         MediumCoefficients m={}; m.anisotropy=.95; m.scattering=float3(.45); m.absorption=float3(.05); return m;
                     }"""}},
             }}

    def sphere(material, radius, x=0, z=0):
        return dict(type="mesh", materials=[material], translation=[x, 0, z],
                    geometry=dict(std="sphere", radius=radius, segments=32, rings=16))

    # Swapping these draws changes the owner row while preserving solid ID zero.
    owner, foreground = sphere("owner", 2), sphere("opaque", .08, .30, -.9)
    errors = []
    for opaque_first in (False, True):
        scene["nodes"] = [dict(type="camera", material={"program": "camera"}),
                          dict(type="light", shape="environment", medium="world", energy=0)]
        scene["nodes"] += [foreground, owner] if opaque_first else [owner, foreground]
        scene["nodes"] += [sphere("shell", 2.2)]
        for clip in (.25, 5.):
            name = f"owner-{opaque_first}-{clip}"
            scene["nodes"][0]["material"]["inputs"] = {"clip_end": clip}
            scene["programs"]["camera"]["source"] = sensor
            late = means(render(binary, directory, name+"-late", scene, 1024))
            scene["programs"]["camera"]["source"] = eager_sensor
            eager = means(render(binary, directory, name+"-eager", scene, 1024, seed=41))
            print(name, "deferred", late, "camera spectral", eager, flush=True)
            if not (max(eager) > .1 and all(abs(a-b) < .02 for a, b in zip(late, eager))):
                errors.append((name, late, eager))
    assert not errors, errors


def test_film_prefix(binary, directory, scene):
    camera, card, env = scene["nodes"]
    env["energy"] = 0
    scene["materials"]["dispersion"]["inputs"].update(
        geometry_thin_walled=True, emission_color=[1, 1, 1], emission_luminance=1)
    scene["materials"]["film"] = {"inputs": dict(
        base_weight=0, transmission_weight=1, geometry_thin_walled=True,
        specular_roughness=0, specular_ior=1.5,
        thin_film_weight=1, thin_film_thickness=.38, thin_film_ior=2.4)}
    scene["nodes"].append(dict(card, name="film", materials=["film"], translation=[0, 0, 1]))
    camera["material"] = {"program": "sensor-camera"}
    late = means(render(binary, directory, "late", scene, 1024))
    program = scene["programs"]["sensor-camera"]
    program["source"] = program["source"].replace("return float3(1.);",
                                                  "return float3(c.wavelength>0. ? 1.:0.);")
    eager = means(render(binary, directory, "eager", scene, 1024, seed=41))
    print("thin-film RGB means", late, eager, flush=True)
    assert min(eager) > .1 and max(abs(a-b) for a, b in zip(late, eager)) < .015, (late, eager)


def test_film_wavelengths(binary, directory, scene):
    camera, card, env = scene["nodes"]
    camera["material"] = {"program": "sensor-camera"}
    program = scene["programs"]["sensor-camera"]
    wavelengths = (630, 540, 445)
    # A parallel camera gives every ray normal incidence. Detector bands
    # select separate wavelength intervals from the same spectral render.
    bands = ",".join(f"abs(c.wavelength-{nm}.)<1." for nm in wavelengths)
    program["source"] = program["source"].replace("return float3(1.);", f"return float3({bands});")
    program["source"] = program["source"].replace(
        "normalize(c.forward+film.x*c.right+film.y*c.up)", "c.forward")
    env["energy"] = 0
    scene["materials"]["dispersion"]["inputs"] = dict(
        base_weight=0, specular_weight=0, emission_color=[1, 1, 1], emission_luminance=1)
    reference = means(render(binary, directory, "white", scene, 1024))
    scene["materials"]["film"] = {"inputs": dict(
        base_weight=0, specular_weight=0, specular_color=[0, 0, 0], transmission_weight=1, geometry_thin_walled=True,
        specular_roughness=0, specular_ior=1.5,
        thin_film_weight=1, thin_film_thickness=.38, thin_film_ior=2.4)}
    scene["nodes"].append(dict(card, name="film", materials=["film"], translation=[0, 0, 1]))
    film = means(render(binary, directory, "film", scene, 1024))
    # Zero specular weight makes the optical substrate match the incident
    # medium. The Airy formula sums the coherent reflections from both film
    # interfaces, so the lossless air/film/air stack transmits 1 - R.
    a, b = (1-2.4)/(1+2.4), (2.4-1)/(2.4+1)
    for nm, measured, white in zip(wavelengths, film, reference):
        cross = 2*a*b*math.cos(4*math.pi*2.4*380/nm)
        r = (a*a+b*b+cross)/(1+(a*b)**2+cross)
        expected = 1-r
        assert white > 0 and abs(measured/white-expected) < .015, (nm, measured, white, expected)
        print(f"{nm} nm sheet transmittance {measured/white:.6f}, analytic {expected:.6f}", flush=True)

    # Normalize all indices to the exterior glass (1.5) and multiply the
    # physical thickness by 1.5. Snell angles and optical phases are invariant.
    layer = scene["materials"]["film"]["inputs"]
    film_index = 1 / 1.5
    layer["thin_film_ior"] = film_index
    critical = math.asin(film_index)
    for angle, thicknesses in ((math.radians(60), (0, .0001, .025, .1, .3, 2)),
                               (math.radians(35), (.1,)),
                               (critical - .0001, (.1,)), (critical + .0001, (.1,))):
        scene["nodes"][-1]["rotation"] = [0, math.sin(angle/2), 0, math.cos(angle/2)]
        incident = math.cos(angle)
        normal = cmath.sqrt(film_index**2 - math.sin(angle)**2)
        for thickness in thicknesses:
            layer["thin_film_thickness"] = 1.5 * thickness
            name = f"oblique-{angle:.6f}-{thickness}"
            pixels = means(render(binary, directory, name, scene, 1024))
            for nm, measured, white in zip(wavelengths, pixels, reference):
                wave = cmath.exp(4j * math.pi * normal * layer["thin_film_thickness"] * 1000 / nm)
                powers = []
                for admittance in (normal, normal / film_index**2):
                    a = (incident - admittance) / (incident + admittance)
                    powers.append(abs(a * (1 - wave) / (1 - a*a*wave))**2)
                r = mean(powers)
                expected = 1-r
                print(f"{name} {nm} nm sheet T {measured/white:.6f}, analytic {expected:.6f}", flush=True)
                assert abs(measured/white-expected) < .015, (name, nm, measured/white, expected)


def test_walk_cap(binary, directory, scene):
    camera, card, env = scene["nodes"]
    scene["render"]["resolution"] = [8, 8]
    card.update(geometry={"std": "box", "size": [8, 8, 8]},
                translation=[0, 0, -4], scale=[1, 1, 1], materials=["walk"])
    scene["materials"]["walk"] = {"inputs": dict(
        base_weight=1, specular_weight=0, subsurface_weight=1,
        subsurface_color=[0, 1, 1], subsurface_radius=1,
        subsurface_radius_scale=[.0001, 0, 0], subsurface_scatter_anisotropy=.9)}
    scene["nodes"].append(dict(type="mesh", name="offscreen", geometry="quad",
                               translation=[10000, 0, 0], materials=["dispersion"]))
    # Red is the only active flight channel. Its RGB weight vanishes at the
    # first collision. Below 550 nm the sampled albedo is exactly one, so
    # the surviving nonlocal branch retains weight three through the cap.
    scene["programs"]["straight"] = {"source": """
        struct Inputs {};
        PropagationStep propagation(PropagationContext c, Inputs i) {
            PropagationStep s; s.direction=c.direction;
            s.distance=c.position.z<=0. ? .001 : 8.; return s;
        }"""}
    scene["propagation"] = {"program": "straight", "bounds": [[-5,-5,-9],[5,5,1]]}
    source = directory / "cap.json"
    source.write_text(json.dumps(scene))
    run = subprocess.run([binary, "render", source, "--profile", "std/path", "--set",
                          "samples=16", "--set", "denoise=false", "--at", "0", "--out",
                          directory / "cap.%06d.exr"], check=True, capture_output=True, text=True)
    assert "4096-segment limit with residual weight" in run.stderr, run.stderr
    print(next(line for line in run.stderr.splitlines() if "4096-segment limit" in line), flush=True)


def test_height_fog_prefix(binary, directory, scene):
    scene["nodes"][2]["medium"] = "fog"
    scene["materials"]["fog"] = {
        "program": "std/height_fog",
        "inputs": dict(density=.2, falloff=.3, absorption_color=[1, 0, 0], color=[0, 0, 0],
                       density2=.4, falloff2=.1, absorption_color2=[0, 1, 0], color2=[0, 0, 0]),
    }
    test_prefix(binary, directory, scene)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--jobs", type=int, default=1)
    args = parser.parse_args()
    scene = json.loads(FIXTURE.read_text())
    scene["render"]["resolution"] = [32, 32]
    nodes = {n["name"]: n for n in scene["nodes"]}
    nodes["lit-reads"].update(materials=["dispersion"], translation=[0, 0, 0], scale=[10, 10, 1])
    nodes["env"].update(color=[1, 1, 1], energy=1)
    scene["nodes"] = [nodes["camera"], nodes["lit-reads"], nodes["env"]]
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    binary = args.binary.resolve()
    # Start the render groups with the most shader variants first. Each group
    # retains its paired renders, seeds, output directory and assertions.
    tests = (test_coloured_owner_prefix, test_lit_sensor, test_film_wavelengths,
             test_film_prefix, test_far_clip_prefix, test_hole, test_prefix,
             test_height_fog_prefix, test_walk_cap, test_participating_slab_prefix)
    with tempfile.TemporaryDirectory() as directory:
        def run(test):
            case = copy.deepcopy(scene)
            if test != test_lit_sensor:
                del case["nodes"][0]["material"]
            output = Path(directory) / test.__name__
            output.mkdir()
            print(f"Checking {test.__name__}", flush=True)
            test(binary, output, case)

        with ThreadPoolExecutor(max_workers=args.jobs) as workers:
            remaining = iter(tests)
            active = {workers.submit(run, test): test for test in islice(remaining, args.jobs)}
            while active:
                finished, _ = wait(active, return_when=FIRST_COMPLETED)
                failed = False
                for future in finished:
                    test = active.pop(future)
                    if error := future.exception():
                        print(f"{test.__name__} failed", file=sys.stderr, flush=True)
                        traceback.print_exception(error)
                        failed = True
                if failed:
                    return 1
                for test in islice(remaining, len(finished)):
                    active[workers.submit(run, test)] = test
    return 0


if __name__ == "__main__":
    sys.exit(main())
