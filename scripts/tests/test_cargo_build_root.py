"""Regression: an older checkout must not inherit another checkout's freshness."""
from contextlib import redirect_stderr
import fcntl
import importlib.util
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / 'cargo-build-root.py'
spec = importlib.util.spec_from_file_location('cargo_build_root', SCRIPT)
b = importlib.util.module_from_spec(spec)
spec.loader.exec_module(b)


class CheckoutTests(unittest.TestCase):
    def test_compilation_caps_cargo_jobs_without_a_private_target(self):
        for requested, expected in ((None, '60'), ('180', '60'), ('12', '12')):
            with self.subTest(requested=requested), patch.dict(os.environ, clear=True), \
                    patch.object(sys, 'argv', [str(SCRIPT), 'test', '--no-run']), \
                    patch.object(b.os, 'execv', side_effect=SystemExit) as execv:
                if requested is not None:
                    os.environ['CARGO_BUILD_JOBS'] = requested
                with self.assertRaises(SystemExit):
                    b.main()
                self.assertEqual(os.environ['CARGO_BUILD_JOBS'], expected)
                execv.assert_called_once()

    def test_unowned_populated_target_and_other_checkout_are_refused(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            old = root / 'old'; old.mkdir(); (old / 'release').mkdir()
            with self.assertRaisesRegex(RuntimeError, 'ownership is unknown'):
                b.claim_target(old, root / 'a')
            fresh = root / 'fresh'
            b.claim_target(fresh, root / 'a')
            b.claim_target(fresh, root / 'a')
            with self.assertRaisesRegex(RuntimeError, 'another checkout'):
                b.claim_target(fresh, root / 'b')
            self.assertTrue((old / 'release').is_dir())

    def test_checkout_target_identity(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            a = root / 'a'; a.mkdir()
            alias = root / 'alias'; alias.symlink_to(a)
            self.assertEqual(b.target_for_checkout(root, a), b.target_for_checkout(root, alias))
            self.assertNotEqual(b.target_for_checkout(root, a), b.target_for_checkout(root, root / 'b'))

    @unittest.skipUnless(shutil.which('bwrap') and (Path.home() / '.cargo/bin/cargo').exists(), 'requires Linux bwrap and Cargo')
    def test_nonincremental_start_reclaims_idle_compiler_state(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = root / 'repo'
            (source / 'src').mkdir(parents=True)
            (source / 'Cargo.toml').write_text('[package]\nname="cache_probe"\nversion="0.1.0"\nedition="2021"\n')
            (source / 'src/lib.rs').write_text('#[test] fn passes() { assert_eq!(2 + 2, 4); }\n')
            subprocess.run(['git', 'init', '-q', source], check=True)
            env = os.environ.copy()
            env.update(CARGO_TARGET_DIR=str(root / 'target'), RUSTC_WRAPPER='', CARGO_INCREMENTAL='0')
            env.pop('SCCACHE_LOG', None)
            env.pop('SCCACHE_ERROR_LOG', None)
            target = b.target_for_checkout(root / 'target', source)
            b.claim_target(target, source)
            profiles = (target / 'debug', target / '.vork-check/x86_64-unknown-linux-gnu/debug')
            for profile in profiles:
                (profile / '.fingerprint').mkdir(parents=True)
                (profile / '.cargo-lock').touch()
                (profile / 'incremental').mkdir()
                (profile / 'incremental/stale').write_text('old compiler state')
            command = [str(SCRIPT), 'test', '--offline']
            with target.with_name('.in-use-' + target.name).open('a') as lease:
                fcntl.flock(lease, fcntl.LOCK_SH)
                subprocess.run(command, cwd=source, env=env, check=True, capture_output=True)
                for profile in profiles:
                    self.assertTrue((profile / 'incremental/stale').exists())
            # A direct Cargo build has no checkout lease for the wrapper to see.
            with (profiles[1] / '.cargo-lock').open('r') as cargo_lock:
                fcntl.flock(cargo_lock, fcntl.LOCK_EX)
                subprocess.run(command, cwd=source, env=env, check=True, capture_output=True)
                self.assertTrue((profiles[1] / 'incremental/stale').exists())
                self.assertFalse((profiles[0] / 'incremental/stale').exists())
            result = subprocess.run(command, cwd=source, env=env, check=True, capture_output=True, text=True)
            self.assertIn('1 passed', result.stdout)
            for profile in profiles:
                self.assertFalse((profile / 'incremental/stale').exists())

    def test_check_reaches_cargo_when_incremental_cleanup_is_denied(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = root / 'repo'
            source.mkdir()
            (source / 'Cargo.toml').touch()
            target = b.target_for_checkout(root / 'target', source)
            b.claim_target(target, source)
            profile = target / 'release'
            (profile / '.fingerprint').mkdir(parents=True)
            (profile / '.cargo-lock').touch()
            incremental = profile / 'incremental'
            incremental.mkdir()
            (incremental / 'stale').write_text('old compiler state')

            stderr = io.StringIO()
            with patch.dict(os.environ, CARGO_TARGET_DIR=str(root / 'target'),
                            CARGO_INCREMENTAL='0', clear=True), \
                    patch.object(sys, 'argv', [str(SCRIPT), 'check', '--tests']), \
                    patch.object(Path, 'home', return_value=root), \
                    patch.object(Path, 'cwd', return_value=source), \
                    patch.object(b.subprocess, 'run', return_value=subprocess.CompletedProcess(
                        [], 0, stdout=str(source) + '\n')), \
                    patch.object(b.shutil, 'rmtree', side_effect=PermissionError('read-only session')) as remove, \
                    patch.object(b.os, 'execvpe') as execvpe, redirect_stderr(stderr):
                b.main()

            remove.assert_called_once_with(incremental)
            self.assertIn('skipped incremental cleanup', stderr.getvalue())
            self.assertIn('read-only session', stderr.getvalue())
            execvpe.assert_called_once()
            executable, command, _ = execvpe.call_args.args
            self.assertEqual(executable, 'bwrap')
            self.assertEqual(command[-3:], [str(root / '.cargo/bin/cargo'), 'check', '--tests'])
            self.assertIn(str(target / '.vork-check'), command)
            self.assertTrue((incremental / 'stale').exists())

    def test_pruning_skips_mounts_before_probing_and_does_not_list_native_profiles(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / 'physical' / 'checkout'
            native = target / 'release'
            cross = target / '.vork-check/x86_64-unknown-linux-gnu/debug'
            held = target / 'x86_64-unknown-linux-gnu/release'
            mounted = (target / 'foreign mount', native / 'extra', held / 'incremental/live')
            for profile in (native, cross, held):
                (profile / '.fingerprint').mkdir(parents=True)
                (profile / '.cargo-lock').touch()
                (profile / 'incremental').mkdir()
            mountinfo = b''.join(
                b'1 0 0:1 ' + source + b' ' + os.fsencode(path).replace(b' ', rb'\040')
                + b' rw - ext4 /dev/root rw\n'
                for path, source in zip(mounted, (b'/', b'/', b'/bind\vsource'))
            )
            is_dir, is_symlink, iterdir = Path.is_dir, Path.is_symlink, Path.iterdir

            def inspect(path, operation):
                self.assertFalse(any(path.is_relative_to(mount) for mount in mounted), path)
                return operation(path)

            def list_directory(path):
                self.assertNotEqual(path, native)
                return inspect(path, iterdir)

            # Keep an entry for the direct mount in the target listing.
            mounted[0].mkdir()
            checkouts = root / 'checkouts'
            checkouts.symlink_to(target.parent, target_is_directory=True)
            witness = mounted[2] / 'witness'
            witness.parent.mkdir()
            witness.write_bytes(b'mounted data')
            with patch.object(Path, 'read_bytes', return_value=mountinfo), \
                    patch.object(Path, 'is_dir', lambda path: inspect(path, is_dir)), \
                    patch.object(Path, 'is_symlink', lambda path: inspect(path, is_symlink)), \
                    patch.object(Path, 'iterdir', list_directory):
                b.prune_incremental(checkouts / target.name)
                self.assertTrue((native / 'incremental').exists())
                self.assertEqual(witness.read_text(), 'mounted data')
                b.prune_incremental(target)
            self.assertFalse((native / 'incremental').exists())
            self.assertFalse((cross / 'incremental').exists())
            self.assertEqual(witness.read_bytes(), b'mounted data')

    def test_pruning_accepts_an_empty_mount_table(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / 'checkout'
            profile = target / 'release'
            (profile / '.fingerprint').mkdir(parents=True)
            (profile / '.cargo-lock').touch()
            incremental = profile / 'incremental'
            incremental.mkdir()
            with patch.object(Path, 'read_bytes', return_value=b''):
                b.prune_incremental(target)
            self.assertFalse(incremental.exists())

    def test_release_and_check_share_a_checkout_lease_but_use_different_cargo_targets(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict(os.environ, clear=True), \
                patch.object(b.os, 'execvpe') as execvpe:
            root = Path(tmp)
            source = root / 'source'
            target = root / 'checkout-target'
            target.mkdir()
            for args in (['build', '--release'], ['check', '--tests']):
                with patch.object(Path, 'home', return_value=root), \
                        patch.object(Path, 'cwd', return_value=source):
                    b.launch('cargo', args, True, source, target, 7)
            release, check = [call.args for call in execvpe.call_args_list]
            self.assertEqual(release[1][2:4], ['--sync-fd', '7'])
            self.assertEqual(check[1][2:4], release[1][2:4])
            self.assertEqual(check[2]['CARGO_TARGET_DIR'], release[2]['CARGO_TARGET_DIR'])
            self.assertIn(['--bind', str(target), release[2]['CARGO_TARGET_DIR']],
                          [release[1][i:i + 3] for i in range(len(release[1]))])
            self.assertIn(['--bind', str(target / '.vork-check'), check[2]['CARGO_TARGET_DIR']],
                          [check[1][i:i + 3] for i in range(len(check[1]))])

    @unittest.skipUnless(shutil.which('bwrap') and (Path.home() / '.cargo/bin/cargo').exists(), 'requires Linux bwrap and Cargo')
    def test_older_checkouts_build_their_own_source(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            # Both trees predate the first build: mtimes alone cannot distinguish them.
            for name, value in [('a', 111), ('b', 222)]:
                source = root / name; (source / 'src').mkdir(parents=True)
                (source / 'Cargo.toml').write_text('[package]\nname="freshness_probe"\nversion="0.1.0"\nedition="2021"\n')
                (source / 'src/main.rs').write_text('fn main(){println!("' + str(value) + '");}\n')
                subprocess.run(['git', 'init', '-q', str(source)], check=True)
            env = os.environ.copy()
            env.update(CARGO_TARGET_DIR=str(root / 'target'), RUSTC_WRAPPER='', CARGO_INCREMENTAL='0')
            env.pop('SCCACHE_LOG', None); env.pop('SCCACHE_ERROR_LOG', None)
            for name, expected in [('a', '111'), ('b', '222'), ('a', '111')]:
                subprocess.run([str(SCRIPT), 'build', '--release', '--offline'], cwd=root / name, env=env,
                               check=True, capture_output=True)
                binary = b.target_for_checkout(root / 'target', root / name) / 'release/freshness_probe'
                self.assertEqual(subprocess.check_output([str(binary)], text=True).strip(), expected)


if __name__ == '__main__':
    unittest.main()
