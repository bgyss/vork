"""Shared assembly for SDK library modules. Builders stage fully qualified resources."""
from collections.abc import Mapping
from typing import TypedDict, NotRequired

from .types import Scene


class BuildResult(TypedDict):
    added: dict[str, list[str]]
    take: NotRequired[object]  # Reserved for published evaluated outputs.


KINDS = ('nodes', 'geometry', 'buffers', 'programs', 'images', 'materials')


def resource_name(name: str, local: str) -> str:
    for part in (name, local):
        if not isinstance(part, str) or not part.strip() or '/' in part or '.' in part:
            raise ValueError(f'{name!r}: supply nonempty name components without / or .')
    return f'{name}_{local}'


def _names(nodes, name):
    if not isinstance(nodes, list):
        raise ValueError(f'{name}: supply nodes as a list')
    for node in nodes:
        if not isinstance(node, Mapping):
            raise ValueError(f'{name}: supply each node as an object')
        yield node.get('name')
        yield from _names(node.get('children', []), name)


def assemble(scene: Scene, name: str, fragment: Mapping) -> BuildResult:
    """Validate every addition before committing any of the module's resources."""
    prefix = resource_name(name, '_')[:-1]
    added = {}
    for kind, entries in fragment.items():
        if kind not in KINDS:
            raise ValueError(f'{name}: add named resources from {KINDS}')
        if kind == 'nodes':
            names = list(_names(entries, name))
            existing = set(_names(scene.get(kind, []), name))
        else:
            if not isinstance(entries, Mapping):
                raise ValueError(f'{name}: supply a name-to-resource map for {kind}')
            names = list(entries)
            existing = scene.get(kind, {})
        if any(not isinstance(n, str) or not n.startswith(prefix) or n == prefix or '/' in n or '.' in n for n in names):
            raise ValueError(f'{name}: give every {kind} entry a name under {prefix}')
        if len(names) != len(set(names)) or any(n in existing for n in names):
            raise ValueError(f'{name}: duplicate {kind} name; choose a distinct name')
        added[kind] = names
    for kind, entries in fragment.items():
        if kind == 'nodes':
            scene.setdefault(kind, []).extend(entries)
        else:
            scene.setdefault(kind, {}).update(entries)
    return {'added': added}
