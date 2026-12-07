import hashlib
import os
from pathlib import Path
import platform
import subprocess
import tarfile
import tempfile
import unittest


@unittest.skipUnless((platform.system(), platform.machine()) == ('Linux', 'x86_64'), 'Linux archive')
class Mirror(unittest.TestCase):
    def test_usd_only_can_qualify_when_take_export_fails(self):
        with tempfile.TemporaryDirectory() as temp:
            mirror = Path(temp)
            runtime = mirror / 'vork-test-linux-x64.tar.gz'
            binary = mirror / 'vork'
            binary.write_text("""#!/bin/sh
case "$1 $2" in
  '--version ') echo 'vork test';;
  'setup --usd')
      reader="$(dirname "$(readlink -f "$0")")/usd/test"
      mkdir -p "$reader"
      if [ "${EMPTY_USD_TEST_READER:-}" != 1 ]; then touch "$reader/fixture-reader"; fi;;
  'check '*) test -f "$(dirname "$(readlink -f "$0")")/usd/test/fixture-reader";;
  'take export') echo 'take smoke fixture failed' >&2; exit 45;;
  *) exit 1;;
esac
""")
            binary.chmod(0o755)
            with tarfile.open(runtime, 'w:gz') as archive:
                archive.add(binary, arcname='vork')
            (mirror / 'vork-usd-test-linux-x64.tar.gz').touch()
            (mirror / 'install.ps1').touch()
            (mirror / 'install.sh').write_bytes(Path(__file__).resolve().parents[1].joinpath('install.sh').read_bytes())
            digest = hashlib.sha256(runtime.read_bytes()).hexdigest()
            reader = mirror / 'vork-usd-test-linux-x64.tar.gz'
            reader_digest = hashlib.sha256(reader.read_bytes()).hexdigest()
            (mirror / 'SHA256SUMS').write_text(f'{digest}  {runtime.name}\n'
                                              f'{reader_digest} *{reader.name}\n')
            args = [Path(__file__).with_name('check-release'), runtime, '--usd-mirror', mirror,
                    '--skip-setup', '--skip-render']
            usd = subprocess.run([*args, '--usd-only'], capture_output=True, text=True)
            self.assertEqual(usd.returncode, 0, usd.stdout + usd.stderr)
            self.assertIn('Checking installed USD reader', usd.stdout)
            self.assertNotIn('take smoke fixture failed', usd.stderr)
            empty_reader = subprocess.run([*args, '--usd-only'],
                                          env=dict(os.environ, EMPTY_USD_TEST_READER='1'),
                                          capture_output=True, text=True)
            self.assertNotEqual(empty_reader.returncode, 0, empty_reader.stdout)
            self.assertIn('composed.json', empty_reader.stderr)
            full = subprocess.run(args, capture_output=True, text=True)
            self.assertNotEqual(full.returncode, 0)
            self.assertIn('take smoke fixture failed', full.stderr)

    def test_standalone_usd_accepts_binary_checksums_and_refuses_duplicates(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            runtime = root / 'vork-test-linux-x64.tar.gz'
            component = root / 'usd/vork-usd-test-linux-x64.tar.gz'
            component.parent.mkdir()
            component.write_bytes(b'test reader payload')
            binary = root / 'vork'
            binary.write_text("""#!/bin/sh
case "$1 $2" in
  '--version ') echo 'vork test';;
  'setup --usd')
      reader="$(dirname "$(readlink -f "$0")")/usd/test"
      mkdir -p "$reader"
      if [ "${EMPTY_USD_TEST_READER:-}" != 1 ]; then touch "$reader/fixture-reader"; fi;;
  'check '*) test -f "$(dirname "$(readlink -f "$0")")/usd/test/fixture-reader";;
  *) exit 1;;
esac
""")
            binary.chmod(0o755)
            with tarfile.open(runtime, 'w:gz') as archive:
                archive.add(binary, arcname='vork')
            digest = hashlib.sha256(component.read_bytes()).hexdigest()
            manifest = component.with_name('SHA256SUMS')
            row = f'{digest} *{component.name}\n'
            manifest.write_text(row)
            args = [Path(__file__).with_name('check-release'), runtime,
                    '--usd-only', '--skip-setup', '--skip-render']
            result = subprocess.run(args, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            manifest.write_text(row + f'{digest}  {component.name}\n')
            result = subprocess.run(args, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(f'expected one matching SHA256SUMS entry for {component.name}', result.stderr)

    def test_default_package_setup_does_not_inherit_skip_flag(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            runtime = root / 'vork-test-linux-x64.tar.gz'
            binary = root / 'vork'
            binary.write_text('#!/bin/sh\ncase "$1" in setup) echo ran-setup; exit 47;; esac\n')
            binary.chmod(0o755)
            with tarfile.open(runtime, 'w:gz') as archive:
                archive.add(binary, arcname='vork')
            args = [Path(__file__).with_name('check-release'), runtime, '--skip-render']
            env = dict(os.environ, VORK_SKIP_SETUP='1')
            result = subprocess.run(args, env=env, capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('ran-setup', result.stdout)
            explicit = subprocess.run([*args, '--skip-setup'], env=env, capture_output=True, text=True)
            self.assertNotIn('ran-setup', explicit.stdout)

    def test_selected_gzip(self):
        with tempfile.TemporaryDirectory() as temp:
            mirror = Path(temp)
            runtime = mirror / 'vork-test-linux-x64.tar.gz'
            runtime.write_bytes(b'one')
            runtime.with_suffix('.xz').write_bytes(b'alternative')
            (mirror / 'vork-usd-test-linux-x64.tar.gz').touch()
            (mirror / 'install.ps1').touch()
            (mirror / 'install.sh').write_bytes(Path(__file__).resolve().parents[1].joinpath('install.sh').read_bytes())
            args = [Path(__file__).with_name('check-release'), runtime, '--usd-mirror', mirror]
            digest = hashlib.sha256(runtime.read_bytes()).hexdigest()
            reader = mirror / 'vork-usd-test-linux-x64.tar.gz'
            reader_digest = hashlib.sha256(reader.read_bytes()).hexdigest()
            (mirror / 'SHA256SUMS').write_text(f'{digest}  {runtime.name}\n'
                                              f'{digest}  {runtime.with_suffix(".xz").name}\n'
                                              f'{reader_digest} *{reader.name}\n')
            result = subprocess.run(args, capture_output=True, text=True)
            self.assertIn('Using bundled archive:', result.stdout)
            self.assertIn(f'{runtime.name}: OK', result.stdout)
            self.assertNotEqual(result.returncode, 0)  # Correct digest, intentionally invalid gzip.
            runtime.write_bytes(b'two')
            result = subprocess.run(args, capture_output=True, text=True)
            self.assertIn(f'expected one matching SHA256SUMS entry for {runtime.name}', result.stderr)


if __name__ == '__main__':
    unittest.main()
