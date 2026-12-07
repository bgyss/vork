#!/usr/bin/env python3
"""Run Cargo with stable private mounts and checkout-owned freshness records."""
import hashlib
import fcntl
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys


COMPILE_COMMANDS = {'build', 'b', 'check', 'c', 'test', 't', 'run', 'r', 'bench',
                    'clippy', 'rustc', 'rustdoc', 'doc', 'd', 'fix'}


def target_for_checkout(target, source):
    # Cargo's timestamp checks cannot distinguish older checkouts mounted at the
    # same source path. Never share its target/fingerprint state between them.
    key = hashlib.sha256(os.fsencode(source.resolve())).hexdigest()
    return target.resolve() / 'checkouts' / key


def claim_target(target, source):
    """Fail closed when a legacy target's source ownership cannot be proved."""
    target = target.resolve()
    target.mkdir(parents=True, exist_ok=True)
    owner = target / '.vork-source.json'
    with (target / '.vork-source.lock').open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        expected = {'format': 1, 'source': str(source.resolve())}
        if owner.exists():
            if json.loads(owner.read_text()) != expected:
                raise RuntimeError('target belongs to another checkout; set CARGO_TARGET_DIR to a fresh directory')
        else:
            if any(p.name != '.vork-source.lock' for p in target.iterdir()):
                raise RuntimeError('target ownership is unknown; set CARGO_TARGET_DIR to a fresh directory')
            temporary = target / '.vork-source.tmp'
            temporary.write_text(json.dumps(expected) + '\n')
            temporary.replace(owner)


def prune_incremental(target):
    """Drop disposable Rust compiler state while the checkout lease is exclusive."""
    # Mountinfo uses physical paths. Skip aliased targets so the mount checks
    # and the subsequent removals always use the same spelling.
    if target != target.resolve():
        return
    mounts = []
    # Linux separates fields with literal spaces. A bind root can contain tabs
    # other than the horizontal tab escaped by the kernel.
    mountinfo = Path('/proc/self/mountinfo').read_bytes()
    for line in mountinfo.split(b'\n'):
        if not line:
            continue
        encoded = line.split(b' ')[4]
        name = re.sub(rb'\\([0-7]{3})', lambda m: bytes([int(m[1], 8)]), encoded)
        mount = Path(os.fsdecode(name))
        if mount.is_relative_to(target):
            mounts.append(mount)
    def outside_mount(path):
        return not any(path.is_relative_to(mount) for mount in mounts)

    def local_directory(path):
        return outside_mount(path) and not path.is_symlink() and path.is_dir()

    def prune_profile(profile):
        if not local_directory(profile / '.fingerprint'):
            return False
        incremental = profile / 'incremental'
        cargo_lock = profile / '.cargo-lock'
        if (any(mount.is_relative_to(incremental) for mount in mounts)
                or not local_directory(incremental) or not outside_mount(cargo_lock)):
            return True
        try:
            lock = os.open(cargo_lock, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        except OSError:
            return True
        try:
            if not stat.S_ISREG(os.fstat(lock).st_mode):
                return True
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except OSError:
                return True
            # Direct Cargo users may hold only this lock.
            shutil.rmtree(incremental)
        finally:
            os.close(lock)
        return True

    for cargo_target in (target, target / '.vork-check'):
        if not local_directory(cargo_target):
            continue
        for directory in cargo_target.iterdir():
            if directory.name == '.vork-check' or not local_directory(directory):
                continue
            if not prune_profile(directory):
                # Cargo places cross-target profiles one directory deeper.
                for profile in directory.iterdir():
                    if local_directory(profile):
                        prune_profile(profile)


def main():
    real = str(Path.home() / '.cargo/bin/cargo')
    args = sys.argv[1:]
    compiles = any(arg in COMPILE_COMMANDS for arg in args)
    if compiles:
        jobs = os.environ.get('CARGO_BUILD_JOBS', '')
        if not (jobs.isascii() and jobs.isdecimal() and len(jobs) <= 2 and 1 <= int(jobs) <= 60):
            os.environ['CARGO_BUILD_JOBS'] = '60'
    if not os.environ.get('CARGO_TARGET_DIR'):
        os.execv(real, [real, *args])
    result = subprocess.run(['git', 'rev-parse', '--show-toplevel'], capture_output=True, text=True)
    if result.returncode:
        os.execv(real, [real, *args])
    source = Path(result.stdout.strip()).resolve()
    if not (source / 'Cargo.toml').is_file():
        os.execv(real, [real, *args])
    target = target_for_checkout(Path(os.environ['CARGO_TARGET_DIR']), source)
    target.parent.mkdir(parents=True, exist_ok=True)
    # Retirement takes this same lock exclusively before renaming the target.
    # Keep its inode outside the tree and pass the shared lease through exec.
    lease = os.open(target.with_name('.in-use-' + target.name),
                    os.O_RDONLY | os.O_CREAT | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
    try:
        if not stat.S_ISREG(os.fstat(lease).st_mode):
            raise RuntimeError('invalid target lease file')
        if compiles and os.environ.get('CARGO_INCREMENTAL') == '0':
            try:
                fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                pass
            else:
                claim_target(target, source)
                try:
                    prune_incremental(target)
                except OSError as error:
                    print(f'cargo-build-root: skipped incremental cleanup for {target}: {error}',
                          file=sys.stderr)
        fcntl.flock(lease, fcntl.LOCK_SH)
        # Recheck ownership after taking the build lease. An intervening
        # retirement can detach the old tree while flock changes mode.
        claim_target(target, source)
        os.set_inheritable(lease, True)
        launch(real, args, compiles, source, target, lease)
    finally:
        os.close(lease)


def launch(real, args, compiles, source, target, lease):
    if not compiles:
        os.environ['CARGO_TARGET_DIR'] = str(target)
        os.execv(real, [real, *args])
    root = Path.home() / '.cache/vork-build-root'
    (root / 'source').mkdir(parents=True, exist_ok=True)
    (root / 'target').mkdir(exist_ok=True)
    # Keep the check's Cargo locks separate while sharing the checkout's lease
    # and the compiler-visible target path.
    if args and args[0] in {'check', 'c'}:
        target /= '.vork-check'
        target.mkdir(exist_ok=True)
        if target.is_symlink():
            raise RuntimeError('test check target must be a directory in the checkout target')
    env = os.environ.copy()
    env.update(CARGO_TARGET_DIR=str(root / 'target'), SCCACHE_CLIENT_SIDE='1')
    if 'SCCACHE_LOG' in env or env.get('SCCACHE_ERROR_LOG'):
        sys.exit('cargo-build-root: unset SCCACHE_LOG and SCCACHE_ERROR_LOG before using private mounts')
    command = ['bwrap', '--die-with-parent', '--sync-fd', str(lease),
               '--bind', '/', '/', '--dev-bind', '/dev', '/dev',
               '--bind', str(source), str(root / 'source'), '--bind', str(target), str(root / 'target'),
               '--chdir', str(root / 'source' / Path.cwd().resolve().relative_to(source)), real, *args]
    os.execvpe(command[0], command, env)


if __name__ == '__main__':
    try:
        main()
    except (OSError, ValueError, RuntimeError) as error:
        sys.exit('cargo-build-root: ' + str(error))
