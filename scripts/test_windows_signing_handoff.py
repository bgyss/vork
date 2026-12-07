"""Exercise the Windows signing handoff without a runner or signing access."""

import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import textwrap
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch
import zipfile

import windows_signing_handoff as handoff


RELEASE_SHELL_BLOCK = re.compile(
    r'^(?: *<!-- windows-signing-(?P<step>stage|production) -->\n)?'
    r'^ *```(?:sh|bash|shell)[ \t]*\n(?P<commands>.*?)^ *```[ \t]*$',
    re.MULTILINE | re.DOTALL,
)


class SigningHandoffTest(unittest.TestCase):
    def setUp(self):
        scratch = TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.machine = self.root / 'machine'
        self.machine.mkdir()
        self.name = 'vork-0.9.0-windows-x64.zip'
        self.archive = self.machine / self.name
        self.commit = 'a' * 40
        self.members = {p: p.encode() for p in handoff.SIGN_PATHS}
        self.members.update({
            'take-io/dependencies.json': json.dumps(dict(
                executable='vork-take-io.exe', platform='windows-x64', components=['Alembic'],
                executable_sha256=self.sha(self.members['vork-take-io.exe']))).encode(),
            'take-io/licenses/Alembic.txt': b'preserve the notice',
            'shaders/manifest.json': b'{}',
            'nested/': b'',
            'nested/bin/vendor.dll': b'vendor signature',
            'NOTICE': b'preserve these bytes\r\n',
        })
        self.write_machine()
        self.parts = self.root / 'parts'
        self.work = self.root / 'work'

    def write_machine(self):
        with zipfile.ZipFile(self.archive, 'w', zipfile.ZIP_DEFLATED) as archive:
            for name, content in self.members.items():
                archive.writestr(name, content)
        proof = dict(commit=self.commit, signed=False)
        for name, field in handoff.package_files(self.name).items():
            path = self.machine / name
            if path != self.archive:
                path.parent.mkdir(exist_ok=True)
                path.write_bytes(name.encode())
            proof[field] = handoff.digest(path)
        proof['shader_manifest_sha256'] = self.sha(self.members['shaders/manifest.json'])
        handoff.write_json(self.machine / handoff.RECEIPT, proof)
        self.sha256 = proof['archive_sha256']

    @staticmethod
    def sha(content):
        from hashlib import sha256
        return sha256(content).hexdigest()

    def stage(self):
        with patch.object(handoff, 'PART_SIZE', 1024):
            handoff.stage(self.machine, self.parts)
        self.assertGreater(len(list(self.parts.iterdir())), 1)

    def test_only_signing_targets_change_and_receipt_binds_both_archives(self):
        self.stage()
        handoff.receive(self.parts, self.work, self.sha256, release=False)
        tree = self.work / 'tree'
        for name in handoff.SIGN_PATHS:
            (tree / name).write_bytes(self.members[name] + b' signed')
        (tree / 'NOTICE').write_bytes(b'copy only from the original')
        (tree / 'take-io/dependencies.json').write_bytes(b'copy dependency facts from the original')
        with patch.dict(os.environ, {'GITHUB_RUN_ID': '123', 'GITHUB_WORKFLOW_SHA': 'b' * 40}):
            handoff.pack(self.work, self.sha256, release=False)
        signed = self.work / 'dist' / self.name
        with zipfile.ZipFile(signed) as archive:
            self.assertEqual(archive.namelist(), list(self.members))
            for name, original in self.members.items():
                if name == 'take-io/dependencies.json':
                    expected = json.loads(original)
                    expected['executable_sha256'] = self.sha(archive.read('vork-take-io.exe'))
                    self.assertEqual(json.loads(archive.read(name)), expected)
                else:
                    self.assertEqual(archive.read(name), original + b' signed' if name in handoff.SIGN_PATHS else original)
        proof = json.loads((signed.parent / handoff.RECEIPT).read_text())
        self.assertEqual(proof['input_archive_sha256'], self.sha256)
        self.assertEqual(proof['archive_sha256'], handoff.digest(signed))
        self.assertEqual(proof['run_id'], '123')
        self.assertTrue(proof['rehearsal'])
        self.assertEqual(handoff.digest(self.archive), self.sha256)

    def test_hosted_signer_receives_the_handoff_paths(self):
        paths = subprocess.check_output([sys.executable, handoff.__file__, 'sign-paths'], text=True).splitlines()
        self.assertEqual(paths, list(handoff.SIGN_PATHS))
        self.assertIn('vork-take-io.exe', paths)
        self.assertIn('slang/bin/slangc.exe', paths)

    def test_wrong_zip_digest_is_refused_before_extraction(self):
        self.stage()
        with self.assertRaisesRegex(ValueError, 'Input SHA-256'):
            handoff.receive(self.parts, self.work, 'b' * 64, release=False)
        self.assertFalse((self.work / 'tree').exists())

    def test_component_must_match_the_machine_receipt(self):
        component, = (self.machine / 'usd').iterdir()
        component.write_bytes(b'substitute USD')
        with self.assertRaisesRegex(ValueError, 'usd_sha256'):
            handoff.stage(self.machine, self.parts)

    def test_unsafe_paths_are_refused(self):
        self.members['nested/bin/VENDOR.DLL'] = b'duplicate on Windows'
        self.write_machine()
        self.stage()
        with self.assertRaisesRegex(ValueError, 'Unsafe or duplicate'):
            handoff.receive(self.parts, self.work, self.sha256, release=False)

    def test_release_requires_matching_tag_and_commit(self):
        self.stage()
        cargo = self.root / 'Cargo.toml'
        cargo.write_text('[workspace.package]\nversion = "0.9.0"\n')
        with patch.object(handoff, 'ROOT', self.root):
            with patch.dict(os.environ, {'GITHUB_REF': 'refs/tags/v0.9.0', 'GITHUB_SHA': 'b' * 40}):
                with self.assertRaisesRegex(ValueError, 'must match the production release tag'):
                    handoff.receive(self.parts, self.work, self.sha256, release=True)
            release = self.root / 'release'
            with patch.dict(os.environ, {'GITHUB_REF': 'refs/tags/v0.9.0', 'GITHUB_SHA': self.commit}):
                handoff.receive(self.parts, release, self.sha256, release=True)
            self.assertTrue((release / 'tree' / 'vork.exe').is_file())
            component = release / 'inputs/vdb/vork-vdb-0.9.0-windows-x64.tar.gz'
            self.assertEqual((component.parent / 'SHA256SUMS').read_text(),
                             f'{handoff.digest(component)}  {component.name}\n')

    def test_production_usd_download_includes_the_verified_checksum(self):
        self.stage()
        (self.root / 'Cargo.toml').write_text('[workspace.package]\nversion = "0.9.0"\n')
        (self.root / 'install.ps1').touch()
        with patch.object(handoff, 'ROOT', self.root), patch.dict(os.environ, {
                'GITHUB_REF': 'refs/tags/v0.9.0', 'GITHUB_SHA': self.commit,
                'GITHUB_RUN_ID': '123', 'GITHUB_WORKFLOW_SHA': self.commit}):
            handoff.receive(self.parts, self.work, self.sha256, release=True)
            for name in handoff.SIGN_PATHS:
                (self.work / 'tree' / name).write_bytes(self.members[name] + b' signed')
            handoff.pack(self.work, self.sha256, release=True)
        dist = self.work / 'dist'
        shutil.copytree(self.work / 'inputs/usd', dist / 'usd')
        reader = dist / 'usd/vork-usd-0.9.0-windows-x64.tar.gz'
        machine = json.loads((self.machine / handoff.RECEIPT).read_text())
        self.assertEqual(handoff.digest(reader), machine['usd_sha256'])
        self.assertEqual((reader.parent / 'SHA256SUMS').read_text(),
                         f"{machine['usd_sha256']}  {reader.name}\n")
        self.assertTrue((dist / self.name).is_file())

    def release_guide(self):
        procedure = handoff.ROOT / 'docs/RELEASE.md'
        if not procedure.is_file():
            self.skipTest('The release procedure is in the private checkout')
        return procedure.read_text()

    def test_release_guide_shell_syntax_and_signing_order(self):
        doc = self.release_guide()
        blocks = list(RELEASE_SHELL_BLOCK.finditer(doc))
        self.assertEqual([block['step'] for block in blocks if block['step']], ['stage', 'production'])
        for block in blocks:
            line = doc.count('\n', 0, block.start('commands')) + 1
            with self.subTest(line=line):
                result = subprocess.run(['bash', '-n'], input=block['commands'], text=True, capture_output=True)
                self.assertEqual(result.returncode, 0, result.stderr)

    def documented_handoff(self, receipt_overrides=None):
        doc = self.release_guide()
        checkout = self.root / 'source'
        checkout.mkdir()
        remote = self.root / 'origin.git'
        config = self.root / 'gitconfig'
        env = os.environ | {
            'GIT_CONFIG_GLOBAL': str(config), 'GIT_CONFIG_NOSYSTEM': '1',
            'GIT_ALLOW_PROTOCOL': 'file',
            'VERSION': '0.9.0', 'CUT': 'cut',
        }

        def git(*args):
            return subprocess.check_output(['git', *args], cwd=checkout, env=env, text=True).strip()

        git('config', '--global', 'init.defaultBranch', 'main')
        git('config', '--global', 'user.name', 'Fixture')
        git('config', '--global', 'user.email', 'fixture@localhost')
        git('config', '--global', f'url.{remote}.insteadOf', 'https://github.com/voyager-so/vork.git')
        git('init', '--bare', str(remote))
        git('init')
        git('remote', 'add', 'origin', 'https://github.com/voyager-so/vork.git')
        git('commit', '--allow-empty', '-m', 'Candidate')
        commit = git('rev-parse', 'HEAD')
        machine = checkout / 'outside/machine/windows-x64'
        machine.parent.mkdir(parents=True)
        self.commit = commit
        self.write_machine()
        shutil.copytree(self.machine, machine)
        cut = checkout / 'cut'
        cut.mkdir()
        (cut / 'qualified-windows-sha256').write_text(f'{self.sha256}\n')
        scripts = checkout / 'scripts'
        scripts.mkdir()
        for name in ('windows_signing_handoff.py', 'windows-signing-paths.txt', 'release_platforms.py',
                     'vdb_dist.py', 'package_native.py', 'package-native.json'):
            shutil.copyfile(Path(handoff.__file__).with_name(name), scripts / name)
        mac_stage = scripts / 'cut-release'
        mac_stage.write_text('#!/bin/sh\ntest "$1" = stage-macos && test "$2" = v0.9.0\n')
        mac_stage.chmod(0o755)

        fixtures = checkout / 'fixtures'
        fixtures.mkdir()
        for name, content in {
            'windows-x64': 'signed ZIP',
            'usd-windows-x64': 'USD archive',
            'vdb-windows-x64': 'VDB archive',
        }.items():
            directory = fixtures / name
            directory.mkdir()
            archive = directory / (self.name if name == 'windows-x64' else name + '.tar.gz')
            archive.write_text(content)
            digest = handoff.digest(archive)
            handoff.write_checksum(archive, digest)
            if name == 'windows-x64':
                receipt = dict(commit=commit, run_id='12345', input_archive_sha256=self.sha256,
                               archive_sha256=digest, signed=True, rehearsal=False)
                receipt.update(receipt_overrides or {})
                handoff.write_json(directory / handoff.RECEIPT, receipt)

        fake_gh = fixtures / 'gh'
        fake_gh.write_text(f'#!{sys.executable}\n' + textwrap.dedent("""\
            import json
            from pathlib import Path
            import shutil
            import subprocess
            import sys

            command, action, *args = sys.argv[1:]
            with Path('gh-calls').open('a') as log:
                print(command, action, file=log)

            def option(flag):
                return args[args.index(flag) + 1]

            if command != 'api':
                assert option('--repo') == 'voyager-so/vork'
            if (command, action) == ('workflow', 'run'):
                assert args[0] == 'windows-dist.yml'
                assert option('--ref') == 'v0.9.0'
                commit, staging, digest = Path('cut/windows-signing-input.txt').read_text().splitlines()
                assert {args[i + 1] for i, arg in enumerate(args) if arg == '-f'} == {
                    'production=true', f'staging_sha={staging}', f'input_sha256={digest}',
                }
                refs = subprocess.check_output(['git', 'ls-remote', 'origin'], text=True)
                assert f'{staging}\trefs/heads/signing-inputs/{staging}' in refs.splitlines()
                assert f'{commit}\trefs/tags/v0.9.0' in refs.splitlines()
                print('https://github.com/voyager-so/vork/actions/runs/12345')
            elif (command, action) == ('run', 'watch'):
                assert args[0] == '12345' and '--exit-status' in args
            elif (command, action) == ('run', 'view'):
                assert args[0] == '12345' and option('--json') == 'jobs'
                jobs = [
                    {'name': 'windows-x64', 'conclusion': 'failure', 'databaseId': 100},
                    {'name': 'other', 'conclusion': 'success', 'databaseId': 101},
                    {'name': 'windows-x64', 'conclusion': 'success', 'databaseId': 211},
                ]
                subprocess.run(['jq', '-r', option('--jq')], input=json.dumps({'jobs': jobs}),
                               text=True, check=True)
            elif command == 'api':
                assert action == 'repos/voyager-so/vork/actions/runs/12345/artifacts'
                artifacts = [
                    {'name': 'windows-x64', 'expired': True, 'id': 303},
                    {'name': 'other', 'expired': False, 'id': 304},
                    {'name': 'windows-x64', 'expired': False, 'id': 312},
                ]
                subprocess.run(['jq', '-r', option('--jq')], input=json.dumps({'artifacts': artifacts}),
                               text=True, check=True)
            elif (command, action) == ('run', 'download'):
                assert args[0] == '12345'
                shutil.copytree(Path('fixtures') / option('-n'), option('-D'))
            else:
                raise AssertionError(sys.argv)
            """))
        fake_gh.chmod(0o755)
        env['PATH'] = str(fixtures) + os.pathsep + env['PATH']

        commands = '\n'.join(block['commands'] for block in RELEASE_SHELL_BLOCK.finditer(doc) if block['step'])
        result = subprocess.run(['bash', '-e', '-o', 'pipefail'], input=commands.replace('/outside/', 'outside/'),
                                cwd=checkout, env=env, text=True, capture_output=True)
        return checkout, result

    @unittest.skipUnless(shutil.which('jq') and shutil.which('sha256sum'), 'release CLI tools required')
    def test_documented_handoff_selects_run_job_and_artifact(self):
        checkout, result = self.documented_handoff()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        cut = checkout / 'cut'
        self.assertEqual((cut / 'windows-signing-run.txt').read_text().splitlines(),
                         ['https://github.com/voyager-so/vork/actions/runs/12345', '12345'])
        self.assertEqual((cut / 'windows-packaging-job.txt').read_text().splitlines(), ['211'])
        self.assertEqual((cut / 'windows-signing-artifact.txt').read_text().splitlines(), ['312'])
        self.assertEqual((checkout / 'gh-calls').read_text().splitlines(), [
            'workflow run', 'run watch', 'run view',
            'api repos/voyager-so/vork/actions/runs/12345/artifacts',
            'run download', 'run download', 'run download',
        ])
        for directory in ('final/windows-x64', 'signed/usd-windows-x64', 'signed/vdb-windows-x64'):
            self.assertTrue((checkout / 'outside' / directory / 'SHA256SUMS').is_file())

    @unittest.skipUnless(shutil.which('jq') and shutil.which('sha256sum'), 'release CLI tools required')
    def test_documented_handoff_rejects_receipt_from_another_run(self):
        checkout, result = self.documented_handoff({'run_id': '12346'})
        receipt = checkout / 'outside/final/windows-x64' / handoff.RECEIPT
        self.assertTrue(receipt.is_file(), result.stdout + result.stderr)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)

    @unittest.skipUnless(shutil.which('jq') and shutil.which('sha256sum'), 'release CLI tools required')
    def test_documented_handoff_rejects_receipt_for_another_unsigned_archive(self):
        wrong_digest = '0' * 64
        checkout, result = self.documented_handoff({'input_archive_sha256': wrong_digest})
        receipt = checkout / 'outside/final/windows-x64' / handoff.RECEIPT
        self.assertTrue(receipt.is_file(), result.stdout + result.stderr)
        self.assertNotEqual(self.sha256, wrong_digest)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)


if __name__ == '__main__':
    unittest.main()
