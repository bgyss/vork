"""Admission regression for the smoke and fire example shipped in the archive."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from vork._engine import run_engine


class SmokeFireExample(unittest.TestCase):
    def test_all_looks_load(self):
        generator = Path(__file__).resolve().parents[2] / 'examples/smoke-fire/generate.py'
        with tempfile.TemporaryDirectory() as directory:
            generated = subprocess.run([sys.executable, str(generator), directory],
                                       capture_output=True, text=True)
            self.assertEqual(generated.returncode, 0, generated.stderr)
            for look in ('campfire', 'candle', 'explosion-puff', 'chimney-smoke', 'ground-fog'):
                with self.subTest(look=look):
                    scene = Path(directory) / f'{look}.json'
                    checked = run_engine(['check', str(scene), '--profile', 'std/path'],
                                         capture_output=True, text=True)
                    self.assertEqual(checked.returncode, 0, checked.stderr)
