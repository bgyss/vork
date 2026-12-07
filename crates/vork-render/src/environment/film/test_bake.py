"""Check the shipped atlas, including interpolation, against integrated Airy."""
from functools import cache
import math
from pathlib import Path
import sys
import unittest

import numpy as np

from bake import (
    BLUE_NM, HEIGHT, MAX_OPD_NM, MIN_OPD_NM, PATH_KNOTS, RED_NM,
    REFERENCE_NM, ROW_KNOTS, WIDTH, gain_scale, observer, optical_path,
)


@cache
def gauss_rule(order):
    return np.polynomial.legendre.leggauss(order)


def reference_observer(opd, largest_gain, order):
    # Split at the observer's piecewise Gaussian centres and around each Airy
    # minimum. Geometric panel widths resolve the whole dip even when its
    # half-width is much smaller than the distance between minima.
    cuts = [BLUE_NM, RED_NM, 437., 442., 459., 501.1, 530.9, 568.8, 599.8]
    if opd > 0.0:
        for harmonic in range(1, math.ceil(opd / BLUE_NM) + 1):
            centre = opd / harmonic
            half_width = centre / (math.pi * harmonic * max(1.0, largest_gain))
            for offset in (0., .5, 1., 2., 4., 8., 16., 32., 64., 128., 256., 512.):
                cuts.extend((centre - offset * half_width, centre + offset * half_width))
    cuts = np.unique(np.clip(cuts, BLUE_NM, RED_NM))
    midpoint = (cuts[1:] + cuts[:-1]) * .5
    half_span = np.diff(cuts) * .5
    nodes, weights = gauss_rule(order)
    wavelengths = (midpoint[:, None] + half_span[:, None] * nodes).ravel()
    integration_weights = (half_span[:, None] * weights).ravel()
    rgb = np.array([observer(nm) for nm in wavelengths]) * integration_weights[:, None]
    return wavelengths, rgb / rgb.sum(axis=0)


def reduced_reference(opd, gain, order):
    # Evaluate the analytic Airy deficit 1/(1+A²). Keep the reference
    # independent of the bake's midpoint quadrature and its fringe evaluator.
    amplitude_at_resonance = gain[:-1] / gain_scale(opd)
    if opd > 0.0:
        amplitude_at_resonance *= REFERENCE_NM / (math.pi * opd)
    nm, rgb = reference_observer(opd, amplitude_at_resonance[-1], order)
    phase = (opd / nm).astype(complex) if opd >= 0.0 else 1j * (opd / nm)
    amplitude = (gain[:-1] / gain_scale(opd))[:, None] * (REFERENCE_NM / nm) * np.sinc(phase).real
    deficit = 1.0 / (1.0 + amplitude**2)
    # Infinite gain integrates to white, since the exact zeros have measure zero.
    return np.vstack((1.0 - deficit @ rgb, np.ones(3)))


def sample(atlas, row, column):
    # The shader addresses texel centres in the full BRDF atlas. These are the
    # equivalent coordinates within the film rows, with the same bilinear filter.
    y0 = np.floor(row).astype(int)
    x0 = np.floor(column).astype(int)
    y1 = np.minimum(y0 + 1, HEIGHT - 1)
    x1 = np.minimum(x0 + 1, WIDTH - 1)
    fy = np.expand_dims(row - y0, -1)
    fx = np.expand_dims(column - x0, -1)
    return ((1.0 - fy) * ((1.0 - fx) * atlas[y0, x0] + fx * atlas[y0, x1])
            + fy * ((1.0 - fx) * atlas[y1, x0] + fx * atlas[y1, x1]))


def physical_response(atlas, c, index, thickness):
    # Launch inputs and optical coordinates have the shader's f32 precision.
    # Use the same cancellation-resistant q² as the shader, then compare
    # against a characteristic matrix evaluated at double precision.
    c32, n32, d32 = np.float32(c), np.float32(index), np.float32(thickness / 1000.0)
    one = np.float32(1.0)
    thickness32 = d32 * np.float32(1000.0)
    c, index, thickness = float(c32), float(n32), 1000.0 * float(d32)
    if c == 0.0:
        return np.ones(3), np.ones(3)
    hi, lo = max(c32, n32), min(c32, n32)
    q2_runtime = lo*lo + (hi - one)*(hi + one)
    opd_runtime = np.sign(q2_runtime) * np.sqrt(abs(q2_runtime)) * (np.float32(2.0) * thickness32)
    delta = (n32 - one) * (n32 + one)
    n2_runtime = n32*n32
    sin2_runtime = (one - c32) * (one + c32)
    mismatch = abs(delta) * np.array((1.0, abs(c32*c32*n2_runtime - sin2_runtime) / n2_runtime),
                                    dtype=np.float32)
    gain = mismatch * ((np.float32(math.pi / REFERENCE_NM) * thickness32 / c32)
                       * np.float32(gain_scale(opd_runtime)))
    row = np.interp(opd_runtime, PATH_KNOTS, ROW_KNOTS)
    column = (1.0 - 1.0 / (1.0 + gain)) * (WIDTH - 1)
    actual = sample(atlas, row, column).mean(axis=0)

    q2 = c**2 + (index - 1.0) * (index + 1.0)
    index2 = index**2
    opd = math.copysign(2.0 * thickness * math.sqrt(abs(q2)), q2)
    # Characteristic matrix with incident and exit admittances both c.
    # This also evaluates the exact critical-angle case, using sinc(0)=1.
    scales = np.array((1.0, 1.0 / index2))
    contrast = (c**2 - q2 * scales**2) / (2.0 * c * scales)
    q = np.sqrt(complex(q2))
    resonance_gain = max(abs(contrast / q)) if q2 > 0.0 else 0.0
    nm, rgb = reference_observer(opd, resonance_gain, 16)
    phase = (2.0 * thickness * q) / nm
    off_diagonal = np.sinc(phase).real * (2.0 * np.pi * thickness / nm)
    strength = (contrast[:, None] * off_diagonal)**2
    expected = (strength / (1.0 + strength)).mean(axis=0) @ rgb
    return np.clip(actual, 0.0, 1.0), np.clip(expected, 0.0, 1.0)


def physical_cases():
    # Paths include the endpoints of both fade bands, critical incidence, and
    # sub- and super-unity film indices at fixed grazing directions.
    for index in (.01, .2, .75, .99, .999999, 1., 1.000001, 1.33, 1.4, 2.5, 20.):
        critical = math.sqrt(max(0.0, -(index - 1.0) * (index + 1.0)))
        for c in (0., 1e-6, .001, .02, .25, .5, .75, .99, 1.):
            q2 = c**2 + (index - 1.0) * (index + 1.0)
            paths = (0., 20., 100., 350., 440., 549.) if q2 < 0.0 else (
                0., 20., 100., 390., 442., 605., 770., 889., 1800., 2700., 3300.,
            )
            if q2:
                for path in paths:
                    yield c, index, path / (2.0 * math.sqrt(abs(q2)))
        if critical:
            for c in (critical * (1.0 - 1e-6), critical, critical * (1.0 + 1e-6)):
                for thickness in (0., 100., 1000., 5000.):
                    yield c, index, thickness
    for centre in (1., 1.33):
        for index in np.linspace(centre - 1e-4, centre + 1e-4, 81):
            for d in (.01, 100., 450.):
                yield .02, index, d


def historical_physical_cases():
    # Preserve the original percentile population as the domain sweep grows.
    cosines = (.001, .002, .005, .01, .02, .035, .05, .1, .25, .5, .75, 1.)
    propagating = (0., 20., 100., 300., 750., 1200., 1800., 2300.,
                   2699., 2850., 2990., 3100., 3200., 3275., 3300.)
    evanescent = (0., 20., 100., 350., 500., 549.)
    for index in (.75, .99, 1., 1.1, 1.33, 1.4, 1.7):
        for cosine in cosines:
            q2 = cosine**2 + (index - 1.) * (index + 1.)
            for path in evanescent if q2 < 0. else propagating:
                yield cosine, index, path / (2. * math.sqrt(abs(q2)))


class MatchedFilmBake(unittest.TestCase):
    def test_analytic_airy_sweep(self):
        atlas = np.fromfile(ATLAS, dtype="<f2").reshape(HEIGHT, WIDTH, 4)
        atlas = atlas[:, :, :3].astype(np.float64)
        self.assertTrue(np.isfinite(atlas).all())
        # Eight subintervals along each axis, including exact texel centres,
        # all cell interiors, and the endpoints of the actual sampling domain.
        subdivisions = 8
        rows = np.linspace(0, HEIGHT - 1, (HEIGHT - 1) * subdivisions + 1)
        columns = np.linspace(0, WIDTH - 1, (WIDTH - 1) * subdivisions + 1)
        finite_gain = columns[:-1] / (WIDTH - 1 - columns[:-1])
        gain = np.r_[finite_gain, np.inf]
        worst = (0.0, 0.0, 0.0, 0)
        for row in rows:
            opd = optical_path(row)
            expected = reduced_reference(opd, gain, 12)
            error = abs(sample(atlas, row, columns) - expected)
            col, channel = np.unravel_index(error.argmax(), error.shape)
            worst = max(worst, (error[col, channel], row, columns[col], channel))

        # Independently verify reference convergence at the worst point and
        # across the two thickest rows and the observer-band crossings.
        for path in (MIN_OPD_NM, optical_path(worst[1]), BLUE_NM, 442., RED_NM,
                     MAX_OPD_NM - 1., MAX_OPD_NM):
            np.testing.assert_allclose(
                reduced_reference(path, gain, 12), reduced_reference(path, gain, 24),
                atol=2e-7, rtol=0.0,
            )

        physical = (0., ())
        for case in physical_cases():
            actual, expected = physical_response(atlas, *case)
            cosine, index, _ = case
            if index == 1.0 and cosine > 0.0:
                np.testing.assert_array_equal(actual, np.zeros(3))
            physical = max(physical, (float(abs(actual - expected).max()), case))
        print(f"{len(rows) * len(columns):,} Airy atlas samples; "
              f"maximum {worst[0]:.8f}, path {optical_path(worst[1]):.4f} nm, "
              f"row {worst[1]}, column {worst[2]}, RGB channel {worst[3]}; "
              f"physical max {physical[0]:.8f} at {physical[1]}", flush=True)
        original_errors = []
        for case in historical_physical_cases():
            actual, expected = physical_response(atlas, *case)
            original_errors.append(abs(actual - expected))
        p99 = float(np.quantile(original_errors, .99))
        cosine, index, path = .02, 1.4, 1800.
        thickness = path / (2. * math.sqrt(cosine**2 + (index - 1.) * (index + 1.)))
        actual, expected = physical_response(atlas, cosine, index, thickness)
        grazing_error = float(abs(actual - expected).max())
        print(f"{len(original_errors)} original physical cases: p99 {p99:.8f}; "
              f"grazing (cosine {cosine}, IOR {index}, optical path {path:g} nm) "
              f"max {grazing_error:.8f}, table {actual}, Airy {expected}", flush=True)
        self.assertLess(max(worst[0], physical[0]), .002)
        self.assertLess(p99, .001, "original physical sweep p99")
        self.assertLess(grazing_error, .001, "named 1800 nm grazing case")


ATLAS = Path(__file__).with_name("matched-sheet.rgba16f")

if __name__ == "__main__":
    if len(sys.argv) > 1:
        ATLAS = Path(sys.argv.pop(1))
    unittest.main()
