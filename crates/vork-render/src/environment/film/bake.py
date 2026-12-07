#!/usr/bin/env python3
"""Bake the raster matched-substrate Airy response into the BRDF atlas."""
import math
from pathlib import Path
import struct

import numpy as np

from atlas_registry import registry_literal

WIDTH = registry_literal("BRDF_SIZE", int)
HEIGHT = registry_literal("FILM_LUT_ROWS", int)
ZERO_ROW = registry_literal("FILM_LUT_ZERO_ROW", int)
REFERENCE_NM = registry_literal("FILM_LUT_REFERENCE_NM", float)
MAX_OPD_NM = registry_literal("FILM_LUT_PROPAGATING_LIMIT_NM", float)
MIN_OPD_NM = -registry_literal("FILM_LUT_EVANESCENT_LIMIT_NM", float)
BLUE_NM = registry_literal("FILM_LUT_BLUE_NM", float)
RED_NM = registry_literal("FILM_LUT_RED_NM", float)
SINHC_QUADRATIC = registry_literal("FILM_LUT_SINHC_QUADRATIC", float)
SINHC_QUARTIC = registry_literal("FILM_LUT_SINHC_QUARTIC", float)
ROW_KNOTS = (0, ZERO_ROW, registry_literal("FILM_LUT_BLUE_ROW", int),
             registry_literal("FILM_LUT_RED_ROW", int), HEIGHT - 1)
PATH_KNOTS = (MIN_OPD_NM, 0.0, BLUE_NM, RED_NM, MAX_OPD_NM)


def observer(nm):
    # Same CIE fit, matrix and illuminant as shaders/vork_spectrum.slang.
    def gaussian(center, left, right):
        x = (nm - center) * (left if nm < center else right)
        return math.exp(-0.5 * x * x)

    xyz = (
        1.056 * gaussian(599.8, .0264, .0323)
        + .362 * gaussian(442., .0624, .0374) - .065 * gaussian(501.1, .049, .0382),
        .821 * gaussian(568.8, .0213, .0247) + .286 * gaussian(530.9, .0613, .0322),
        1.217 * gaussian(437., .0845, .0278) + .681 * gaussian(459., .0385, .0725),
    )
    illuminant = 1.0 / ((nm * .001) ** 5 * math.expm1(14387.76877 / (nm * .001 * 6504.)))
    return tuple(sum(a * b for a, b in zip(row, xyz)) * illuminant for row in (
        (3.2406, -1.5372, -.4986), (-.9689, 1.8758, .0415), (.0557, -.204, 1.057),
    ))


def spectrum():
    # At a propagating minimum the wavelength half-width is bounded by
    # lambda² / (pi * hypot(opd, reference_nm/pi) * gain). Resolve the
    # narrowest minimum with four midpoints per half-width.
    max_scale = math.hypot(MAX_OPD_NM, REFERENCE_NM / math.pi)
    half_width = BLUE_NM**2 / (math.pi * max_scale * (WIDTH - 2))
    span = RED_NM - BLUE_NM
    intervals = math.ceil(4.0 * span / half_width)
    wavelengths = BLUE_NM + (np.arange(intervals) + .5) * (span / intervals)
    weights = np.array([observer(nm) for nm in wavelengths])
    return wavelengths, weights / weights.sum(axis=0)


def gain_scale(opd):
    phase = (math.pi / REFERENCE_NM) * opd
    phase2 = phase * phase
    sinhc = 1.0 + phase2 * (SINHC_QUADRATIC + phase2 * SINHC_QUARTIC)
    return np.where(opd < 0.0, sinhc, 1.0 / np.sqrt(1.0 + phase2))


def fringe(opd, wavelengths):
    phase = math.pi * abs(opd) / wavelengths
    if opd == 0.0:
        return (REFERENCE_NM / wavelengths) ** 2
    wave = np.sinh(phase) if opd < 0.0 else np.sin(phase)
    return ((REFERENCE_NM / wavelengths) * (wave / phase) / gain_scale(opd)) ** 2


def optical_path(row):
    return np.interp(row, ROW_KNOTS, PATH_KNOTS)


def main():
    wavelengths, weights = spectrum()
    columns = np.arange(WIDTH - 1)
    gain_squared = (columns / (WIDTH - 1 - columns)) ** 2
    data = bytearray()
    for y in range(HEIGHT):
        strength = gain_squared[:, None] * fringe(optical_path(y), wavelengths)
        # Integrate one polarization per texel. The shader clamps after
        # averaging s and p so RGB observer lobes can cancel.
        power = strength / (1.0 + strength)
        for rgb in power @ weights:
            data.extend(struct.pack("<4e", *rgb, 0.0))
        # Infinite gain is white.
        data.extend(struct.pack("<4e", 1.0, 1.0, 1.0, 0.0))
    Path(__file__).with_name("matched-sheet.rgba16f").write_bytes(data)


if __name__ == "__main__":
    main()
