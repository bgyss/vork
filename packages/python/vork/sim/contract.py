"""Shared simulation option types."""
from typing import Literal, Required, TypedDict


Vector = list[float] | tuple[float, float, float]
GRID_NAMES = ('density', 'temperature', 'fuel', 'velocity', 'flame')


class Domain(TypedDict):
    origin: Vector
    size: Vector
    resolution: list[int] | tuple[int, int, int]


class SmokeProgram(TypedDict):
    program: str


class _RateSource(TypedDict):
    rate: Vector


SmokeSource = _RateSource | SmokeProgram


class SmokeOptions(TypedDict, total=False):
    name: Required[str]
    dt: str | float
    seed: int
    domain: Domain
    source: SmokeSource | list[SmokeSource]
    modifier: SmokeProgram
    force: SmokeProgram
    radius: float
    cooling_rate: float
    burn_rate: float
    soot_yield: float
    expansion: float
    boundary: Literal["closed", "open"]
    collider: list[str]
    turbulence: float
    buoyancy: float
    extinction: float
    emission: Vector


class RigidBox(TypedDict):
    type: Literal['box']
    size: Vector


class RigidSphere(TypedDict):
    type: Literal['sphere']
    radius: float


class RigidConvexHull(TypedDict):
    type: Literal['convex_hull']
    vertices: list[Vector]


RigidShape = RigidBox | RigidSphere | RigidConvexHull


class RigidBody(TypedDict, total=False):
    geometry: Required[str]
    shape: Required[RigidShape]
    materials: list[str]
    translation: Vector
    rotation: list[float] | tuple[float, float, float, float]
    velocity: Vector
    angular_velocity: Vector
    mass: float
    friction: float
    bounciness: float


class RigidTriangleMesh(TypedDict):
    type: Literal['triangle_mesh']


class RigidCollider(TypedDict, total=False):
    node: Required[str]
    shape: Required[RigidShape | RigidTriangleMesh]
    friction: float
    bounciness: float


class RigidForce(TypedDict, total=False):
    program: Required[str]
    inputs: dict[str, object]


class RigidOptions(TypedDict, total=False):
    name: Required[str]
    body: Required[list[RigidBody]]
    collider: list[RigidCollider]
    dt: str | float
    seed: int
    gravity: Vector
    sleep: bool
    force: RigidForce


class PieceGroup(TypedDict):
    geometry: str
    node: str
    id: list[int]


class RigidResources(TypedDict):
    nodes: list[str]
    programs: list[str]
    materials: list[str]
    buffers: list[str]
    pieces: list[PieceGroup]


class RigidResult(TypedDict):
    added: RigidResources


class SoftOptions(TypedDict, total=False):
    name: Required[str]
    body: Required[str]
    collider: str
