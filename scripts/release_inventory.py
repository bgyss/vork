"""Select shipped source inputs and native registry files for a release."""
import json
import os
from pathlib import Path
import shutil
import subprocess

from example_inventory import parse_example_payload
from runtime_platform import redundant_library_names
from package_native import native_executables, verify_native_executables

DIST = Path(__file__).resolve().parents[1] / 'dist'
RELEASE_MANIFEST = 'vork-release.json'


def archive_inputs():
    return json.loads((DIST / 'archive-inputs.json').read_text(encoding='utf-8'))


def example_payload():
    return parse_example_payload((DIST / 'example-payload.txt').read_text(encoding='utf-8'))


def export_targets(exports):
    if isinstance(exports, str):
        yield exports
    elif isinstance(exports, dict):
        for target in exports.values():
            yield from export_targets(target)
    elif isinstance(exports, list):
        for target in exports:
            yield from export_targets(target)


def registry_sdk(tree, exports):
    """Return the SDK manifest and the checked inputs for the main npm package."""
    sdk = tree.resolve() / 'sdk'
    if sdk.is_symlink() or not sdk.is_dir():
        raise ValueError(f'expected an extracted SDK directory: {sdk}')

    def checked(path):
        target = path.resolve()
        if not target.is_relative_to(sdk):
            raise ValueError(f'SDK path escapes extracted SDK: {path.relative_to(sdk)}')
        if not target.is_file():
            raise ValueError(f'expected an SDK regular file: {path.relative_to(sdk)}')
        return target

    manifest = checked(sdk / 'package.json')
    paths = {name: checked(sdk / name) for name in ('LICENSE', 'scene.schema.json')}
    for path in sdk.rglob('*'):
        name = path.relative_to(sdk).as_posix()
        if name in ('LICENSE', 'scene.schema.json', 'package.json'):
            continue
        if path.is_symlink() or path.is_file():
            paths['dist/' + name] = checked(path)
    for target in export_targets(exports):
        if target.removeprefix('./') not in paths:
            raise ValueError(f'archive SDK is missing declared package entry {target}')
    return json.loads(manifest.read_text(encoding='utf-8')), paths


def library_inputs(binary, source_root):
    """Read the program registry and std recipe external file paths."""
    try:
        env = dict(os.environ, VORK_RELEASE_LIBRARY_SOURCE=str(source_root.resolve()))
        inputs = json.loads(subprocess.check_output([str(binary), 'release-library-inputs'], env=env))
    except subprocess.CalledProcessError as error:
        raise ValueError(f'could not list library program inputs from {binary}') from error
    return library_paths(inputs, binary)


def library_paths(inputs, source):
    if not isinstance(inputs, list) or not all(isinstance(name, str) for name in inputs):
        raise ValueError(f'invalid library program input list from {source}')
    paths = set()
    for name in inputs:
        path = Path(name)
        if (len(path.parts) < 2 or path.parts[0] != 'libraries' or '..' in path.parts
                or '\\' in name or ':' in name or path.as_posix() != name):
            raise ValueError(f'invalid library program input: {name}')
        paths.add(path)
    return paths


def stage_library_inputs(binary, source_root, stage):
    """Stage external library files, preserving runtime paths."""
    paths = sorted(library_inputs(binary, source_root))
    for path in paths:
        source, target = source_root / path, stage / path
        if not source.is_file():
            raise ValueError(f'missing library program input in source: {path.as_posix()}')
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, target)
    return [path.as_posix() for path in paths]


def registry_runtime(tree, platform):
    """Select the same files for registry assembly and byte verification."""
    tree = tree.resolve()
    inputs = archive_inputs()
    runtime_paths = {Path(entry['destination']) for entry in inputs if entry.get('registry_runtime')}
    archive_only = {Path(entry['destination']) for entry in inputs if not entry.get('registry_runtime')}
    archive_only.update(Path(Path(name).parts[0]) for name in example_payload())
    # These paths are generated during packaging, along with any platform
    # signing metadata and pipeline seeds sealed into the shader directory.
    executables = native_executables(platform)
    runtime_paths.update(map(Path, (*executables, *(d for d in executables.values() if d),
                                   'slang', 'oidn', 'shaders')))
    for path in sorted(runtime_paths | {Path('sdk'), Path('python')}):
        if not (tree / path).exists():
            raise ValueError(f'incomplete release tree: missing {path.as_posix()}')
    verify_native_executables(tree, platform)
    manifest = tree / RELEASE_MANIFEST
    if not manifest.is_file() or manifest.is_symlink():
        raise ValueError(f'invalid release manifest: {manifest}')
    metadata = json.loads(manifest.read_text(encoding='utf-8'))
    paths = library_paths(metadata.get('library_inputs') if isinstance(metadata, dict) else None, manifest)
    for path in sorted(paths):
        file = tree / path
        if not file.is_file() or file.is_symlink():
            raise ValueError(f'incomplete release tree: missing regular file {path.as_posix()}')
    runtime_paths.update(paths)
    archive_only.difference_update(paths)
    if platform == 'darwin-arm64':
        runtime_paths.add(Path('macos-runtime.json'))
    if platform == 'linux-x64' and (tree / 'vork-build.json').exists():
        runtime_paths.add(Path('vork-build.json'))
    parents = {parent for path in runtime_paths | archive_only for parent in path.parents}
    runtime = {}
    for file in sorted(tree.rglob('*')):
        relative = file.relative_to(tree)
        if relative in archive_only or not archive_only.isdisjoint(relative.parents):
            continue
        if relative not in runtime_paths and runtime_paths.isdisjoint(relative.parents):
            if relative in parents and file.is_dir() and not file.is_symlink():
                continue
            raise ValueError(f'unexpected release content: {relative.as_posix()}')
        if not file.resolve().is_relative_to(tree):
            raise ValueError(f'runtime symlink escapes tree: {relative.as_posix()}')
        if file.is_symlink() and not file.is_file():
            raise ValueError(f'runtime link must target a regular file: {relative.as_posix()}')
        if file.is_file():
            runtime[relative.as_posix()] = file
    # npm drops links. Keep each library under the SONAME the loader requests.
    for name in redundant_library_names(runtime):
        del runtime[name]
    return runtime
