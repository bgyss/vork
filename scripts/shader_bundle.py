"""Release assets from the renderer's portable, content-addressed shader entries.

A bundle holds each entry as one XZ stream, `<entry name>.xz` (disk_cache.rs
reads it): a render expands only the few entries it needs.
"""
from concurrent.futures import ThreadPoolExecutor
import gzip
import hashlib
import json
import lzma
import os
from pathlib import Path
import posixpath
import re
import shutil
import sys
import tarfile
import tempfile

ENTRY = re.compile(r'[0-9a-f]{64}\.(?:path-engine-v1|path-stage-v[12]|slang-variant-v1|slang-program-v2|slang-resolve-v2|aov-resolve-v1|slang-closed-input-v1)\.entry')
PACKED = re.compile(ENTRY.pattern + r'\.xz')


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def cache_entry_prefix(name):
    """The filename binding that precedes the payload in the cache digest."""
    return b'vork-cache-entry-v2\0' + name.encode() + b'\0'


def _encoder_count(entry_count, resident_bytes, *, proc_self=Path('/proc/self')):
    cpus = len(os.sched_getaffinity(0)) if hasattr(os, 'sched_getaffinity') else os.cpu_count() or 1
    try:
        pages = os.sysconf('SC_AVPHYS_PAGES')
        page_size = os.sysconf('SC_PAGE_SIZE')
        if pages <= 0 or page_size <= 0:
            return 1
        available = pages * page_size
        if sys.platform == 'linux':
            memberships = (proc_self / 'cgroup').read_text().splitlines()
            mounts = [line.split(' - ', 1) for line in (proc_self / 'mountinfo').read_text().splitlines()]
            for membership in memberships:
                _, controllers, member = membership.split(':', 2)
                if not controllers:
                    kind, limit_file, usage_file = 'cgroup2', 'memory.max', 'memory.current'
                elif 'memory' in controllers.split(','):
                    kind, limit_file, usage_file = 'cgroup', 'memory.limit_in_bytes', 'memory.usage_in_bytes'
                else:
                    continue
                found_mount = False
                for fields, filesystem in mounts:
                    fs_type, _, options = filesystem.split()
                    if fs_type != kind or (kind == 'cgroup' and 'memory' not in options.split(',')):
                        continue
                    found_mount = True
                    root, mount = (
                        Path(re.sub(r'\\(040|011|012|134)', lambda match: chr(int(match[1], 8)), field))
                        for field in fields.split()[3:5]
                    )
                    # Match host_memory.rs: membership can be relative to the
                    # namespace root. Keep parent traversals inside the mount.
                    relative = Path(member)
                    if relative.is_relative_to(root):
                        relative = relative.relative_to(root)
                    elif relative.is_absolute():
                        relative = relative.relative_to('/')
                    group = mount if '..' in relative.parts else mount / relative
                    for directory in (group, *group.parents):
                        if not directory.is_relative_to(mount):
                            break
                        try:
                            limit = (directory / limit_file).read_text().strip()
                        except FileNotFoundError:
                            # The controller files can be absent at the root.
                            continue
                        if limit == 'max':
                            continue
                        limit = int(limit)
                        if not 0 <= limit < 2**64:
                            return 1
                        if limit >= 2**62:
                            # v1 represents unlimited as LONG_MAX rounded to a page.
                            continue
                        used = int((directory / usage_file).read_text())
                        if not 0 <= used < 2**64:
                            return 1
                        available = min(available, max(0, limit - used))
                if not found_mount:
                    return 1
    except (AttributeError, OSError, ValueError):
        # Always allow one encoder to make progress if headroom is unknown.
        return 1

    # Reserve the uncompressed entries and spend at most half the rest on
    # preset-6 encoders, which each use roughly 94 MiB.
    encoders = max(1, (available - resident_bytes) // (2 * 94 * 1024**2))
    return min(cpus, encoders, entry_count)


def export(binary, caches, output):
    # Preparation needs BLAKE3 to verify the renderer's existing cache envelope.
    # Packaging remains stdlib-only: its SHA-256 manifest binds these verified bytes.
    try:
        from blake3 import blake3
    except ImportError as error:
        raise RuntimeError('shader preparation requires blake3; run with uv run --with blake3==1.0.8 python scripts/prepare-shaders') from error
    entries = {}
    corrupt = {}
    for cache in caches:
        # A store holds entries as they are; a bundle beside a packaged binary holds them packed.
        for entry in sorted([*Path(cache).glob('*.entry'), *Path(cache).glob('*.entry.xz')]):
            packed = entry.suffix == '.xz'
            name = entry.name.removesuffix('.xz')
            if not ENTRY.fullmatch(name):
                continue
            data = entry.read_bytes()
            if packed:
                try:
                    data = lzma.decompress(data, format=lzma.FORMAT_XZ)
                except lzma.LZMAError:
                    data = b''
            checked = blake3(cache_entry_prefix(name))
            checked.update(memoryview(data)[32:])
            if len(data) <= 32 or data[:32] != checked.digest():
                corrupt.setdefault(name, entry)
                continue
            entries[name] = data
    # A valid duplicate wins in either store order; a corrupt unique entry fails
    # preparation before any output is published, rather than silently losing it.
    for name, entry in corrupt.items():
        if name not in entries:
            raise ValueError(f'corrupt shader artifact: {entry}')
    if not entries:
        raise ValueError('setup produced no portable shader artifacts')
    output = Path(output)
    output.mkdir(parents=True, exist_ok=False)
    def pack_entry(item):
        name, data = item
        # CRC64 and LZMA2 alone: what the renderer's decoder reads.
        packed = lzma.compress(data, format=lzma.FORMAT_XZ, check=lzma.CHECK_CRC64, preset=6)
        (output / (name + '.xz')).write_bytes(packed)
        return name + '.xz', hashlib.sha256(packed).hexdigest()

    encoders = _encoder_count(len(entries), sum(map(len, entries.values())))
    # Consume results in input order to preserve the serial manifest bytes.
    with ThreadPoolExecutor(max_workers=encoders) as workers:
        files = dict(workers.map(pack_entry, entries.items()))
    (output / 'manifest.json').write_text(json.dumps({
        'version': 2, 'binary_sha256': digest(binary), 'files': files,
    }, indent=2) + '\n')


def package(binary, source, output):
    source = Path(source)
    manifest = json.loads((source / 'manifest.json').read_text())
    if manifest.get('version') != 2 or manifest.get('binary_sha256') != digest(binary):
        raise ValueError('shader bundle must be prepared with the packaged binary')
    files = manifest['files']
    if not files:
        raise ValueError('empty shader bundle')
    for name, expected in files.items():
        if not PACKED.fullmatch(name) or digest(source / name) != expected:
            raise ValueError(f'invalid shader bundle entry: {name}')
    output = Path(output)
    output.mkdir()
    for name in [*files, 'manifest.json']:
        shutil.copy2(source / name, output / name)
    package_pipeline_seeds(binary, source, output)


# Native entries never enter the portable catalogue. The renderer selects one
# snapshot by its own exact native cache key before opening its contents.
NATIVE = re.compile(r'([0-9a-f]{64}(?:\.queued-path)?)\.pipeline-v3\.vorkseed')


def validate_seed(stream, name, binary_sha256, *, require_keys=False):
    """Read the checked inventory and every entry from the same open file."""
    from blake3 import blake3

    match = NATIVE.fullmatch(name)
    if not match:
        raise ValueError(f'invalid pipeline seed name: {name}')
    blob = name.removesuffix('.vorkseed') + '.entry'
    ledger = match[1] + '.pipeline-keys-v3.entry'
    digest = stream.read(32)
    length = stream.read(4)
    size = int.from_bytes(length, 'little')
    if len(length) != 4 or not 0 < size <= 1024 * 1024:
        raise ValueError('invalid pipeline seed manifest size')
    header_bytes = stream.read(size)
    header = json.loads(header_bytes)
    if header.get('version') != 2 or header.get('binary_sha256') != binary_sha256:
        raise ValueError('pipeline seed must be prepared with the packaged binary')
    inventory = header['entries']
    names = [item[0] for item in inventory]
    if (len(names) < 2 or len(set(names)) != len(names) or names[-2:] != [ledger, blob]
            or any(not ENTRY.fullmatch(n) for n in names[:-2])):
        raise ValueError(f'pipeline seed name and inventory disagree: {name}')
    outer = hashlib.sha256(length + header_bytes)
    for entry, count in inventory:
        if type(count) is not int or count <= 32:
            raise ValueError(f'invalid pipeline seed entry size: {entry}')
        # Bound reads by the actual file, including for a damaged size field.
        checked = blake3(cache_entry_prefix(entry))
        envelope = stream.read(32)
        outer.update(envelope)
        remaining = count - 32
        if entry == ledger:
            if remaining < 32 or remaining % 32:
                raise ValueError(f'invalid pipeline key ledger: {entry}')
            if require_keys and remaining == 32:
                raise ValueError(f'empty pipeline key ledger: {entry}')
            binding = stream.read(32)
            outer.update(binding)
            checked.update(binding)
            remaining -= 32
        if entry == blob and binding != envelope:
            raise ValueError('ledger belongs to a different driver blob')
        while remaining:
            chunk = stream.read(min(remaining, 1024 * 1024))
            if not chunk:
                raise ValueError(f'truncated pipeline seed entry: {entry}')
            checked.update(chunk)
            outer.update(chunk)
            remaining -= len(chunk)
        if checked.digest() != envelope:
            raise ValueError(f'damaged pipeline seed entry: {entry}')
    if stream.read(1) or outer.digest() != digest:
        raise ValueError(f'damaged pipeline seed: {name}')


def require_seed_pairs(names):
    general = {name.removesuffix('.pipeline-v3.vorkseed') for name in names if '.queued-path.' not in name}
    queued = {name.removesuffix('.queued-path.pipeline-v3.vorkseed') for name in names if '.queued-path.' in name}
    for missing, family in ((general - queued, 'queued-path'), (queued - general, 'general')):
        if missing:
            raise ValueError(f'Linux pipeline seed missing {family} for identity {", ".join(sorted(missing))}')


def write_pipeline_seeds(binary, cache, directory, *, include_portable=True, require_pair=False):
    path_blobs = sorted(cache.glob('*.queued-path.pipeline-v3.entry'))
    if len(path_blobs) > 1:
        raise ValueError('expected at most one queued-path native cache from the GPU workload')
    general_blobs = sorted(set(cache.glob('*.pipeline-v3.entry')) - set(path_blobs))
    if len(general_blobs) != 1:
        raise ValueError(f'expected one general native cache from the GPU workload, found {len(general_blobs)}')
    general_blob, = general_blobs
    if require_pair:
        require_seed_pairs([blob.with_suffix('.vorkseed').name for blob in [general_blob, *path_blobs]])
    portable = sorted(p for p in cache.glob('*.entry') if ENTRY.fullmatch(p.name)) if include_portable else []
    binary_sha256 = digest(binary)
    seeds = [_write_pipeline_seed(binary_sha256, general_blob, directory, portable, require_pair)]
    # The general seed already carries portable artifacts. The queued Vulkan
    # path seed carries only its own native blob and ledger.
    seeds.extend(_write_pipeline_seed(binary_sha256, blob, directory, [], require_pair) for blob in path_blobs)
    return seeds


def _write_pipeline_seed(binary_sha256, blob, directory, portable, require_keys):
    ledger = blob.with_name(blob.name.replace('.pipeline-v3.', '.pipeline-keys-v3.'))
    entries = [*portable, ledger, blob]
    manifest = json.dumps({
        'version': 2, 'binary_sha256': binary_sha256,
        'entries': [(p.name, p.stat().st_size) for p in entries],
    }, separators=(',', ':')).encode()
    directory.mkdir(parents=True, exist_ok=True)
    target = directory / blob.with_suffix('.vorkseed').name
    with tempfile.NamedTemporaryFile(dir=directory, delete=False) as stream:
        temporary = Path(stream.name)
    try:
        with temporary.open('w+b') as stream:
            stream.write(bytes(32))
            stream.write(len(manifest).to_bytes(4, 'little'))
            stream.write(manifest)
            for entry in entries:
                with entry.open('rb') as source:
                    shutil.copyfileobj(source, stream)
            stream.seek(32)
            checksum = hashlib.file_digest(stream, 'sha256').digest()
            stream.seek(0)
            stream.write(checksum)
            stream.seek(0)
            validate_seed(stream, target.name, binary_sha256, require_keys=require_keys)
        temporary.chmod(0o644)
        temporary.replace(target)
        return target
    finally:
        temporary.unlink(missing_ok=True)


def package_pipeline_seeds(binary, source, output):
    directory = source / 'pipeline-seeds'
    seeds = sorted(directory.glob('*.vorkseed'))
    if seeds:
        binary_hash = digest(binary)
        target = output / 'pipeline-seeds'
        target.mkdir()
        for artifact in seeds:
            path = target / artifact.name
            shutil.copyfile(artifact, path)
            with path.open('rb') as staged:
                validate_seed(staged, artifact.name, binary_hash)
            path.chmod(0o644)


def verify_archive_seeds(archive, expected):
    """Check final tar members, regular-file type, inventory and content."""
    prefix = 'shaders/pipeline-seeds/'
    seen = set()
    with tarfile.open(archive, 'r|*') as package:
        for member in package:
            if not member.name.startswith(prefix):
                continue
            name = member.name[len(prefix):]
            if (not member.isfile() or name not in expected or name in seen
                    or hashlib.file_digest(package.extractfile(member), 'sha256').hexdigest() != expected[name]):
                raise ValueError(f'invalid pipeline seed member in {archive.name}: {member.name}')
            seen.add(name)
    if seen != expected.keys() or not seen:
        raise ValueError(f'missing expected pipeline seed in {archive.name}')


def dist_native_inventory(package, *, require_pairs=False):
    """Return digests of verified seeds bound to the one packaged executable."""
    prefix = 'shaders/pipeline-seeds/'
    members = package.getmembers()
    seeds = [m for m in members if m.name.startswith(prefix)]
    binaries = [m for m in members if posixpath.normpath(m.name).lstrip('/') == 'vork']
    if len(binaries) != 1 or binaries[0].name != 'vork' or not binaries[0].isfile():
        raise ValueError('expected one regular vork executable in dist archive')
    with package.extractfile(binaries[0]) as binary:
        binary_hash = hashlib.file_digest(binary, 'sha256').hexdigest()
    if require_pairs:
        require_seed_pairs([m.name[len(prefix):] for m in seeds])
    inventory = {}
    for member in seeds:
        name = member.name[len(prefix):]
        if not member.isfile() or name in inventory:
            raise ValueError(f'invalid or duplicate seed member {member.name}')
        with package.extractfile(member) as src:
            validate_seed(src, name, binary_hash, require_keys=require_pairs)
            src.seek(0)
            inventory[name] = hashlib.file_digest(src, 'sha256').hexdigest()
    return binary_hash, inventory


# Kept with the operator bundle as evidence, outside the published assets.
NOTARISED_DIST = 'notarised-dist.tar.gz'


def check_notary_receipt(receipt, archive):
    result = json.loads(receipt.read_text())
    with archive.open('rb') as stream:
        expected = hashlib.file_digest(stream, 'sha256').hexdigest()
    if (not isinstance(result, dict) or result.get('status') != 'Accepted'
            or not result.get('submission_id') or result.get('archive_sha256') != expected):
        raise ValueError('expected an Accepted receipt for the original dist gzip')
    return expected


def seed_member(name, size):
    member = tarfile.TarInfo('shaders/pipeline-seeds/' + name)
    member.size = size
    return member


def check_tar_padding(stream, minimum):
    """The append may replace only the original tar end marker and zero padding."""
    size = 0
    while chunk := stream.read(1024 * 1024):
        if chunk.strip(b'\0'):
            raise ValueError('unexpected data after the last tar member')
        size += len(chunk)
    if size < minimum or stream.tell() % tarfile.BLOCKSIZE:
        raise ValueError('incomplete tar end marker')


def notarised_inventory(receipt, original, final):
    """Verify the Accepted original and the exact bytes before and after its one addition."""
    original_hash = check_notary_receipt(receipt, original)
    with tarfile.open(final, 'r:gz') as package:
        binary_hash, inventory = dist_native_inventory(package)
        if not inventory:
            with final.open('rb') as stream:
                if hashlib.file_digest(stream, 'sha256').hexdigest() != original_hash:
                    raise ValueError('seedless Mac archive differs from the notarised original')
            return binary_hash, inventory
        member = package.getmembers()[-1]
        if len(inventory) != 1 or member.name != 'shaders/pipeline-seeds/' + next(iter(inventory)):
            raise ValueError('expected exactly one appended seed')
        # Compare even the raw tar headers, including modes, link targets and PAX
        # metadata. The only allowed addition is the regular data member we emit.
        candidate = package.fileobj
        candidate.seek(0)
        with gzip.open(original, 'rb') as signed:
            remaining = member.offset
            while remaining:
                length = min(remaining, 1024 * 1024)
                block = signed.read(length)
                if len(block) != length or candidate.read(length) != block:
                    raise ValueError('original notarised tar members changed')
                remaining -= length
            check_tar_padding(signed, 2 * tarfile.BLOCKSIZE)
        header = seed_member(next(iter(inventory)), member.size).tobuf()
        if candidate.read(len(header)) != header or candidate.tell() != member.offset_data:
            raise ValueError('unexpected metadata on the appended seed')
        candidate.seek(member.size, os.SEEK_CUR)
        check_tar_padding(candidate, 2 * tarfile.BLOCKSIZE)
    return binary_hash, inventory


def append_dist_seeds(raw, donors, *, require_pairs=False):
    """Append the regular seed members to the dist workflow's original tar stream."""
    with tarfile.open(raw, 'a:') as tar:
        if any(m.name == 'shaders/pipeline-seeds' or m.name.startswith('shaders/pipeline-seeds/')
               for m in tar.getmembers()):
            raise ValueError('dist input already contains a native seed directory')
        for donor in donors:
            with donor.open('rb') as src:
                tar.addfile(seed_member(donor.name, os.fstat(src.fileno()).st_size), src)
    # Validate the bytes sealed into this private tar even if the supplied
    # sidecar was replaced or edited while the operator was staging it.
    with tarfile.open(raw, 'r:') as tar:
        _, inventory = dist_native_inventory(tar, require_pairs=require_pairs)
        return inventory


def seal_dist_gzip(archive, donors, raw, gz):
    """Reconstruct the final gzip from the hosted archive and verified donor seeds."""
    with gzip.open(archive, 'rb') as src, raw.open('wb') as dst:
        shutil.copyfileobj(src, dst, 1024 * 1024)
    expected = append_dist_seeds(raw, donors, require_pairs=archive.name.endswith('-linux-x64.tar.gz'))
    with raw.open('rb') as src, gz.open('wb') as dst:
        with gzip.GzipFile(filename='', fileobj=dst, mode='wb', compresslevel=9, mtime=0) as compressed:
            shutil.copyfileobj(src, compressed, 1024 * 1024)
    return expected


def seal_dist_archive(archive, seeds, output):
    """Append a validated operator donor to the hosted tar, preserving its members.
    Fixed seed metadata and gzip header allow prepare to reproduce the tested bytes.
    """
    donors = sorted(seeds.iterdir())
    if any(p.is_symlink() or not p.is_file() or not NATIVE.fullmatch(p.name) for p in donors):
        raise ValueError(f'invalid release seed under {seeds}')
    general = [p for p in donors if '.queued-path.' not in p.name]
    if not general:
        raise ValueError(f'expected at least one general seed under {seeds}')
    if archive.name.endswith('-linux-x64.tar.gz'):
        require_seed_pairs([donor.name for donor in donors])
    if archive.name.endswith('-darwin-arm64.tar.gz') and len(donors) != 1:
        raise ValueError(f'expected exactly one Mac seed under {seeds}')
    with tempfile.TemporaryDirectory(dir=output) as tmp:
        stage = Path(tmp)
        raw = stage / 'dist.tar'
        gz = stage / archive.name
        xz = gz.with_suffix('.xz')
        expected = seal_dist_gzip(archive, donors, raw, gz)
        with raw.open('rb') as src, lzma.open(xz, 'wb', preset=9) as dst:
            shutil.copyfileobj(src, dst, 1024 * 1024)
        for path in (gz, xz):
            verify_archive_seeds(path, expected)
        for path in (gz, xz):
            path.replace(output / path.name)
