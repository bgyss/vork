"""Shared inputs for fixed-tick solver modules."""
import math
import re
from fractions import Fraction
from typing import Required, TypedDict, Unpack

from ..assembly import resource_name
from ..types import Scene

Vector = list[float] | tuple[float, float, float]
POINT_COLUMNS = ('POSITION', 'velocity', 'id', 'age', 'life', 'width', 'color')
GRID_NAMES = ('density', 'temperature', 'fuel', 'velocity')


class Domain(TypedDict):
    origin: Vector
    size: Vector
    resolution: list[int] | tuple[int, int, int]


class ProgramRef(TypedDict):
    program: str


class Source(TypedDict, total=False):
    node: str
    buffer: str
    program: str
    rate: float
    velocity: Vector


class Options(TypedDict, total=False):
    name: Required[str]
    dt: str | float
    gravity: Vector
    collider: str | list[str]
    domain: Domain
    source: Source
    wind: Vector
    turbulence: float
    drag: float
    force: ProgramRef
    seed: int


def _finite(x):
    return type(x) in (float, int) and math.isfinite(x)


def _resolve_inputs(scene: Scene, **options: Unpack[Options]) -> Options:
    """Resolve shared defaults without writing to the scene."""
    name = options.get('name')
    resource_name(name, 'state')

    def require(condition, fix):
        if not condition:
            raise ValueError(f'{name}: {fix}')

    def vector(v, key):
        require(isinstance(v, (list, tuple)) and len(v) == 3 and all(map(_finite, v)),
                f'give {key} three finite numbers')

    def reference(v):
        return isinstance(v, str) and bool(v.strip())

    require(options.keys() <= Options.__annotations__.keys(), 'use the shared sim option names')
    scene_dt = (scene.get('simulation') or {}).get('dt', '1/240')
    result = dict(dt=scene_dt, gravity=[0, -9.81, 0], wind=[0, 0, 0], collider=[],
                     turbulence=0, drag=0, seed=1) | options
    dt = result['dt']
    if isinstance(dt, str):
        require(re.fullmatch(r'[0-9]+/[1-9][0-9]*', dt) and Fraction(dt) > 0,
                'give dt positive seconds or a positive fraction')
    else:
        require(_finite(dt) and dt > 0, 'give dt positive seconds or a positive fraction')
    for key in ('gravity', 'wind'):
        vector(result[key], key)
    for key in ('drag', 'turbulence'):
        require(_finite(result[key]) and result[key] >= 0, f'give {key} a nonnegative finite strength')
    require(type(result['seed']) is int and 0 <= result['seed'] <= 0xffffffff, 'give seed a u32')
    collider = result['collider']
    require(reference(collider) or isinstance(collider, list) and all(map(reference, collider)),
            'give collider a node name or list of names')
    if 'domain' in result:
        d = result['domain']
        require(isinstance(d, dict) and d.keys() == {'origin', 'size', 'resolution'},
                'give domain origin, size and resolution')
        for key in d:
            vector(d[key], 'domain.' + key)
        require(all(x > 0 for x in d['size']) and all(type(x) is int and x > 0 for x in d['resolution']),
                'give domain positive sizes and positive integer cell counts')
        cells = [s / n for s, n in zip(d['size'], d['resolution'])]
        require(min(cells) > 0 and all(math.isclose(c, cells[0]) for c in cells),
                'adjust size or resolution for cubic cells')
    if 'source' in result:
        s = result['source']
        require(isinstance(s, dict) and s.keys() <= Source.__annotations__.keys(),
                'give source one node, buffer or program and optional rate and velocity')
        refs = s.keys() & {'node', 'buffer', 'program'}
        require(len(refs) == 1 and reference(s[next(iter(refs))]), 'name exactly one source node, buffer or program')
        if 'rate' in s:
            require(_finite(s['rate']) and s['rate'] >= 0, 'give source.rate a nonnegative finite rate')
        if 'velocity' in s:
            vector(s['velocity'], 'source.velocity')
    if 'force' in result:
        f = result['force']
        require(isinstance(f, dict) and f.keys() == {'program'} and reference(f['program']),
                'give force a program name')
    return result
