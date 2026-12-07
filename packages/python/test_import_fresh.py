"""Importing the SDK in a fresh interpreter must succeed, including every eagerly imported subpackage."""
import subprocess
import sys
import unittest
from pathlib import Path


class FreshImportTest(unittest.TestCase):
    def test_fresh_interpreter_imports_vork_and_subpackages(self):
        root = Path(__file__).resolve().parent
        code = f"import sys; sys.path.insert(0, {str(root)!r}); import vork, vork.geo, vork.sim; print('ok')"
        result = subprocess.run([sys.executable, "-I", "-c", code], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip(), "ok")


if __name__ == "__main__":
    unittest.main()
