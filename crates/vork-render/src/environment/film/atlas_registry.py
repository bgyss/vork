"""Read literal atlas dimensions and sampling parameters from the shader ABI."""

from pathlib import Path
import re

REGISTRY = Path(__file__).resolve().parents[4] / "vork-slang/src/registry.rs"
REGISTRY_SOURCE = REGISTRY.read_text()


def registry_literal(name, cast):
    # Use the same constants as the renderer. Fail if a coordinate stops
    # being a numeric literal, instead of falling back to a baked default.
    pattern = rf'"REG_{name}" = ([0-9.]+);'
    match = re.search(pattern, REGISTRY_SOURCE)
    if match is None:
        raise ValueError(f"Expected a numeric literal for REG_{name} in {REGISTRY}")
    return cast(match[1])


COATED_FIT_LITERALS = (
    "MU", "ROUGHNESS", "ANISOTROPY", "AZIMUTH_SPANS", "GROUPS",
    "MU_MEASURE_POWER", "GRAZING_END_ROW", "GRAZING_LIMIT", "GRAZING_SCALE",
)


def coated_literal(name):
    return registry_literal(f"COATED_FILM_{name}", int)


def coated_ior_knots():
    match = re.search(r"const COATED_FILM_IOR_KNOTS: &\[f64\] = &\[([^]]+)\];", REGISTRY_SOURCE)
    if match is None:
        raise ValueError(f"Expected coated film IOR knots in {REGISTRY}")
    return tuple(float(knot) for knot in match[1].split(",") if knot.strip())


if __name__ == "__main__":
    # Supply the same constants to the standalone C++ coefficient generator.
    knots = ",".join(map(str, coated_ior_knots()))
    flags = [f"-DCOATED_FILM_{name}={coated_literal(name)}" for name in COATED_FIT_LITERALS]
    print(*flags, f"-DCOATED_FILM_IOR_KNOTS={knots}")
