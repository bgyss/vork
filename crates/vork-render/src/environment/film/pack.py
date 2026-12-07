"""Pack generate.cpp's coefficient grid into the filtered scattering volume."""

import ctypes
import sys
from pathlib import Path

import numpy as np

from atlas_registry import coated_ior_knots, coated_literal

MU, ROUGHNESS, ANISOTROPY, AZIMUTH_SPANS, GROUPS, COLUMNS, ROWS = (
    coated_literal(name) for name in
    ("MU", "ROUGHNESS", "ANISOTROPY", "AZIMUTH_SPANS", "GROUPS", "COLUMNS", "ROWS")
)
AZIMUTH = 3 * AZIMUTH_SPANS + 1
IOR = 2 * len(coated_ior_knots()) - 1
TILE_WIDTH = MU + 1  # Directional knots followed by their projected mean.
GRAZING_END_ROW = coated_literal("GRAZING_END_ROW")
MU_MEASURE_POWER = coated_literal("MU_MEASURE_POWER")
TAIL_PLANE = coated_literal("TAIL_PLANE")
GRAZING_SCALE = coated_literal("GRAZING_SCALE") / coated_literal("GRAZING_LIMIT")


def grazing_mu_weights() -> np.ndarray:
    # The grazing rows use x = mu/(25*alpha). Integrate the linear
    # basis in 2*x dx on [0,1]. The shader restores (25*alpha)^2.
    ratio = GRAZING_SCALE / (1 + GRAZING_SCALE)
    t = np.linspace(0, 1 - ratio**2, MU)
    x = GRAZING_SCALE * (1 / np.sqrt(1 - t) - 1)
    x[-1] = 1
    mass = np.diff(x**2)
    moment = x**2 - 2 * GRAZING_SCALE**2 * (
        np.log1p(x / GRAZING_SCALE) - x / (x + GRAZING_SCALE)
    )
    rising = (np.diff(moment) - t[:-1] * mass) / np.diff(t)
    return np.r_[mass-rising, 0.] + np.r_[0., rising]

def pack(source: Path) -> np.ndarray:
    coefficients = np.fromfile(source, dtype="<f4").reshape(
        ANISOTROPY, ROUGHNESS, AZIMUTH, MU, IOR, GROUPS*4
    ).astype(np.float64)
    # Convert the interior azimuth samples of each patch into Bernstein
    # controls. Its endpoints are shared with the adjacent patch.
    for first in range(0, AZIMUTH - 1, 3):
        a, u, v, b = np.moveaxis(coefficients[:, :, first:first+4].copy(), 2, 0)
        left, right = 27*u-8*a-b, 27*v-a-8*b
        coefficients[:, :, first+1] = (2*left-right)/18
        coefficients[:, :, first+2] = (2*right-left)/18

    # Integrate the same directional interpolation used by the shader. The
    # projected measure for mu = t^(3/2) is 3*t² dt; azimuth is uniform.
    # Quantize before finding the mean so it integrates the shipped controls.
    coefficients = coefficients.astype("<f2")
    left = np.arange(MU-1)/(MU-1)
    right = left+1/(MU-1)
    power = MU_MEASURE_POWER
    mass = right**power-left**power
    moment = power/(power+1)*(right**(power+1)-left**(power+1))
    rising = (MU-1)*(moment-left*mass)
    weights = np.r_[mass-rising, 0.] + np.r_[0., rising]
    # Each cubic Bernstein basis function integrates to 1/4 of its span.
    azimuth_weights = np.ones(AZIMUTH)
    azimuth_weights[3:-1:3] = 2
    azimuth_weights /= 4 * AZIMUTH_SPANS
    means = np.einsum("p,m,arpmic->aric", azimuth_weights, weights, coefficients)
    means[:, :GRAZING_END_ROW] = np.einsum(
        "p,m,arpmic->aric", azimuth_weights, grazing_mu_weights(), coefficients[:, :GRAZING_END_ROW]
    )
    # Plane one of the mean column holds the azimuth-averaged tail endpoint.
    tails = np.einsum("p,arpic->aric", azimuth_weights, coefficients[:, :GRAZING_END_ROW+1, :, -1])

    tiles = ANISOTROPY*IOR*GROUPS
    tile_rows = COLUMNS*ROWS
    depth = (tiles+tile_rows-1)//tile_rows*AZIMUTH
    volume = np.zeros((depth, ROWS*ROUGHNESS, COLUMNS*TILE_WIDTH, 4), dtype="<f2")
    for i in range(IOR):
        for a in range(ANISOTROPY):
            for group in range(GROUPS):
                tile = (i*ANISOTROPY+a)*GROUPS+group
                z, y, x = tile//tile_rows*AZIMUTH, tile//COLUMNS%ROWS*ROUGHNESS, tile%COLUMNS*TILE_WIDTH
                components = slice(4*group, 4*group+4)
                volume[z:z+AZIMUTH, y:y+ROUGHNESS, x:x+MU] = coefficients[a, :, :, :, i, components].transpose(1, 0, 2, 3)
                volume[z, y:y+ROUGHNESS, x+MU] = means[a, :, i, components]
                volume[z+TAIL_PLANE, y:y+GRAZING_END_ROW+1, x+MU] = tails[a, :, i, components]
    if not np.isfinite(volume).all():
        raise ValueError("nonfinite coated dielectric coefficients")
    return volume


def compress(volume: np.ndarray) -> bytes:
    lz4 = ctypes.CDLL("liblz4.so.1")
    lz4.LZ4_compressBound.argtypes = [ctypes.c_int]
    lz4.LZ4_compress_HC.argtypes = [
        ctypes.c_void_p, ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int
    ]
    size = volume.nbytes
    compressed = ctypes.create_string_buffer(lz4.LZ4_compressBound(size))
    written = lz4.LZ4_compress_HC(volume.ctypes.data, compressed, size, len(compressed), 12)
    if written <= 0:
        raise RuntimeError("failed to compress coated dielectric coefficients")
    return compressed.raw[:written]


if __name__ == "__main__":
    output = Path(__file__).with_name("deficit.rgba16f.lz4")
    output.write_bytes(compress(pack(Path(sys.argv[1]))))
