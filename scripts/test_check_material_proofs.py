import json
import runpy
import subprocess
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import numpy as np

audit = runpy.run_path(str(Path(__file__).with_name('check-material-proofs.py')))
regions = audit['regions']
compare = audit['compare']


class ProofComparison(unittest.TestCase):
    def test_opposite_pixel_errors_survive_tile_cancellation(self):
        image = np.zeros((3, 16, 16))
        image[1, 0, :2] = [.05, -.05]
        self.assertEqual(compare([regions(image)] * 8, 12), [])
        hits = compare([regions(image * image)] * 4, 12, positive_only=True)
        self.assertEqual([(hit['channel'], hit['tile']) for hit in hits], [('G', 0)])

    def test_session_requests_and_policy_acknowledgement(self):
        args = SimpleNamespace(binary='vork', profile='std/path', resolution=[96, 54],
                               samples=1024, timeout=3600)
        seeds = audit['SEEDS']
        replies = '{"ok":true}\n' * (1 + len(seeds))
        with tempfile.TemporaryDirectory() as tmp, patch.object(subprocess, 'run') as run:
            root = Path(tmp).resolve()
            run.return_value = SimpleNamespace(returncode=0, stdout=replies,
                                               stderr='VORK_NO_PROOFS active=coverage\n')
            audit['render'](args, root / 'scene.json', 'coverage', root / 'first')
            _, opts = run.call_args
            opening, *frames = map(json.loads, opts['input'].splitlines())
            self.assertEqual(opening, dict(op='open', scene=str(root / 'scene.json')))
            self.assertEqual([r['set']['seed'] for r in frames], list(seeds))
            for request in frames:
                self.assertIsInstance(request['at'], int)
                self.assertIn('%06d', request['out'])
            self.assertEqual(opts['env']['VORK_AUDIT_FIXED_SAMPLES'], '1')
            run.return_value.stderr = ''
            with self.assertRaisesRegex(ValueError, 'acknowledge'):
                audit['render'](args, root / 'scene.json', 'coverage', root / 'second')

    def test_signed_seed_noise_is_inconclusive(self):
        tile = np.ones((1, 3))
        self.assertEqual(compare([tile, -tile] * 4, 12), [])
        self.assertEqual(compare([-tile] * 4, 12, positive_only=True), [])

    def test_reused_pictures_directory_refreshes_baseline(self):
        def render(args, scene, group, directory):
            directory.mkdir()
            for seed in audit['SEEDS']:
                (directory / f'{seed}.000000.exr').write_text(f'{args.samples}:{group or "baseline"}')

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            pictures = root / 'pictures'
            main = audit['main']
            with patch.dict(main.__globals__, render=render, image=lambda path: np.zeros((3, 16, 16))):
                for samples in [8, 16]:
                    with patch('sys.argv', ['audit', 'vork', 'scene.json', '--samples', str(samples),
                                             '--proof', 'coverage', '--proof', 'response',
                                             '--pictures', str(pictures), '--out', str(root / 'result.json')]):
                        self.assertEqual(main(), 0)
                    for arm in ['coverage', 'response', 'baseline']:
                        self.assertEqual((pictures / '000-scene' / f'{arm}.exr').read_text(), f'{samples}:{arm}')


if __name__ == '__main__':
    unittest.main()
