#!/usr/bin/env python3
"""End-to-end chunk export regression. Run each case separately on a GPU, then run check."""
import argparse
import errno
import hashlib
import json
import math
import multiprocessing
import os
from pathlib import Path
import runpy
import shutil
import struct
import subprocess
import sys
import wave
import zlib

CASES = ("first", "second", "scene", "asset", "override", "build", "mix", "other-mix", "full", "full-repeat", "old-full", "changed-sound-picture")
PROGRAM_CASES = ("program-first", "program-second", "program-root", "program-import", "program-mix", "program-missing")
FOG_CASES = ("fog-first", "fog-second", "fog-density", "fog-camera", "fog-mix")
# A 3D screen whose material reads a canvas through images.*.render.
SCREEN_CASES = ("screen-first", "screen-second", "screen-full", "screen-key", "screen-font", "screen-missing")
FONTS = Path(__file__).resolve().parents[3] / "bench" / "realistic" / "coastline-paradox" / "assets" / "fonts"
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
            {"type": "path", "name": "marker", "d": "M30 20H65V44H30Z", "fill": "#153348"},
            {"name": "music", "audio": {"file": "tone.wav"}},
        ],
        "animation": [{"tracks": [
            {"path": ["nodes", "marker", "translation"], "keys": [[0, [0, 0, 0]], [0.1, [32, 0, 0]]]},
            {"path": ["nodes", "music", "audio", "gain"], "keys": [[0, 1], [0.1, 1]]},
        ]}],
    }
    if case == "scene":
        scene["nodes"][1]["fill"] = "#f5ab35"
    remixed = case in ("mix", "full", "full-repeat", "changed-sound-picture")
    if remixed:
        scene["nodes"][2]["audio"].update(file="rebalanced.wav", gain=0.5)
        scene["animation"][0]["tracks"][1]["keys"][1][1] = 0.25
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

    with wave.open(str(base / scene["nodes"][-1]["audio"]["file"]), "wb") as tone:
        tone.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
        level = 6000 if remixed else 4000
        tone.writeframes(struct.pack("<96h", *([level] * 48 + [-level] * 48)) * 70)
    if case == "changed-sound-picture":
        (base / "rebalanced.wav").unlink()

    args = ["--profile", "std/draft"]
    if case in FOG_CASES:
        args = ["--profile", "std/path", "--set", "samples=2"]
        if case != "fog-camera":
            args += ["--set", "camera=close"]
    if case == "override":
        args += ["--set", "seed=1"]
    if case.endswith("mix"):
        args += ["--out", base / "mix.wav", "--export-identity"]
    elif case in ("full", "full-repeat", "old-full"):
        args += ["--out", base / "clip.mp4", "--export-identity"]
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


def screen(case, binary, out):
    base = out / case
    base.mkdir(parents=True, exist_ok=True)
    scene = {
        "version": 2,
        "render": {"resolution": [128, 64], "fps": RATE, "duration": "1001/7500"},
        "images": {"ui": {"render": {"root": "ui", "resolution": [128, 64]}}},
        "materials": {"screen": {"inputs": {"base_color": [0, 0, 0], "emission_color": {"image": "ui"},
                                            "emission_luminance": 1}}},
        "nodes": [
            {"name": "ui", "composition": {"space": "2d"}, "children": [
                {"type": "path", "name": "bg", "d": "M0 0H128V64H0Z", "fill": "#203040"},
                {"type": "text", "name": "label", "content": "AB", "font": "face.ttf", "font-size": 40,
                 "fill": "#ffffff", "translation": [4, 8, 0]},
            ]},
            {"type": "mesh", "name": "panel", "geometry": {"std": "grid", "size": [2, 1]},
             "rotation": {"euler": [1.5708, 0, 0]}, "materials": ["screen"]},
            {"type": "camera", "name": "cam", "translation": [0, 0, 1.2], "target": [0, 0, 0]},
        ],
        "animation": [{"tracks": [
            {"path": ["nodes", "label", "translation"], "keys": [[0, [4, 8, 0]], [0.1, [60, 8, 0]]]},
            {"path": ["nodes", "label", "content"], "keys": [[0, "AB"], [0.05, "BA"]], "interpolation": "STEP"},
        ]}],
    }
    if case == "screen-key":
        scene["animation"][0]["tracks"][1]["keys"][1][1] = "BB"
    (base / "scene.json").write_text(json.dumps(scene))
    face = FONTS / ("RobotoMono-VF.ttf" if case == "screen-font" else "Anton-Regular.ttf")
    if case != "screen-missing":
        shutil.copyfile(face, base / "face.ttf")
    args = [binary, "render", base / "scene.json", "--profile", "std/final", "--out", base / "clip.mp4"]
    if case == "screen-full":
        args += ["--export-identity"]
    else:
        start = 2 if case == "screen-second" else 0
        args += ["--frame-start", str(start), "--frame-end", str(start + 1)]
    result = subprocess.run(args, text=True, capture_output=True)
    if case == "screen-missing":
        assert result.returncode != 0 and "face.ttf" in result.stderr, result.stderr
        assert "rendered image" not in result.stderr, result.stderr
        assert not (base / "clip.mp4").exists()
        print(result.stderr.strip())
    else:
        assert result.returncode == 0, result.stderr
        # Each range draws the same pictures as frames of the same range in a PNG directory.
        if case != "screen-full":
            frames = base / "frames"
            subprocess.run([binary, "render", base / "scene.json", "--profile", "std/final",
                            "--out", f"{frames}{os.sep}", "--frame-start", str(start),
                            "--frame-end", str(start + 1)], check=True)
            pngs = b"".join(subprocess.check_output([
                "ffmpeg", "-v", "error", "-i", frames / f"{i:06d}.png", "-f", "rawvideo", "-pix_fmt", "gray", "-",
            ]) for i in (start, start + 1))
            error = compare_luma(pngs, decoded_luma(base / "clip.mp4"))
            print(f"{case}: mean 8-bit luma error against PNG frames {error:.3f} (limit 3)")


def check_screen(out, stitch, binary):
    first, second = out / "screen-first" / "clip.mp4", out / "screen-second" / "clip.mp4"
    joined = out / "screen-joined.mp4"
    picture = receipt(first)["picture_identity"]
    assert receipt(second)["picture_identity"] == picture
    join(stitch, binary, joined, first, second)
    full = out / "screen-full" / "clip.mp4"
    assert receipt(joined)["export_identity"] == receipt(full)["export_identity"] == picture
    # Same frame count, order and timing as the full export, each frame within render noise of its frame.
    def timestamps(path):
        return subprocess.check_output(["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries",
                                        "packet=pts_time,duration_time", "-of", "csv=p=0", path], text=True).split()
    assert sorted(timestamps(joined)) == sorted(timestamps(full)) and len(timestamps(full)) == FRAME_COUNT
    pixels = 128 * 64
    reference, actual = decoded_luma(full), decoded_luma(joined)
    assert len(reference) == len(actual) == FRAME_COUNT * pixels
    assert len(set(reference[:pixels])) > 4, "the screen shows the canvas"
    assert reference[:pixels] != reference[3 * pixels:], "the canvas animates"
    errors = [compare_luma(reference[i * pixels:(i + 1) * pixels], actual[i * pixels:(i + 1) * pixels])
              for i in range(FRAME_COUNT)]
    # Order: each joined frame is nearer its own full frame than any other.
    for i in range(FRAME_COUNT):
        frame = actual[i * pixels:(i + 1) * pixels]
        nearest = min(range(FRAME_COUNT), key=lambda j: sum(abs(a - b) for a, b in
                                                             zip(frame, reference[j * pixels:(j + 1) * pixels])))
        assert nearest == i or errors[i] == 0, (i, nearest)
    error = max(errors)
    for case in ("key", "font"):
        assert receipt(out / f"screen-{case}" / "clip.mp4")["picture_identity"] != picture, case
        join(stitch, binary, joined, first, out / f"screen-{case}" / "clip.mp4",
             expected="picture export identity differs")
    print(f"Screen chunks joined with the full export's identity; worst per-frame mean 8-bit luma error "
          f"{error:.3f} (limit 3). "
          "A changed canvas key and a changed font file refused.")


def receipt(path):
    return json.loads(path.with_name(path.name + ".meta.json").read_text())


def decoded_luma(path, seek=None):
    args = ["-ss", seek] if seek else []
    return subprocess.check_output([
        "ffmpeg", "-v", "error", *args, "-i", path, "-map", "0:v:0",
        "-f", "rawvideo", "-pix_fmt", "gray", "-",
    ])


def compare_luma(reference, actual, tolerance=3):
    assert len(actual) == len(reference) and actual
    error = sum(abs(a - b) for a, b in zip(actual, reference)) / len(actual)
    assert error <= tolerance, (error, tolerance)
    return error


def audio_rms(path):
    raw = subprocess.check_output([
        "ffmpeg", "-v", "error", "-i", path, "-map", "0:a:0", "-ac", "1", "-f", "f32le", "-",
    ])
    samples = [sample for (sample,) in struct.iter_unpack("<f", raw)]
    assert samples
    return math.sqrt(sum(sample * sample for sample in samples) / len(samples))


def join(stitch, binary, joined, first, part, audio=None, *, scene=None, expected=None):
    output = joined if expected is None else joined.with_name("refused.mp4")
    cmd = [sys.executable, stitch, "--frames", str(FRAME_COUNT), "--out", output, first, part]
    if audio:
        cmd += ["--audio", audio, "--scene", scene or audio.parent / "scene.json", "--vork", binary]
    result = subprocess.run(cmd, text=True, capture_output=True)
    if expected is None:
        assert result.returncode == 0, result.stderr
    else:
        assert result.returncode == 1 and expected in result.stderr, result.stderr
        assert not output.exists() and not output.with_name(output.name + ".meta.json").exists()


def session_ranges(out, stitch, binary):
    canvas = {
        "version": 2,
        "composition": {"space": "2d"},
        "render": {"resolution": [128, 64], "fps": RATE, "duration": "1001/7500",
                   "background": "#17243a"},
        "images": {"tile": {"file": "tile.png"}},
        "nodes": [{"type": "path", "d": "M8 8H120V56H8Z", "fill": {"image": "tile"}}],
    }
    world = {
        "version": 2,
        "render": {"resolution": [128, 64], "fps": RATE, "duration": "1001/7500",
                   "background": [0.02, 0.04, 0.08]},
        "nodes": [
            {"type": "camera", "translation": [0, 0, 4]},
            {"type": "mesh", "geometry": {"std": "sphere", "radius": 0.9},
             "materials": [{"inputs": {"base_color": [0.8, 0.3, 0.2]}}]},
            {"type": "light", "shape": "point", "translation": [1.5, 3, 2], "energy": 140},
        ],
    }
    for name, scene in (("canvas", canvas), ("world", world)):
        base = out / name
        base.mkdir(parents=True, exist_ok=True)
        source, tile = base / "scene.json", base / "tile.png"
        source.write_text(json.dumps(scene))
        if name == "canvas":
            image(tile, (55, 192, 142))
        first, second, cold, changed = (base / f"{part}.mp4"
                                        for part in ("first", "second", "cold", "changed"))
        profile = "std/final"
        settings = {"samples": 1, "denoise": False}
        subprocess.run([binary, "render", source, "--profile", profile,
                        "--set", "samples=1", "--set", "denoise=false",
                        "--frame-start", "2", "--frame-end", "3", "--no-audio", "--out", cold], check=True)
        with subprocess.Popen([binary, "session"], text=True, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE) as process:
            def request(op, **fields):
                process.stdin.write(json.dumps(dict(op=op, **fields)) + "\n")
                process.stdin.flush()
                reply = json.loads(process.stdout.readline())
                assert reply["ok"], reply
                return reply

            def render(chunk, start, **options):
                return request("render", out=str(chunk), profile=profile, set=settings,
                               frame_start=start, frame_end=start + 1, **options)

            if name == "canvas":
                request("open", scene=str(source))
            else:
                request("open", document=scene, base=str(base))
            request("render", out=str(base / "preview.png"), profile=profile, set=settings)
            assert render(first, 0)["device_reused"] is True
            assert render(second, 2)["device_reused"] is True
            preview = request("render", out=str(base / "preview-again.png"), profile=profile, set=settings)
            assert preview["install_reused"] is True
            if name == "canvas":
                # The authored path and document stay fixed across this edit.
                replacement = base / "replacement.png"
                image(replacement, (48, 13, 37))
                replacement.replace(tile)
            else:
                scene["nodes"][2]["energy"] = 600
                request("open", document=scene, base=str(base))
            render(changed, 2)
            if name == "world":
                scene["nodes"].append({"name": "alternate", "type": "camera", "translation": [0, 0, 6]})
                request("open", document=scene, base=str(base))
                view = base / "view.mp4"
                render(view, 2, view={"translation": [0, 0, 3]})
                assert receipt(view)["picture_identity"].startswith("v3:picture:")
            request("close")
            process.stdin.close()
            assert process.wait() == 0

        reference = receipt(first)["picture_identity"]
        assert reference == receipt(second)["picture_identity"] == receipt(cold)["picture_identity"]
        assert receipt(changed)["picture_identity"] != reference
        assert decoded_luma(changed) != decoded_luma(second)
        for partner in (second, cold):
            joined = base / f"joined-{partner.stem}.mp4"
            join(stitch, binary, joined, first, partner)
            assert decoded_luma(joined) == decoded_luma(first) + decoded_luma(partner)
        join(stitch, binary, base / "unused.mp4", first, changed, expected="picture export identity differs")
        print(f"{name}: mixed and Session-only joins passed; changed input refused", flush=True)


def check_picture_mismatches(out, stitch, binary, prefix, mismatches):
    first = out / f"{prefix}-first" / "clip.mp4"
    second = out / f"{prefix}-second" / "clip.mp4"
    joined = out / f"{prefix}-joined.mp4"
    wav = out / f"{prefix}-mix" / "mix.wav"
    join(stitch, binary, joined, first, second, wav)
    compare_luma(decoded_luma(first) + decoded_luma(second), decoded_luma(joined))
    for case in mismatches:
        join(stitch, binary, joined, first, out / f"{prefix}-{case}" / "clip.mp4",
             expected="picture export identity differs")


def check_scene(out, stitch, binary):
    """A video-only join reads --scene for its simulation warning and refuses an unreadable one."""
    first, second = out / "first" / "clip.mp4", out / "second" / "clip.mp4"
    joined = out / "scene-joined.mp4"
    dense = {"simulation": {"state": ["d"]}, "geometry": {"smoke": {"topology": "volume", "attributes": {"density": "d"}}}}
    rigid = {"simulation": {"solvers": [{"library": "sim/rigid", "options": {}}]}}
    cases = [("absent", {}, None), ("null", {"simulation": None}, None),
             ("dense", dense, "render every chunk on one GPU model"),
             ("rigid", rigid, "publish a take first to keep chunks consistent")]
    for name, scene, warning in cases:
        path = out / f"scene-{name}.json"
        path.write_text(json.dumps(scene))
        result = subprocess.run([sys.executable, stitch, "--frames", str(FRAME_COUNT), "--out", joined,
                                 "--scene", path, first, second], text=True, capture_output=True)
        assert result.returncode == 0, result.stderr
        assert ("warning" in result.stderr) == (warning is not None), (name, result.stderr)
        assert warning is None or warning in result.stderr, (name, result.stderr)
    missing = out / "scene-missing.json"
    result = subprocess.run([sys.executable, stitch, "--frames", str(FRAME_COUNT), "--out", out / "refused.mp4",
                             "--scene", missing, first, second], text=True, capture_output=True)
    assert result.returncode == 1 and f"{missing}: cannot read the scene" in result.stderr, result.stderr
    assert not (out / "refused.mp4").exists()


def check(out, stitch, binary):
    first = out / "first" / "clip.mp4"
    second = out / "second" / "clip.mp4"
    joined = out / "joined.mp4"
    wav = out / "mix" / "mix.wav"
    current_scene = wav.parent / "scene.json"

    def join_part(part, audio=None, *, expected=None):
        join(stitch, binary, joined, first, part, audio, scene=current_scene, expected=expected)

    join_part(second, wav.parent / "rebalanced.wav", expected=(
        "--audio requires a vork-exported WAV and its .meta.json receipt. "
        "Run: vork render scene.json --export-identity --out mix.wav"
    ))
    join_part(second)
    picture = receipt(first)["picture_identity"]
    assert receipt(joined)["export_identity"] == picture
    join_part(second, wav)
    audio = receipt(wav)["audio_identity"]
    meta = receipt(joined)
    assert meta["picture_identity"] == picture
    assert meta["audio_identity"] == audio
    assert meta["payload_sha256"] == hashlib.sha256(joined.read_bytes()).hexdigest()
    full = out / "full" / "clip.mp4"
    full_meta = receipt(full)
    assert full_meta["export_identity"] == meta["export_identity"]
    assert full_meta["export_identity"] == receipt(out / "full-repeat" / "clip.mp4")["export_identity"]
    original = receipt(out / "old-full" / "clip.mp4")
    assert original["picture_identity"] == picture and original["audio_identity"] != audio
    assert original["export_identity"] != full_meta["export_identity"]
    reference = decoded_luma(full)
    picture_error = compare_luma(reference, decoded_luma(joined))
    # Seek immediately before frame 2, whose timestamp is 0.066733... seconds.
    seek_error = compare_luma(reference[2 * 128 * 64:], decoded_luma(joined, "0.0667"))
    joined_rms, full_rms = audio_rms(joined), audio_rms(full)
    assert joined_rms > 0.01 and math.isclose(joined_rms, full_rms, rel_tol=0.1)
    assert receipt(out / "changed-sound-picture" / "clip.mp4")["picture_identity"] == picture
    join_part(out / "changed-sound-picture" / "clip.mp4", wav)
    for case in ("scene", "asset", "override", "build"):
        part = out / case / "clip.mp4"
        if case != "build" or part.exists():
            join_part(part, expected="picture export identity differs")
    join_part(second, out / "other-mix" / "mix.wav", expected="audio export identity differs")
    for correct, other in [(second, out / "scene" / "clip.mp4"), (wav, out / "other-mix" / "mix.wav")]:
        wrong = out / ("mispaired" + correct.suffix)
        shutil.copyfile(other, wrong)
        shutil.copyfile(str(correct) + ".meta.json", str(wrong) + ".meta.json")
        if correct == wav:
            join_part(second, wrong, expected="payload digest differs")
        else:
            join_part(wrong, expected="payload digest differs")
    legacy = out / "old.mp4"
    metadata = receipt(second)
    metadata["export_identity"] = "v2:" + "0" * 64
    legacy.with_name("old.mp4.meta.json").write_text(json.dumps(metadata))
    join_part(legacy, expected="no supported picture export identity")
    print(f"Remix joined with both identities; mean 8-bit luma error {picture_error:.3f}, "
          f"seek error {seek_error:.3f} (limit 3), AAC RMS {joined_rms:.4f} "
          f"(full render {full_rms:.4f}). Changed picture inputs and stale WAV refused.")


def buffered_gain(out, stitch, binary):
    out.mkdir(parents=True, exist_ok=True)
    source = out / "scene.json"
    scene = {
        "version": 2,
        "composition": {"space": "2d", "viewBox": [0, 0, 128, 64]},
        "render": {"resolution": [128, 64], "fps": 30, "duration": "2/15", "background": "#17243a"},
        "buffers": {name: {"type": "f32", "file": "keys.bin", "offset": offset, "count": 2}
                    for name, offset in [("times", 0), ("gains", 8)]},
        "nodes": [
            {"name": "marker", "type": "path", "d": "M8 8H72V56H8Z", "fill": "#34b881"},
            {"name": "music", "audio": {"file": "tone.wav"}},
        ],
        "animation": [{"loop": True, "tracks": [
            {"path": ["nodes", "marker", "translation"], "keys": [[0, [0, 0, 0]], [0.05, [24, 0, 0]]]},
            {"path": ["nodes", "music", "audio", "gain"], "keys": {"times": "times", "values": "gains"}},
        ]}],
    }
    source.write_text(json.dumps(scene))
    with wave.open(str(out / "tone.wav"), "wb") as tone:
        tone.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
        tone.writeframes(struct.pack("<96h", *([6000] * 48 + [-6000] * 48)) * 70)

    def keys(end, gain):
        (out / "keys.bin").write_bytes(struct.pack("<4f", 0, end, 1, gain))

    def export(name, *args):
        path = out / name
        subprocess.run([binary, "render", source, "--profile", "std/final", "--out", path,
                        "--export-identity", *args], check=True)
        return path

    keys(0.08, 1)
    first = export("first.mp4", "--no-audio", "--frame-start", "0", "--frame-end", "1")
    old_mix = export("old.wav")
    keys(0.08, 0.25)
    second = export("second.mp4", "--no-audio", "--frame-start", "2", "--frame-end", "3")
    mix = export("new.wav")
    assert receipt(old_mix)["audio_identity"] != receipt(mix)["audio_identity"]
    assert receipt(first)["picture_identity"] == receipt(second)["picture_identity"], "gain changed picture identity"
    joined = out / "joined.mp4"
    join(stitch, binary, joined, first, second, mix)
    full = export("full.mp4")
    original = receipt(joined)
    assert original["export_identity"] == receipt(full)["export_identity"]
    assert original["audio_identity"] == receipt(mix)["audio_identity"]
    reference = decoded_luma(full)
    error = compare_luma(reference, decoded_luma(joined))
    seek_error = compare_luma(reference[2 * 128 * 64:], decoded_luma(joined, "0.0666"))

    keys(0.11, 0.25)
    changed = export("changed.mp4", "--no-audio", "--frame-start", "2", "--frame-end", "3")
    join(stitch, binary, joined, first, changed, expected="picture export identity differs")
    assert receipt(changed)["picture_identity"] != original["picture_identity"]

    # The same view can feed audio gain and a visible property.
    scene["animation"][0]["tracks"].append({
        "path": ["nodes", "marker", "opacity"], "keys": {"times": "times", "values": "gains"},
    })
    source.write_text(json.dumps(scene))
    shared = export("shared.mp4", "--no-audio", "--frame-start", "0", "--frame-end", "1")
    keys(0.11, 0.75)
    changed_shared = export("changed-shared.mp4", "--no-audio", "--frame-start", "2", "--frame-end", "3")
    join(stitch, binary, joined, shared, changed_shared, expected="picture export identity differs")
    print(f"Buffered remix joined, changed loop endpoint and shared visual gain refused. "
          f"Luma error {error:.3f}, seek error {seek_error:.3f} (limit 3).")


def publication_worker(role, output, args, injected):
    meta = output.with_name(output.name + ".meta.json")
    replace = Path.replace

    def replace_with_failure(path, destination):
        if destination == ({"fail-movie": output, "fail-receipt": meta}.get(role)):
            injected.set()
            raise OSError("injected rename failure")
        return replace(path, destination)

    Path.replace = replace_with_failure
    if role == "change-input":
        run = subprocess.run
        first_part = Path(args[5])

        def change_after_concat(command, *args, **kwargs):
            result = run(command, *args, **kwargs)
            if command[0] == "ffmpeg":
                with first_part.open("ab") as source:
                    source.write(b"changed during concat")
                injected.set()
            return result

        subprocess.run = change_after_concat
    if role == "swap-input-parent":
        run = subprocess.run
        parent = Path(args[6]).parent
        original = parent.with_name(parent.name + "-original")
        replacement = parent.with_name("asset")

        def swap_during_concat(command, *args, **kwargs):
            if command[0] != "ffmpeg":
                return run(command, *args, **kwargs)
            parent.rename(original)
            try:
                replacement.rename(parent)
                try:
                    injected.set()
                    return run(command, *args, **kwargs)
                finally:
                    parent.rename(replacement)
            finally:
                original.rename(parent)

        subprocess.run = swap_during_concat
    if role == "no-links":
        def unsupported_link(*args, **kwargs):
            raise OSError(errno.EOPNOTSUPP, "injected filesystem without hard links")

        os.link = unsupported_link

    sys.argv = list(map(str, args))
    runpy.run_path(sys.argv[0], run_name="__main__")


def publication(out, stitch, binary, scenario="normal"):
    first, second = [out / case / "clip.mp4" for case in ("first", "second")]
    mix = out / "mix" / "mix.wav"
    output = out / f"publication-{scenario}.mp4"
    context = multiprocessing.get_context("spawn")
    injected = context.Event()

    def files():
        return {path: path.read_bytes() for path in out.rglob("*") if path.is_file()}

    def publisher(role, audio=False, first_part=first, code=0):
        # A join may add files; it never removes or rewrites one, except the
        # output movie and its receipt when it succeeds.
        before = files()
        args = [stitch, "--frames", str(FRAME_COUNT), "--out", output, first_part, second]
        if audio:
            args += ["--audio", mix, "--scene", mix.parent / "scene.json", "--vork", binary]
        process = context.Process(target=publication_worker, args=(role, output, args, injected))
        process.start()
        process.join(timeout=60)
        if process.is_alive():
            process.kill()
            process.join()
        assert process.exitcode == code, process.exitcode
        after = files()
        published = {output, output.with_name(output.name + ".meta.json")} if code == 0 else set()
        lost = [path for path in before if path not in after]
        changed = [path for path in before if path in after and after[path] != before[path]
                   and path not in published and path not in (first_part,)]
        assert not lost, f"{role}: join removed {lost}"
        assert not changed or role == "change-input", f"{role}: join rewrote {changed}"

    def verify_pair(audio):
        record = receipt(output)
        assert record["payload_sha256"] == hashlib.sha256(output.read_bytes()).hexdigest(), (
            "movie and receipt are from different publications")
        expected = receipt(mix)["audio_identity"] if audio else None
        assert record.get("audio_identity") == expected

    def scratch():
        return list(out.glob(f".{output.name}.chunk-export-*"))

    if scenario == "protected-inputs":
        meta = output.with_name(output.name + ".meta.json")
        scene = (mix.parent / "scene.json").read_bytes()
        meta.write_bytes(scene)
        for args in (["--audio", mix, "--scene", meta, "--vork", binary],
                     ["--scene", meta]):
            result = subprocess.run([sys.executable, stitch, "--frames", str(FRAME_COUNT),
                                     "--out", output, first, second, *args],
                                    capture_output=True, text=True)
            assert meta.read_bytes() == scene, "join replaced its input scene"
            assert result.returncode == 1 and str(meta) in result.stderr, result.stderr
        print("Join refused to publish over its input scene and preserved it.")
        return
    if scenario == "no-links":
        publisher("normal")
        publisher("no-links", audio=True)
        verify_pair(audio=True)
        print("Replaced the existing movie and receipt with hard links disabled.")
        return
    if scenario == "snapshot":
        publisher("normal", audio=True)
        expected = decoded_luma(output)
        expected_identity = receipt(output)["export_identity"]
        publisher("swap-input-parent", audio=True)
        assert injected.is_set(), "parent directory swap did not run during mux"
        verify_pair(audio=True)
        assert receipt(output)["export_identity"] == expected_identity
        error = compare_luma(expected, decoded_luma(output))
        print(f"Parent exchange during mux preserved verified pictures (mean 8-bit luma error {error:.3f}, limit 3).")
        return

    earlier = len(scratch())
    publisher("normal", audio=True)
    verify_pair(audio=True)
    publisher("normal")
    verify_pair(audio=False)
    kept = len(scratch())
    assert kept == earlier + 2, f"expected one kept scratch directory per run, found {kept - earlier}"
    injected.clear()
    publisher("fail-movie", audio=True, code=1)
    assert injected.is_set()
    verify_pair(audio=False)
    assert len(scratch()) == kept + 1, "a failed join removed its scratch directory"
    renamed = out / "part's [with spaces].mp4"
    shutil.copyfile(first, renamed)
    shutil.copyfile(first.with_name(first.name + ".meta.json"), renamed.with_name(renamed.name + ".meta.json"))
    publisher("normal", first_part=renamed)
    before = receipt(output)
    injected.clear()
    publisher("change-input", audio=True, first_part=renamed, code=1)
    assert injected.is_set()
    assert receipt(output) == before
    verify_pair(audio=False)
    print("Joins replaced only the output pair, removed no file and kept every scratch directory.")


def simulation_case(kind, binary, out):
    """Compare independent replays at absolute frames 2 and 3 (8 fps)."""
    out.mkdir(parents=True, exist_ok=True)
    scene = {
        "version": 2,
        "render": {"resolution": [128, 96], "fps": 8, "duration": "1/2", "camera": "cam"},
        "nodes": [{"type": "camera", "name": "cam", "translation": [0, 0, 3]},
                  {"type": "light", "shape": "environment", "energy": 1},
                  {"audio": {"file": "tone.wav"}}],
    }
    options = {"name": "test", "dt": "1/32", "seed": 42}
    if kind == "smoke":
        options.update(radius=0.32, source={"rate": [4, 30000, 2]}, domain={"resolution": [12, 12, 12], "size": [1, 1, 1],
                                            "origin": [-0.5, -0.5, -0.5]})
    else:
        scene["geometry"] = {"piece": {"attributes": {"POSITION": {"type": "vec3", "data":
            [[-0.3, -0.2, 0], [0.3, -0.2, 0], [0, 0.4, 0]]}}}}
        scene["materials"] = {"marker": {"inputs": {"emission_luminance": 4, "emission_color": [1, 1, 1]}}}
        options["body"] = [{"geometry": "piece", "materials": ["marker"], "translation": [0, 0.3, 0],
                            "shape": {"type": "box", "size": [0.6, 0.6, 0.1]}}]
    request = json.dumps({"scene": scene, "options": options})
    scene = json.loads(subprocess.check_output([binary, "sim", kind, request]))["scene"]
    source = out / "scene.json"
    with wave.open(str(out / "tone.wav"), "wb") as wav:
        wav.setparams((1, 2, 48000, 0, "NONE", "not compressed"))
        wav.writeframes(struct.pack("<24000h", *(int(6000 * math.sin(i*i*1e-6)) for i in range(24000))))

    def export(stem, ext, ranged=False):
        path = out / (stem + ext)
        args = [binary, "render", source, "--profile", "std/path", "--set", "samples=8",
                "--export-identity", "--out", path]
        if ranged:
            args += ["--frame-start", "2", "--frame-end", "3"]
        subprocess.run(args, check=True)
        return receipt(path)

    def decode(name, args):
        return subprocess.check_output(["ffmpeg", "-v", "error", "-i", out / name, *args, "-"])

    def pictures(stem, count):
        raw = decode(stem + ".mp4", ["-f", "rawvideo", "-pix_fmt", "gray"])
        pixels = 128 * 96
        assert len(raw) == count * pixels
        return [raw[i:i+pixels] for i in range(0, len(raw), pixels)]

    def check_pictures(full_stem, range_stem):
        full, part = pictures(full_stem, 4), pictures(range_stem, 2)
        picture_errors = []
        for reference, frame in zip(full[2:], part):
            mae = sum(abs(a-b) for a, b in zip(reference, frame)) / len(frame)
            picture_errors.append(mae)
            assert mae <= 3, (kind, full_stem, "mean luma error / 255", mae)
        print(f"{kind} {full_stem} mean absolute luma errors (8-bit): {picture_errors}", flush=True)
        return full, part

    if kind == "rigid":
        source.write_text(json.dumps(scene))
        original = export("builder-full", ".mp4")
        assert export("builder-range", ".mp4", ranged=True)["export_identity"] == original["export_identity"]
        check_pictures("builder-full", "builder-range")

    state = "test_velocity" if kind == "rigid" else "test_density"
    assert state in scene["simulation"]["state"]
    buffer = scene["buffers"][state]
    # Preserve the builder's initial velocity or the smoke grid's implicit zeros.
    if kind == "rigid":
        initial = b"".join(struct.pack("<3f", *row) for row in buffer.pop("data"))
    else:
        initial = bytes(4 * math.prod(buffer["dims"]))
    buffer["file"] = "initial-state.bin"
    (out / buffer["file"]).write_bytes(initial)
    source.write_text(json.dumps(scene))

    proof = export("full", ".mp4")
    for stem, ext in [("range", ".mp4"), ("full", ".wav"), ("range", ".wav")]:
        actual = export(stem, ext, stem == "range")
        assert actual["audio_identity"] == proof["audio_identity"], (kind, stem + ext, actual, proof)
        if ext == ".mp4":
            assert actual["export_identity"] == proof["export_identity"]

    full, part = check_pictures("full", "range")
    if kind == "rigid":
        # Projected pose of the only body, measured from its silhouette.
        def center(frame):
            samples = [i for i, value in enumerate(frame) if abs(value-frame[0]) > 35]
            assert len(samples) > 20
            return [sum(i % 128 for i in samples)/len(samples),
                    sum(i // 128 for i in samples)/len(samples)]
        assert math.dist(center(full[0]), center(full[-1])) > 4
        for ref, frame in zip(full[2:], part):
            distance = math.dist(center(ref), center(frame))
            print(f"rigid projected pose error: {distance:.3f} px", flush=True)
            assert distance <= 1.0
    else:
        assert sum(abs(a-b) for a,b in zip(full[0], full[-1])) > len(full[0])

    def pcm(stem):
        raw = decode(stem + ".wav", ["-ac", "1", "-ar", "48000", "-f", "s16le"])
        return struct.unpack(f"<{len(raw)//2}h", raw)
    reference, excerpt = pcm("full"), pcm("range")
    assert len(reference) == 24000 and len(excerpt) == 12000
    peak = max(abs(a-b) for a,b in zip(reference[12000:], excerpt))
    print(f"{kind} audio peak error: {peak} PCM16 units", flush=True)
    assert peak <= 2
    scene["simulation"]["seed"] += 1
    source.write_text(json.dumps(scene))
    assert export("edited", ".wav")["audio_identity"] == proof["audio_identity"]

    buffer["file"] = "missing-state.bin"
    source.write_text(json.dumps(scene))
    failure = subprocess.run([binary, "render", source, "--export-identity", "--out", out/"missing.wav"],
                             capture_output=True, text=True)
    assert failure.returncode == 0, failure.stderr


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=shutil.which("vork"))
    parser.add_argument("--other-build", type=Path, help="Executable with a different embedded build version for the build case")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--stitch", type=Path)
    checks = {
        "session-ranges": session_ranges,
        "check": check,
        "check-scene": check_scene,
        "buffered-gain": buffered_gain,
        "publication": publication,
        "publication-protected-inputs": lambda out, stitch, binary: publication(
            out, stitch, binary, "protected-inputs"),
        "publication-no-links": lambda out, stitch, binary: publication(out, stitch, binary, "no-links"),
        "publication-snapshot": lambda out, stitch, binary: publication(out, stitch, binary, "snapshot"),
        "check-programs": lambda out, stitch, binary: check_picture_mismatches(
            out, stitch, binary, "program", ("root", "import")),
        "check-fog": lambda out, stitch, binary: check_picture_mismatches(
            out, stitch, binary, "fog", ("density", "camera")),
        "check-screen": check_screen,
    }
    parser.add_argument("case", choices=(*CASES, *PROGRAM_CASES, *FOG_CASES, *SCREEN_CASES, "smoke", "rigid", *checks))
    args = parser.parse_args()
    if args.case in SCREEN_CASES:
        screen(args.case, args.binary.resolve(), args.out.resolve())
    elif args.case in ("smoke", "rigid"):
        simulation_case(args.case, args.binary.resolve(), args.out.resolve() / args.case)
    elif args.case in checks:
        stitch = args.stitch or (Path(__file__).resolve().parents[3]
                                 / "skills" / "vork" / "scripts" / "chunk-export.py")
        checks[args.case](args.out.resolve(), stitch.resolve(), args.binary.resolve())
    else:
        if args.case == "build" and args.other_build is None:
            parser.error("the build case needs --other-build")
        render(args.case, args.binary.resolve(), args.out.resolve(),
               args.other_build.resolve() if args.other_build else None)


if __name__ == "__main__":
    main()
