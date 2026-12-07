#!/usr/bin/env python3
"""Stage, verify and repackage a private machine-built Windows signing input."""

import argparse
from hashlib import file_digest
from io import BytesIO
import json
import os
from pathlib import Path, PureWindowsPath
import re
import shutil
import stat
from tempfile import TemporaryFile
import tomllib
import zipfile

from package_native import dependency_manifests, native_executables, signed_dependencies
from release_platforms import WINDOWS, archive_name
from vdb_dist import vdb_asset

ROOT = Path(__file__).resolve().parents[1]
PART_SIZE = 64 * 1024 * 1024  # Below GitHub's per-blob push limit.
RECEIPT = 'package-build.json'
SIGN_PATHS = (*native_executables(WINDOWS),
              *Path(__file__).with_name('windows-signing-paths.txt').read_text(encoding='utf-8').splitlines())
SHA256 = re.compile(r'[0-9a-f]{64}')
VERSION = re.compile(r'vork-(\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?)-windows-x64\.zip')


def digest(path):
    with path.open('rb') as stream:
        return file_digest(stream, 'sha256').hexdigest()


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2) + '\n', encoding='utf-8')


def write_checksum(path, sha256):
    (path.parent / 'SHA256SUMS').write_text(f'{sha256}  {path.name}\n', encoding='utf-8', newline='\n')


def package_files(name):
    match = VERSION.fullmatch(name)
    if not match:
        raise ValueError(f'Expected a Windows x64 release ZIP, got {name!r}')
    version = match[1]
    return {
        name: 'archive_sha256',
        f'usd/vork-usd-{version}-{WINDOWS}.tar.gz': 'usd_sha256',
        f'vdb/{vdb_asset(version, WINDOWS)}': 'vdb_sha256',
    }


def verify_machine(directory, expected_sha):
    proof = json.loads((directory / RECEIPT).read_text(encoding='utf-8-sig'))
    if proof.get('signed') is not False or not re.fullmatch(r'[0-9a-f]{40}', proof.get('commit', '')):
        raise ValueError('Expected an unsigned build-machine receipt with a source commit')
    if not SHA256.fullmatch(expected_sha) or proof.get('archive_sha256') != expected_sha:
        raise ValueError('Input SHA-256 does not match the machine receipt')
    archives = list(directory.glob('vork-*-windows-x64.zip'))
    if len(archives) != 1:
        raise ValueError('Expected one machine-built Windows ZIP')
    archive, = archives
    for name, field in package_files(archive.name).items():
        if digest(directory / name) != proof.get(field):
            raise ValueError(f'{name} does not match {field} in the machine receipt')
    return archive, proof


def stage(machine, destination):
    proof = json.loads((machine / RECEIPT).read_text(encoding='utf-8-sig'))
    archive, _ = verify_machine(machine, proof['archive_sha256'])
    destination.mkdir()
    # Keep ZIPs and component archives byte-for-byte. Use an orphan commit for the
    # parts so the handoff stays in the private repo and out of source history.
    with TemporaryFile() as stream:
        with zipfile.ZipFile(stream, 'w') as bundle:
            for name in (RECEIPT, *package_files(archive.name)):
                bundle.write(machine / name, name)
        stream.seek(0)
        index = 0
        while part := stream.read(PART_SIZE):
            (destination / f'part-{index:04d}').write_bytes(part)
            index += 1
    print(proof['archive_sha256'])


def receive(parts, work, expected_sha, release):
    work.mkdir()
    inputs = work / 'inputs'
    inputs.mkdir()
    chunks = sorted(parts.glob('part-*'))
    if not chunks or [p.name for p in chunks] != [f'part-{i:04d}' for i in range(len(chunks))]:
        raise ValueError('Expected contiguous signing handoff parts starting at part-0000')
    with TemporaryFile() as stream:
        for chunk in chunks:
            with chunk.open('rb') as part:
                shutil.copyfileobj(part, stream)
        with zipfile.ZipFile(stream) as bundle:
            archives = [name for name in bundle.namelist() if VERSION.fullmatch(name)]
            if len(archives) != 1:
                raise ValueError('Expected one machine-built Windows ZIP in the handoff')
            paths = [RECEIPT, *package_files(archives[0])]
            if sorted(bundle.namelist()) != sorted(paths):
                raise ValueError('Unexpected handoff contents')
            for name in paths:
                target = inputs / name
                target.parent.mkdir(exist_ok=True)
                with bundle.open(name) as source, target.open('xb') as dest:
                    shutil.copyfileobj(source, dest)
    archive, proof = verify_machine(inputs, expected_sha)
    if release:
        version = tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf-8'))['workspace']['package']['version']
        if (not re.fullmatch(r'\d+\.\d+\.\d+', version)
                or os.environ['GITHUB_REF'] != f'refs/tags/v{version}'
                or archive.name != archive_name(version, WINDOWS)
                or proof['commit'] != os.environ['GITHUB_SHA']):
            raise ValueError('Machine package version and commit must match the production release tag')
        for name, field in package_files(archive.name).items():
            if name != archive.name:
                write_checksum(inputs / name, proof[field])
    tree = work / 'tree'
    tree.mkdir()
    with zipfile.ZipFile(archive) as package:
        members = checked_members(package)
        if not set(SIGN_PATHS).issubset(member.filename for member in members if not member.is_dir()):
            raise ValueError('Machine ZIP is missing a file required by the signing policy')
        for member in members:
            target = tree / member.filename
            if member.is_dir():
                target.mkdir(parents=True, exist_ok=True)
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            # Exclusive creation also catches aliases resolved by the Windows filesystem.
            with package.open(member) as source, target.open('xb') as dest:
                shutil.copyfileobj(source, dest)
    if digest(tree / 'shaders/manifest.json') != proof.get('shader_manifest_sha256'):
        raise ValueError('Machine ZIP shader manifest differs from the machine receipt')


def checked_members(package):
    members = package.infolist()
    names = set()
    for member in members:
        name = member.orig_filename.removesuffix('/')
        parts = name.split('/')
        mode = stat.S_IFMT(member.external_attr >> 16)
        if (mode not in (0, stat.S_IFDIR if member.is_dir() else stat.S_IFREG)
                or any(part in ('', '.', '..') or part.rstrip(' .') != part
                       or PureWindowsPath(part).is_reserved()
                       or re.search(r'[\\:<>|"?*\x00-\x1f]', part) for part in parts)
                or name.casefold() in names):
            raise ValueError(f'Unsafe or duplicate Windows ZIP member: {name!r}')
        names.add(name.casefold())
    return members


def pack(work, expected_sha, release):
    archive, machine = verify_machine(work / 'inputs', expected_sha)
    dist = work / 'dist'
    dist.mkdir()
    output = dist / archive.name
    # Copy every non-signable member from the original ZIP, including third-party
    # signatures and shader bytes. Take signed PE files from staging and bind the
    # original dependency inventories to those new bytes.
    with zipfile.ZipFile(archive) as original, zipfile.ZipFile(output, 'x') as signed:
        tree = work / 'tree'
        manifests = {path: signed_dependencies(original.read(path), tree / name)
                     for name, path in dependency_manifests(WINDOWS).items()}
        for member in original.infolist():
            if member.filename in SIGN_PATHS:
                path = tree / member.filename
                if digest(path) == member_digest(original, member):
                    raise ValueError(f'Signer left {member.filename} unchanged')
                source = path.open('rb')
                member.file_size = path.stat().st_size
            elif member.filename in manifests:
                data = manifests[member.filename]
                source = BytesIO(data)
                member.file_size = len(data)
            else:
                source = original.open(member)
            with source, signed.open(member, 'w') as dest:
                shutil.copyfileobj(source, dest)
    output_sha = digest(output)
    write_json(dist / RECEIPT, dict(
        commit=machine['commit'], input_archive_sha256=expected_sha, archive_sha256=output_sha,
        run_id=os.environ['GITHUB_RUN_ID'], workflow_sha=os.environ['GITHUB_WORKFLOW_SHA'],
        signed=True, rehearsal=not release, machine_build=machine,
    ))
    write_checksum(output, output_sha)
    if release:
        shutil.copyfile(ROOT / 'install.ps1', dist / 'install.ps1')


def member_digest(package, member):
    with package.open(member) as stream:
        return file_digest(stream, 'sha256').hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='command', required=True)
    sub.add_parser('sign-paths', help='list the package paths that require Authenticode signing')
    prepare = sub.add_parser('stage', help='prepare a directory of blobs for a private orphan commit')
    prepare.add_argument('machine', type=Path)
    prepare.add_argument('destination', type=Path)
    for name in ('receive', 'pack'):
        command = sub.add_parser(name)
        if name == 'receive':
            command.add_argument('parts', type=Path)
        command.add_argument('work', type=Path)
        command.add_argument('sha256')
        command.add_argument('--release', action='store_true')
    args = parser.parse_args()
    if args.command == 'sign-paths':
        print(*SIGN_PATHS, sep='\n')
    elif args.command == 'stage':
        stage(args.machine, args.destination)
    elif args.command == 'receive':
        receive(args.parts, args.work, args.sha256, args.release)
    else:
        pack(args.work, args.sha256, args.release)


if __name__ == '__main__':
    main()
