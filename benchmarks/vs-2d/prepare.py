#!/usr/bin/env python3
"""Stage exact scene inputs and compile browser projects outside the timer."""
import argparse
from copy import deepcopy
from fractions import Fraction
from hashlib import sha256
import json
import math
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess

from fontTools.pens.boundsPen import BoundsPen
from fontTools.svgLib.path import parse_path
from fontTools.ttLib import TTFont

from scenes import (
    BUNDLED, CONTROL_ENGINES, ENCODER_CONTROLS, INPUTS, REAL,
    SYNTHETIC, applicable_engines, synthetic,
)

HERE = Path(__file__).resolve().parent
BROWSER_ENGINES = ("remotion", "hyperframes")


def walk(nodes, prefix=""):
    for index, node in enumerate(nodes):
        label = f"{prefix}{index}"
        yield label, node
        yield from walk(node.get("children", []), f"{label}-")


def gradient(value):
    parts = re.split(r",(?![^()]*\))", value.removeprefix("linear-gradient(").removesuffix(")"))
    direction, *colors = [part.strip() for part in parts]
    if direction.endswith("deg"):
        angle = math.radians(float(direction[:-3]))
        dx, dy = math.sin(angle) / 2, -math.cos(angle) / 2
    elif direction == "to bottom":
        dx, dy = 0, 0.5
    elif direction == "to right":
        dx, dy = 0.5, 0
    else:
        colors.insert(0, direction)
        dx, dy = 0, 0.5
    return {"direction": {"x1": 0.5 - dx, "x2": 0.5 + dx, "y1": 0.5 - dy, "y2": 0.5 + dy},
            "colors": colors}


def fonts_and_images(scene, source, public):
    fonts, bounds, gradients = {}, {}, {}
    copied = {}

    def copy(value):
        if value not in copied:
            file = (source / value).resolve()
            if not file.is_file():
                raise FileNotFoundError(file)
            name = f"{sha256(file.read_bytes()).hexdigest()[:16]}{file.suffix}"
            shutil.copyfile(file, public / name)
            copied[value] = name
        return copied[value]

    for value in scene.get("images", {}).values():
        if "file" in value:
            value["file"] = copy(value["file"])
    for _, program in scene.get("programs", {}).items():
        if "source" in program and isinstance(program["source"], str):
            candidate = source / program["source"]
            if candidate.is_file():
                program["source"] = copy(program["source"])
    def stage_font(value):
        if isinstance(value, list):
            return [stage_font(font) for font in value]
        filename = copy(value)
        if filename not in fonts:
            with TTFont(public / filename) as font:
                ascent = font["hhea"].ascent / font["head"].unitsPerEm
                names = font["name"]
                family = names.getDebugName(16) or names.getDebugName(1)
                weight = font["OS/2"].usWeightClass
            fonts[filename] = {"ascent": ascent, "file": filename, "native_family": family,
                               "native_weight": weight, "family": f"font{len(fonts)}"}
        return filename

    def stage_content(value):
        if isinstance(value, list):
            for run in value:
                if "font" in run:
                    run["font"] = stage_font(run["font"])

    def stage_font_tracks(layers):
        for layer in layers:
            for track in layer.get("tracks", []):
                if track["path"][-1] == "font":
                    for key in track["keys"]:
                        key[1] = stage_font(key[1])
                elif track["path"][-1] == "content":
                    for key in track["keys"]:
                        stage_content(key[1])
                elif track["path"][-1] in {"fill", "stroke"}:
                    for key in track["keys"]:
                        if isinstance(key[1], str) and key[1].startswith("linear-gradient("):
                            gradients[key[1]] = gradient(key[1])

    stage_font_tracks(scene.get("animation", []))
    for label, node in walk(scene["nodes"]):
        if "font" in node:
            node["font"] = stage_font(node["font"])
        stage_content(node.get("content"))
        stage_font_tracks(node.get("animation", []))
        fill = node.get("fill")
        if isinstance(fill, dict) and "image" in fill:
            pen = BoundsPen(None)
            parse_path(node["d"], pen)
            x1, y1, x2, y2 = pen.bounds
            bounds[label] = [x1, y1, x2 - x1, y2 - y1]
        for paint in (fill, node.get("stroke")):
            if isinstance(paint, str) and paint.startswith("linear-gradient("):
                gradients[paint] = gradient(paint)
    return fonts, bounds, gradients


def prepare(name, repo, workspace, engines):
    project = workspace / name
    project.mkdir()
    public = project / "public"
    public.mkdir()
    review = {"content": "nonuniform"}
    if name in REAL or name in BUNDLED or name in ENCODER_CONTROLS:
        path = repo / REAL[name] if name in REAL else INPUTS / name / "scene.json"
        source = path.parent
        scene = json.loads(path.read_text())
        review_path = path.with_suffix(".review.json")
        if review_path.is_file():
            review = json.loads(review_path.read_text())
    else:
        source = project / "generated"
        source.mkdir()
        scene = synthetic(name, source)
    original_size = scene["render"]["resolution"]
    composition = scene["composition"]
    composition.setdefault("viewBox", [0, 0, *original_size])
    render = scene["render"]
    render.update(resolution=[1920, 1080], fps=30)
    frames = round(Fraction(str(render["duration"])) * 30)
    fonts, bounds, gradients = fonts_and_images(scene, source, public)
    vork_scene = public / "vork.json"
    vork_scene.write_text(json.dumps(scene, ensure_ascii=False))
    browser_scene = dict(deepcopy(scene), benchFonts=fonts, benchImageBounds=bounds,
                         benchGradients=gradients)
    (project / "scene.json").write_text(json.dumps(browser_scene, ensure_ascii=False))
    for entry in ("draw.mjs", "remotion.mjs", "hyperframes.mjs"):
        shutil.copyfile(HERE / entry, project / entry)
    html_video = []
    if name == "video-wall":
        for index, node in enumerate(scene["nodes"]):
            image = scene["images"][node["fill"]["image"]]["file"]
            _, _, width, height = bounds[str(index)]
            x, y, _ = node["translation"]
            html_video.append(f'<video id="tile-{index}" src="{image}" muted playsinline '
                              f'data-start="0" data-duration="{frames / 30}" data-track-index="{index + 1}" '
                              f'style="position:absolute;left:{x}px;top:{y}px;'
                              f'width:{width}px;height:{height}px;object-fit:cover"></video>')
    (public / "index.html").write_text(f"""<!doctype html><html><head><meta charset="utf-8">
<style>html,body{{margin:0;overflow:hidden}}#drawing{{width:1920px;height:1080px}}</style>
</head><body>
<div data-composition-id="export" data-start="0" data-duration="{frames / 30}"
data-width="1920" data-height="1080"><div id="drawing"></div>{"".join(html_video)}</div>
<script src="./draw.js"></script></body></html>
""")
    prefix = f"{{work}}/{name}"
    bitrate = "12M"
    is_mac = platform.system() == "Darwin"
    hardware = "videotoolbox" if is_mac else "nvenc"
    remotion_hardware = ["--hardware-acceleration=required"] if is_mac else []
    commands = {
        "vork": {"encoder": f"native H.264 ({hardware}; confirm from render log)",
                 "command": ["vork", "render", f"{prefix}/public/vork.json", "--out", "{out}"]},
        "remotion": {"encoder": "h264_videotoolbox" if is_mac else "libx264",
                     "command": ["{work}/node_modules/.bin/remotion", "render", f"{prefix}/bundle",
                                 "Export", "{out}", f"--video-bitrate={bitrate}", "--muted",
                                 "--log=verbose", *remotion_hardware]},
        "hyperframes": {"encoder": f"h264_{hardware}",
                        "command": ["{work}/node_modules/.bin/hyperframes", "render", f"{prefix}/public",
                                    "--output", "{out}", "--gpu", "--fps", "30",
                                    "--video-bitrate", bitrate]},
    }
    if "fframes" in engines:
        commands["fframes"] = {
            "encoder": "h264_videotoolbox" if is_mac else "libx264",
            "command": ["{work}/vork-suite", f"{prefix}/scene.json", "{out}"],
        }
    # Hash authored inputs, assets and adapter source. Browser build output can contain temp paths.
    inputs = list(p.relative_to(workspace).as_posix() for p in public.iterdir())
    inputs += [f"{name}/{entry}" for entry in
               ("draw.mjs", "remotion.mjs", "hyperframes.mjs", "scene.json")]
    if name in ENCODER_CONTROLS:
        color = bytes(review["rgb"]).hex()
        commands = {
            "vork": commands["vork"],
            "ffmpeg": {"encoder": f"h264_{hardware}", "command": [
                "ffmpeg", "-nostdin", "-hide_banner", "-f", "lavfi", "-i",
                f"color=c=0x{color}:s=1920x1080:r=30", "-frames:v", str(frames),
                "-c:v", f"h264_{hardware}", "-b:v", bitrate, "-g", "60",
                *(["-allow_sw", "0"] if is_mac else ["-preset", "p4"]), "{out}",
            ]},
        }
    for engine in BROWSER_ENGINES:
        if engine in engines:
            subprocess.run(["node", HERE / "bundle.mjs", project, engine], check=True)
    if source.parent == project:
        shutil.rmtree(source)
    return {"id": name, "width": 1920, "height": 1080, "fps": 30, "frames": frames,
            "inputs": inputs, "review": review, "engines": {engine: dict(commands[engine], target_bitrate_bps=12_000_000)
                                          for engine in commands if engine in engines}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("repo", type=Path)
    parser.add_argument("workspace", type=Path, help="new prepared workspace")
    names = [*REAL, *BUNDLED, *SYNTHETIC, *ENCODER_CONTROLS]
    parser.add_argument("--scene", choices=names, action="append")
    parser.add_argument("--engine", choices=["vork", *BROWSER_ENGINES, "fframes"], action="append")
    parser.add_argument("--browser-engines", action="store_true",
                        help="list the browser engines needed for the selected cells without staging")
    args = parser.parse_args()
    fframes = os.environ.get("FFRAMES_BENCH")
    engines = args.engine or ["vork", *BROWSER_ENGINES, *(["fframes"] if fframes else [])]
    schedule = [(name, applicable_engines(
        name, CONTROL_ENGINES if name in ENCODER_CONTROLS and not args.engine else engines,
    )) for name in args.scene or names]
    selected = {engine for _, cell_engines in schedule for engine in cell_engines}
    if "fframes" in selected and not fframes:
        parser.error("FFRAMES_BENCH must point to the pinned vork-suite executable")
    browsers = [engine for engine in BROWSER_ENGINES if engine in selected]
    if args.browser_engines:
        print(" ".join(browsers))
        return

    workspace = args.workspace.resolve()
    workspace.mkdir()
    if browsers:
        (workspace / "node_modules").symlink_to(HERE / "node_modules", target_is_directory=True)
    if "fframes" in selected:
        shutil.copy2(Path(fframes).resolve(), workspace / "vork-suite")
    repo = args.repo.resolve()
    scenes = [prepare(name, repo, workspace, cell_engines) for name, cell_engines in schedule]
    versions = json.loads((HERE / "engines.json").read_text())
    if any("ffmpeg" in scene["engines"] for scene in scenes):
        versions["ffmpeg"] = subprocess.check_output(
            ["ffmpeg", "-version"], text=True).splitlines()[0]
    (workspace / "suite.json").write_text(json.dumps({"versions": versions, "scenes": scenes}, indent=2))


if __name__ == "__main__":
    main()
