#!/usr/bin/env python3
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "scipy"]
# ///
"""Compare linear RGB across material proof modes using paired independent seeds.

Run with uv run scripts/check-material-proofs.py vork SCENE... --out report.json
or use Python with NumPy and SciPy installed. Paths resolve from the caller's
working directory. Each scene starts at frame zero. Exit 1 means at least one
comparison exceeded its noise interval or a render failed.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

import numpy as np
from scipy.stats import t

from render_exr import read_exr

GROUPS = ('response', 'constant', 'coverage', 'fog', 'stages', 'all')
SEEDS = (11, 29, 47, 71, 101, 131, 151, 181)


def render(args, scene, group, directory):
    directory.mkdir()
    requests = [dict(op='open', scene=str(scene.resolve()))]
    for seed in SEEDS:
        settings = dict(seed=seed, samples=args.samples, denoise=False)
        if args.resolution:
            settings['resolution'] = args.resolution
        requests.append(dict(op='render', at=0, out=str(directory / f'{seed}.%06d.exr'),
                             profile=args.profile, exr_codec='none', set=settings))
    process = subprocess.run([args.binary, 'session'],
                             input=''.join(json.dumps(r) + '\n' for r in requests),
                             env=dict(os.environ, VORK_NO_PROOFS=group, VORK_AUDIT_FIXED_SAMPLES="1"),
                             capture_output=True, text=True, timeout=args.timeout)
    if process.returncode:
        raise ValueError(f'render exited {process.returncode}: {process.stderr[-2000:]}')
    replies = [json.loads(line) for line in process.stdout.splitlines()]
    for reply in replies:
        if not reply.get('ok'):
            raise ValueError(str(reply))
    if len(replies) != len(requests):
        raise ValueError('incomplete renderer session')
    if group and f'VORK_NO_PROOFS active={group}' not in process.stderr.splitlines():
        raise ValueError('renderer did not acknowledge the requested proof policy')


def image(path):
    # Dropped invalid samples can leave finite replacement pixels in the EXR.
    stem, _, _ = path.name.rsplit('.', 2)
    receipt = json.loads((path.parent / f'{stem}.exr.meta.json').read_text())
    frame, = receipt['frames']
    if frame['invalid_pixel_count']:
        raise ValueError(f"{path.name}: {frame['invalid_pixel_count']} invalid pixels")
    channels, width, height = read_exr(path)
    image = np.stack([np.reshape(channels[c], (height, width)) for c in 'RGB'])
    if not np.isfinite(image).all():
        raise ValueError('non-finite linear RGB')
    return image


def regions(image):
    # Keep local colour shifts visible when opposite shifts cancel frame-wide.
    return np.stack([tile.mean(axis=(1, 2))
                     for row in np.array_split(image, min(8, image.shape[1]), axis=1)
                     for tile in np.array_split(row, min(8, image.shape[2]), axis=2)])


def compare(deltas, comparisons, *, positive_only=False):
    values = np.stack(deltas)
    mean = values.mean(axis=0)
    se = values.std(axis=0, ddof=1) / np.sqrt(len(values))
    critical = t.isf(.05 / (2 * comparisons * mean.size), len(values) - 1)
    signal = mean if positive_only else np.abs(mean)
    hits = np.argwhere(signal > critical * se)
    return [dict(tile=int(i), channel='RGB'[j], delta=float(mean[i, j]),
                 half_interval=float(critical * se[i, j])) for i, j in hits]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('binary')
    p.add_argument('scenes', type=Path, nargs='+')
    p.add_argument('--profile', default='std/path')
    p.add_argument('--proof', action='append', choices=GROUPS,
                   help='compare only this group; repeat for multiple groups')
    p.add_argument('--pictures', type=Path, help='retain the first paired linear frames of each arm')
    p.add_argument('--samples', type=int, default=4096)
    p.add_argument('--resolution', help='override authored resolution, e.g. 128x72')
    p.add_argument('--timeout', type=int, default=3600)
    p.add_argument('--out', type=Path, required=True)
    a = p.parse_args()
    if not 1 <= a.samples <= 4096:
        p.error('samples must be between 1 and 4096')
    if a.resolution:
        try:
            w, h = map(int, a.resolution.split('x'))
            if min(w, h) < 1:
                raise ValueError()
            a.resolution = [w, h]
        except ValueError:
            p.error('resolution must be WIDTHxHEIGHT')
    results = []
    groups = list(dict.fromkeys(a.proof or GROUPS))
    tests = len(a.scenes) * len(groups) * 2
    failed = False
    for index, scene in enumerate(a.scenes):
        errors = {}
        differences = {}
        with tempfile.TemporaryDirectory() as temp:
            baseline = Path(temp) / 'baseline'
            baseline_published = False
            try:
                render(a, scene, '', baseline)
            except (ValueError, OSError, subprocess.SubprocessError) as exc:
                errors['baseline'] = str(exc)
            for group in groups:
                if 'baseline' in errors:
                    break
                print(f'{scene}: {group}', flush=True)
                with tempfile.TemporaryDirectory(dir=temp) as arm:
                    directory = Path(arm) / 'frames'
                    try:
                        render(a, scene, group, directory)
                        means, products = [], []
                        previous = None
                        for seed in SEEDS:
                            pattern = f'{seed}.*.exr'
                            baseline_frame, = baseline.glob(pattern)
                            candidate_frame, = directory.glob(pattern)
                            if a.pictures and seed == SEEDS[0]:
                                destination = a.pictures / f'{index:03}-{scene.stem}'
                                destination.mkdir(exist_ok=True, parents=True)
                                if not baseline_published:
                                    shutil.copyfile(baseline_frame, destination / 'baseline.exr')
                                    baseline_published = True
                                shutil.copyfile(candidate_frame, destination / f'{group}.exr')
                            reference = image(baseline_frame)
                            other = image(candidate_frame)
                            if other.shape != reference.shape:
                                raise ValueError('mismatched frame sizes')
                            delta = other - reference
                            means.append(regions(delta))
                            # Cross-seed products retain opposite shifts inside a tile.
                            if previous is None:
                                previous = delta
                            else:
                                products.append(regions(previous * delta))
                                previous = None
                        differences[group] = dict(mean=compare(means, tests),
                            squared_pixel_bias=compare(products, tests, positive_only=True))
                    except (ValueError, OSError, subprocess.SubprocessError) as exc:
                        errors[group] = str(exc)
        failed |= bool(errors) or any(any(arms.values()) for arms in differences.values())
        results.append(dict(scene=str(scene), errors=errors, differences=differences))
        report = dict(profile=a.profile, samples=a.samples, resolution=a.resolution,
                      seeds=SEEDS, results=results)
        a.out.write_text(json.dumps(report, indent=2, allow_nan=False) + '\n')
    return int(failed)


if __name__ == '__main__':
    raise SystemExit(main())
