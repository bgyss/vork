#!/usr/bin/env python3
"""End-to-end chunk export regression. Run each case separately on a GPU, then run check."""
import argparse
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import wave
import zlib

CASES = ("first", "second", "scene", "asset", "override", "build", "mix", "other-mix")
PROGRAM_CASES = ("program-first", "program-second", "program-root", "program-import", "program-mix", "program-missing")
FOG_CASES = ("fog-first", "fog-second", "fog-density", "fog-camera", "fog-mix")
FRAME_COUNT = 4
RATE = "30000/1001"


def image(path, rgb):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    path.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(bytes((0, *rgb)), level=0))
        + chunk(b"IEND", b"")
    )


def render(case, binary, out, other_build):
    base = out / case
    base.mkdir(parents=True, exist_ok=True)
    scene = {
        "version": 2,
        "composition": {"space": "2d", "viewBox": [0, 0, 128, 64]},
        "render": {"resolution": [128, 64], "fps": RATE, "duration": "1001/7500",
                   "background": "#17243a"},
        "images": {"tile": {"file": "tile.png"}},
        "nodes": [
            {"type": "path", "d": "M8 8H120V56H8Z", "fill": {"image": "tile", "fit": "cover"}},
            {"type": "path", "d": "M30 20H96V44H30Z", "fill": "#153348"},
            {"audio": {"file": "tone.wav"}},
        ],
    }
    if case == "scene":
        scene["nodes"][1]["fill"] = "#f5ab35"
    if case == "other-mix":
        scene["nodes"][2]["audio"]["gain"] = 0.5
    if case in PROGRAM_CASES:
        scene["programs"] = {"grade": {"file": "grade.slang"}}
        scene["materials"] = {"grade": {"program": "grade"}}
        scene["composition"]["compositor"] = ["grade"]
        scale = "0.5" if case == "program-root" else "1.0"
        red = "0.9" if case == "program-import" else "0.3"
        (base / "grade.slang").write_text(
            "import vork; import palette;\n"
            "struct Inputs {};\n"
            f"float4 composite(CompositeContext c, Inputs i) {{ return float4({scale} * color(), 1.0); }}\n"
        )
        (base / "palette.slang").write_text(
            "module palette; import colors;\npublic float3 color() { return gradeColor(); }\n"
        )
        (base / "colors.slang").write_text(
            f"module colors; public float3 gradeColor() {{ return float3({red}, 0.6, 0.8); }}\n"
        )
    if case in FOG_CASES:
        scene = {
            "version": 2,
            "render": {"resolution": [128, 64], "fps": RATE, "duration": "1001/7500",
                       "camera": "wide"},
            "geometry": {
                "card": {"attributes": {"POSITION": {
                    "type": "vec3", "data": [[-1, -1, 0], [1, -1, 0], [0, 1, 0]],
                }}},
            },
            "materials": {
                "mist": {"program": "std/height_fog", "inputs": {
                    "density": 0.7 if case == "fog-density" else 0.2,
                    "color": [0.5, 0.6, 0.8], "falloff": 0.0,
                }},
            },
            "nodes": [
                {"type": "camera", "name": "wide", "translation": [0, 0, 5]},
                {"type": "camera", "name": "close", "translation": [0, 0, 3]},
                {"type": "light", "shape": "environment", "medium": "mist", "energy": 0.5},
                {"type": "light", "shape": "sun", "energy": 1},
                {"type": "mesh", "geometry": "card"},
                {"audio": {"file": "tone.wav"}},
            ],
        }
    (base / "scene.json").write_text(json.dumps(scene))
    tile = base / "tile.png"
    image(tile, (55, 192, 142))
    original = tile.stat()
    if case == "asset":
        image(tile, (152, 56, 203))
    os.utime(tile, ns=(original.st_atime_ns, 1000000000000000000))
    if case == "program-missing":
        tile.unlink()

    with wave.open(str(base / "tone.wav"), "wb") as tone:
        tone.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
        tone.writeframes(struct.pack("<96h", *([4000] * 48 + [-4000] * 48)) * 70)

    args = ["--profile", "std/draft"]
    if case in FOG_CASES:
        args = ["--profile", "std/path", "--set", "samples=2"]
        if case != "fog-camera":
            args += ["--set", "camera=close"]
    if case == "override":
        args += ["--set", "seed=1"]
    if case.endswith("mix"):
        args += ["--out", base / "mix.wav", "--export-identity"]
    else:
        start = 0 if case in ("first", "program-first", "program-missing", "fog-first") else 2
        args += ["--out", base / "clip.mp4", "--no-audio", "--frame-start", str(start),
                 "--frame-end", str(start + 1)]
    if case == "build":
        binary = other_build
    if case == "program-second":
        args += ["--export-identity"]
    cmd = [binary, "render", base / "scene.json", *args]
    if case == "program-missing":
        result = subprocess.run(cmd, text=True, capture_output=True)
        assert result.returncode != 0 and "cannot establish export identity" in result.stderr, result.stderr
        assert "tile.png" in result.stderr, result.stderr
        assert not (base / "clip.mp4").exists()
        assert not (base / "clip.mp4.meta.json").exists()
        print(result.stderr.strip())
    else:
        subprocess.run(cmd, check=True)


def packets(path):
    info = subprocess.check_output([
        "ffprobe", "-v", "error", "-select_streams", "v:0", "-show_packets",
        "-show_data_hash", "sha256", "-of", "json", path,
    ])
    return [packet["data_hash"] for packet in json.loads(info)["packets"]]


def join(stitch, joined, first, part, audio=None, *, expected=None):
    cmd = [sys.executable, stitch, "--frames", str(FRAME_COUNT), "--out", joined, first, part]
    if audio:
        cmd += ["--audio", audio]
    result = subprocess.run(cmd, text=True, capture_output=True)
    if expected is None:
        assert result.returncode == 0, result.stderr
    else:
        assert result.returncode == 1 and expected in result.stderr, result.stderr


def check_programs(out, stitch):
    first = out / "program-first" / "clip.mp4"
    second = out / "program-second" / "clip.mp4"
    joined = out / "program-joined.mp4"
    wav = out / "program-mix" / "mix.wav"
    join(stitch, joined, first, second, wav)
    assert packets(joined) == packets(first) + packets(second)
    good_output = joined.read_bytes()
    for case in ("program-root", "program-import"):
        join(stitch, joined, first, out / case / "clip.mp4", expected="export identity differs")
    assert joined.read_bytes() == good_output
    print("Matching file programs joined with WAV and unchanged H.264 packets. "
          "Changed root and transitive import refused.")


def check_fog(out, stitch):
    first = out / "fog-first" / "clip.mp4"
    second = out / "fog-second" / "clip.mp4"
    joined = out / "fog-joined.mp4"
    wav = out / "fog-mix" / "mix.wav"
    join(stitch, joined, first, second, wav)
    assert packets(joined) == packets(first) + packets(second)
    good_output = joined.read_bytes()
    for case in ("fog-density", "fog-camera"):
        join(stitch, joined, first, out / case / "clip.mp4", expected="export identity differs")
    assert joined.read_bytes() == good_output
    print("Matching world fog and camera override joined with WAV and unchanged H.264 packets. "
          "Changed fog density and camera refused.")


def check(out, stitch):
    first = out / "first" / "clip.mp4"
    second = out / "second" / "clip.mp4"
    joined = out / "joined.mp4"
    wav = out / "mix" / "mix.wav"

    def join_part(part, audio=None, *, expected=None):
        join(stitch, joined, first, part, audio, expected=expected)

    join_part(second)
    join_part(second, wav)
    assert packets(joined) == packets(first) + packets(second)
    good_output = joined.read_bytes()
    for case in ("scene", "asset", "override", "build"):
        join_part(out / case / "clip.mp4", expected="export identity differs")
    join_part(second, out / "other-mix" / "mix.wav", expected="export identity differs")
    for correct, other in [(second, out / "scene" / "clip.mp4"), (wav, out / "other-mix" / "mix.wav")]:
        wrong = out / ("mispaired" + correct.suffix)
        shutil.copyfile(other, wrong)
        shutil.copyfile(str(correct) + ".meta.json", str(wrong) + ".meta.json")
        if correct == wav:
            join_part(second, wrong, expected="payload digest differs")
        else:
            join_part(wrong, expected="payload digest differs")
    legacy = out / "old.mp4"
    metadata = json.loads(second.with_name("clip.mp4.meta.json").read_text())
    del metadata["export_identity"]
    legacy.with_name("old.mp4.meta.json").write_text(json.dumps(metadata))
    join_part(legacy, expected="no supported export identity")
    assert joined.read_bytes() == good_output
    print("Matching chunks and WAV joined with unchanged H.264 packets. "
          "Scene, asset, override, build, WAV and legacy sidecar cases refused.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=shutil.which("vork"))
    parser.add_argument("--other-build", type=Path, help="Executable with a different embedded build version for the build case")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--stitch", type=Path)
    checks = {"check": check, "check-programs": check_programs, "check-fog": check_fog}
    parser.add_argument("case", choices=(*CASES, *PROGRAM_CASES, *FOG_CASES, *checks))
    args = parser.parse_args()
    if args.case in checks:
        stitch = args.stitch or (Path(__file__).resolve().parents[3]
                                 / "skills" / "vork" / "scripts" / "chunk-export.py")
        checks[args.case](args.out.resolve(), stitch.resolve())
    else:
        if args.case == "build" and args.other_build is None:
            parser.error("the build case needs --other-build")
        render(args.case, args.binary.resolve(), args.out.resolve(),
               args.other_build.resolve() if args.other_build else None)


if __name__ == "__main__":
    main()
