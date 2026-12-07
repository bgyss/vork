"""Inventory of first-party native executables shipped at the package root."""
import argparse
import hashlib
import json
from pathlib import Path


def native_executables(platform):
    """Map executable names to attribution directories, where applicable."""
    rows = json.loads(Path(__file__).with_name('package-native.json').read_text(encoding='utf-8'))
    suffix = '.exe' if platform == 'windows-x64' else ''
    return {row['name'] + suffix: row.get('notices') for row in rows}


def dependency_manifests(platform):
    return {name: f'{notices}/dependencies.json'
            for name, notices in native_executables(platform).items() if notices}


def executable_digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def signed_dependencies(manifest, binary):
    metadata = json.loads(manifest)
    if metadata['executable'] != binary.name:
        raise ValueError(f'dependency manifest must name {binary.name}')
    metadata['executable_sha256'] = executable_digest(binary)
    return (json.dumps(metadata, indent=2) + '\n').encode()


def verify_native_executables(tree, platform):
    for name in native_executables(platform):
        binary = tree / name
        if not binary.is_file() or binary.is_symlink():
            raise ValueError(f'missing regular runtime executable {name}')
    for name, path in dependency_manifests(platform).items():
        manifest = tree / path
        if not manifest.is_file() or manifest.is_symlink():
            raise ValueError(f'missing regular dependency manifest {path}')
        metadata = json.loads(manifest.read_bytes())
        if (metadata.get('executable') != name or metadata.get('platform') != platform
                or metadata.get('executable_sha256') != executable_digest(tree / name)):
            raise ValueError(f'{path} does not match packaged executable {name}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('platform', choices=('darwin-arm64', 'linux-x64', 'windows-x64'))
    parser.add_argument('--with-notices', action='store_true')
    args = parser.parse_args()
    executables = native_executables(args.platform)
    print(*executables, sep='\n')
    if args.with_notices:
        for directory in executables.values():
            if directory:
                print(directory)
