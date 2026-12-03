import contextlib
import io
from pathlib import Path
import runpy
import sys
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
from test_support import write_executable

check = runpy.run_path(str(SCRIPTS / "check-setup-stages"))["check"]


class SetupStagesTest(unittest.TestCase):
    def test_unavailable_feedback_fails_qualification_without_a_miss(self):
        with tempfile.TemporaryDirectory() as directory:
            worker = Path(directory) / "vork"
            write_executable(worker, """#!/bin/sh
echo 'vork fixed stage hit: one pipeline' >&2
echo 'vork fixed stage unsupported: another pipeline' >&2
""")
            stderr = io.StringIO()
            with contextlib.redirect_stderr(stderr):
                self.assertEqual(check(worker, "scene.json", [], {}), 1)
            self.assertIn("qualification unsupported for another pipeline", stderr.getvalue())
            self.assertIn("0 distinct missed stages", stderr.getvalue())
