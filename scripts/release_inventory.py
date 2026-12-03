"""Select shipped source inputs and native registry files for a release."""
import json
from pathlib import Path
import shutil
import subprocess

from runtime_platform import redundant_library_names

DIST = Path(__file__).resolve().parents[1] / 'dist'
RELEASE_MANIFEST = 'vork-release.json'


def archive_inputs():
    return json.loads((DIST / 'archive-inputs.json').read_text(encoding='utf-8'))


def example_payload():
    lines = (DIST / 'example-payload.txt').read_text(encoding='utf-8').splitlines()
    return [line for line in lines if line and not line.startswith('#')]


def library_inputs(binary):
    """Read the program registry's exact external file paths."""
    try:
        inputs = json.loads(subprocess.check_output([str(binary), 'release-library-inputs']))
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
    """Stage the program registry's external files, preserving runtime paths."""
    paths = sorted(library_inputs(binary))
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
    suffix = '.exe' if platform == 'windows-x64' else ''
    binary = tree / ('vork' + suffix)
    runtime_paths.update(map(Path, (binary.name, 'vork-slang-filesystem' + suffix,
                                    'slang', 'oidn', 'shaders')))
    for path in sorted(runtime_paths | {Path('sdk'), Path('python')}):
        if not (tree / path).exists():
            raise ValueError(f'incomplete release tree: missing {path.as_posix()}')
    if not binary.is_file() or not binary.resolve().is_relative_to(tree):
        raise ValueError(f'invalid runtime executable: {binary}')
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
