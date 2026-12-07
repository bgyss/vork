"""Release identities must agree across Cargo, SDKs, installers and tags."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent


class VersionTests(unittest.TestCase):
    def test_packaging_rejects_a_binary_with_the_wrong_identity(self):
        with tempfile.TemporaryDirectory() as tmp:
            result = subprocess.run([sys.executable, str(ROOT / 'scripts/package-release'),
                                     '--binary', sys.executable, '--platform', 'linux-x64',
                                     '--output', tmp, '--slang-toolchain', tmp, '--oidn-toolchain', tmp, '--take-io', tmp],
                                    capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn('does not match Cargo version', result.stderr)

    def test_release_channels_and_tag_drift(self):
        for version, python in [('1.2.3', '1.2.3'), ('0.8.0-dev', '0.8.0.dev0'), ('0.1.0-beta.7', '0.1.0b7'),
                                ('0.1.0-alpha.2', '0.1.0a2'), ('0.1.0-rc.1', '0.1.0rc1'),
                                ('0.1.0-internal.9', '0.1.0.dev9')]:
            with self.subTest(version=version), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                for name in ['scripts/sync-version', 'scripts/release_version.py', 'docs/help/index.md', 'dist/release.json',
                             'packages/ts/package.json',
                             'packages/ts/package-lock.json', 'packages/ts/scene.schema.json',
                             'install.sh', 'install.ps1', 'packages/python/pyproject.toml',
                             'packages/python/uv.lock', 'packages/python/vork/_version.py']:
                    dest = root / name
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(ROOT / name, dest)
                (root / 'Cargo.toml').write_text(f'[workspace]\nmembers = []\n[workspace.package]\nversion = "{version}"\n')
                # Dist checks can run inside an archive or an independent worktree.
                member = root / 'member'
                member.mkdir()
                (member / 'Cargo.toml').write_text('[package]\nname="local"\nversion.workspace=true\n')
                manifest = root / 'Cargo.toml'
                manifest.write_text(manifest.read_text().replace('members = []', 'members = ["member"]'))
                lock = '[[package]]\nname = "local"\nversion = "0.0.1"\n'
                (member / 'Cargo.lock').write_text(lock)
                nested = root / '.release-tools'
                nested.mkdir()
                if version == '1.2.3':
                    (nested / '.git').mkdir()
                else:
                    (nested / '.git').write_text('gitdir: ../another-worktree')
                (nested / 'Cargo.lock').write_text(lock)
                command = [sys.executable, str(root / 'scripts/sync-version')]
                subprocess.run(command, check=True, capture_output=True)
                subprocess.run(command + ['--check', '--tag', 'v' + version], check=True, capture_output=True)
                self.assertEqual((nested / 'Cargo.lock').read_text(), lock)
                self.assertIn(f'version = "{version}"', (member / 'Cargo.lock').read_text())
                self.assertEqual(json.loads((root / 'packages/ts/package.json').read_text())['version'], version)
                self.assertIn(f'VERSION = {version!r}', (root / 'packages/python/vork/_version.py').read_text())
                self.assertIn(f'version = "{python}"', (root / 'packages/python/pyproject.toml').read_text())
                self.assertIn(f'version = "{python}"', (root / 'packages/python/uv.lock').read_text())
                schema_url = f'https://raw.githubusercontent.com/voyager-so/vork/v{version}/packages/ts/scene.schema.json'
                self.assertIn(schema_url, (root / 'docs/help/index.md').read_text())
                self.assertEqual(schema_url, json.loads((root / 'packages/ts/scene.schema.json').read_text())['$id'])
                self.assertIn('VERSION:-' + version, (root / 'install.sh').read_text())
                self.assertIn("else { '" + version + "' }", (root / 'install.ps1').read_text())
                self.assertNotEqual(subprocess.run(command + ['--check', '--tag', 'v9.9.9'], capture_output=True).returncode, 0)
                if version == '1.2.3':
                    policy = root / 'dist/release.json'
                    original = policy.read_text()
                    policy.write_text(json.dumps(dict(windows_fallback_version='0.6.3')))
                    subprocess.run(command, check=True, capture_output=True)
                    subprocess.run(command + ['--check'], check=True, capture_output=True)
                    self.assertIn("$windowsFallback = '0.6.3'", (root / 'install.ps1').read_text())
                    self.assertIn("WINDOWS_FALLBACK_VERSION = '0.6.3'", (root / 'packages/python/vork/_version.py').read_text())
                    policy.write_text(original)
                    self.assertNotEqual(subprocess.run(command + ['--check'], capture_output=True).returncode, 0)
                    subprocess.run(command, check=True, capture_output=True)
                    self.assertIn("$windowsFallback = ''", (root / 'install.ps1').read_text())
                    self.assertIn("WINDOWS_FALLBACK_VERSION = ''", (root / 'packages/python/vork/_version.py').read_text())
                (root / 'install.sh').write_text('drift')
                self.assertNotEqual(subprocess.run(command + ['--check'], capture_output=True).returncode, 0)


if __name__ == '__main__':
    unittest.main()
