#!/usr/bin/env python3
"""Encode a shot's renderer depth PNGs with one fixed range in view-axis metres."""
import argparse
from decimal import Decimal
from fractions import Fraction
import json
import math
from pathlib import Path
import subprocess

import numpy as np
from PIL import Image


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("frames", type=Path, help="render directory with depth and meta.json")
    parser.add_argument("movie", type=Path)
    parser.add_argument("--near", required=True, type=float)
    parser.add_argument("--far", required=True, type=float)
    parser.add_argument("--fps", help="retime the depth video (default: shot metadata rate)")
    args = parser.parse_args()
    if not 0 <= args.near < args.far < math.inf:
        parser.error("require 0 <= near < far")
    metadata = json.loads((args.frames / "meta.json").read_text(), parse_float=Decimal)
    try:
        fps = Fraction(args.fps if args.fps is not None else metadata["fps"])
    except (KeyError, TypeError, ValueError, ZeroDivisionError, OverflowError):
        parser.error("provide a valid --fps or a valid fps in the shot metadata")
    if fps <= 0:
        parser.error("require a positive frame rate")
    frames = metadata["frames"]
    if not frames:
        parser.error("empty shot")
    encoder = None
    try:
        for frame in frames:
            path = args.frames / f"{frame['index']:06d}.depth.png"
            with Image.open(path) as image:
                size = image.size
                depth = np.asarray(image)
            metres = depth * float(frame["depth_unit_m"])
            grey = np.clip((args.far - metres) / (args.far - args.near), 0, 1)
            grey[depth == 0] = 0
            if encoder is None:
                first_size = size
                encoder = subprocess.Popen([
                    "ffmpeg", "-nostdin", "-loglevel", "error", "-n", "-f", "rawvideo",
                    "-pix_fmt", "gray16le", "-s", f"{size[0]}x{size[1]}", "-r", str(fps),
                    "-i", "-", "-an", "-c:v", "libx264", "-crf", "12", "-pix_fmt", "yuv420p",
                    str(args.movie),
                ], stdin=subprocess.PIPE)
            if size != first_size:
                raise ValueError("frame resolution changed during the shot")
            encoder.stdin.write(np.rint(grey * 65535).astype("<u2").tobytes())
    finally:
        if encoder is not None:
            try:
                encoder.stdin.close()
            finally:
                status = encoder.wait()
            if status:
                raise SystemExit(status)


if __name__ == "__main__":
    main()
