"""Release asset contract for the optional OpenVDB converter."""
import hashlib
import json
import os
from pathlib import PurePosixPath
import subprocess
import tarfile


PERMITTED_LICENCES = {
    'Apache-2.0', 'Apache-2.0 WITH LLVM-exception', 'BSD-2-Clause', 'BSD-3-Clause',
    'BSL-1.0', 'MIT', 'Zlib', 'LGPL-2.1-or-later', 'LicenseRef-vork-Preview',
    'Apple system terms', 'Microsoft terms',
}


def vdb_asset(version, platform):
    return f'vork-vdb-{version}-{platform}.tar.gz'


def check_vdb_asset(path, version, platform):
    """Require the platform's executable, audited dependency manifest and every declared notice."""
    filename = 'vork-vdb.exe' if platform == 'windows-x64' else 'vork-vdb'
    try:
        with tarfile.open(path, 'r:gz') as archive:
            members = archive.getmembers()
            names = {member.name for member in members}
            if len(names) != len(members) or any(not member.isfile() for member in members):
                raise ValueError('expected distinct regular files')
            with archive.extractfile('dependencies.json') as manifest_file:
                manifest = json.load(manifest_file)
            if (manifest['platform'], manifest['version'], manifest['executable']) != (platform, version, filename):
                raise ValueError('manifest platform, release version or executable mismatch')
            with archive.extractfile(filename) as binary:
                if hashlib.file_digest(binary, 'sha256').hexdigest() != manifest['executable_sha256']:
                    raise ValueError('executable checksum mismatch')
            components = manifest['components']
            if not {'openvdb', 'boost', 'tbb', 'imath', 'blosc', 'zlib', 'LZ4', 'Zstandard'} <= {
                component['name'] for component in components if component['notices']
            }:
                raise ValueError('incomplete dependency inventory')
            unexpected = {component['license'] for component in components} - PERMITTED_LICENCES
            if unexpected:
                raise ValueError(f'unreviewed converter licences: {", ".join(sorted(unexpected))}')
            if not manifest['native_imports']:
                raise ValueError('missing native import inventory')
            notices = {notice for component in components for notice in component['notices']}
            if 'OpenVDB-NOTICE.txt' not in notices:
                raise ValueError('missing OpenVDB attribution notice')
            if any(PurePosixPath(notice).name != notice or '\\' in notice or ':' in notice for notice in notices):
                raise ValueError('invalid notice filename')
            if names != {filename, 'dependencies.json'} | {f'licenses/{notice}' for notice in notices}:
                raise ValueError('packaged notices differ from the manifest')
    except (KeyError, TypeError, ValueError, OSError, tarfile.TarError) as error:
        raise ValueError(f'{path.name}: {error}') from error


def check_installed_converter(binary, version, *, cwd, env):
    executable = 'vork-vdb.exe' if os.name == 'nt' else 'vork-vdb'
    helper = binary.resolve().with_name('vdb') / version / executable
    if not helper.is_file():
        message = f'setup did not install the OpenVDB converter beside vork: {helper}'
        receipt = helper.parent.with_name(f'{version}.setup-error')
        if receipt.is_file():
            message += f'; {receipt.read_text(encoding="utf-8", errors="replace").strip()}'
        raise ValueError(message)
    try:
        result = subprocess.run([str(helper), '--version'], cwd=cwd, env=env, capture_output=True, timeout=30)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise ValueError(f'OpenVDB converter: {helper}: {error}') from error
    if result.returncode or result.stdout not in (b'vork-vdb 1\n', b'vork-vdb 1\r\n'):
        raise ValueError(f'OpenVDB converter: {helper} failed the version handshake (exit {result.returncode}, '
                         f'stdout {result.stdout!r}, stderr {result.stderr!r})')
