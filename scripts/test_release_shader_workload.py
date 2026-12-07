"""Coverage of the actual exporter trace and its replay across source revisions."""

import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

from release_shader_workload import fingerprint, record


class WorkloadReceiptTests(unittest.TestCase):
    @unittest.skipUnless(sys.platform.startswith("linux") and shutil.which("strace"),
                         "real worker file tracing requires Linux strace")
    def test_late_read_absence_and_directory_enumeration(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary) / "revision"
            root.mkdir()
            (root / "inputs").mkdir()
            (root / "generator.py").write_text(
                "from pathlib import Path\n"
                "root = Path(__file__).parent\n"
                "for file in (root / 'inputs').iterdir(): file.read_bytes()\n"
                "if (root / 'optional').is_file(): (root / 'optional').read_bytes()\n"
            )
            selected = root / "inputs" / "stage"
            selected.write_text("original")
            out = Path(temporary) / "receipt"
            original = record(root, [sys.executable, "-B", root / "generator.py"], out)
            receipt = json.loads(out.read_text())
            self.assertEqual(receipt["scope"], "observed")
            self.assertEqual(fingerprint(root, receipt), original)
            unrelated = root / "unrelated"
            unrelated.write_text("ignored")
            # Import machinery can enumerate the script directory. Editing a
            # file it did not consume still leaves the generator key intact.
            before = fingerprint(root, receipt)
            unrelated.write_text("edited")
            self.assertEqual(fingerprint(root, receipt), before)
            (root / "optional").touch()
            self.assertNotEqual(fingerprint(root, receipt), before)
            (root / "optional").unlink()
            (root / "inputs" / "new-stage").touch()
            self.assertNotEqual(fingerprint(root, receipt), before)
            (root / "inputs" / "new-stage").unlink()
            selected.write_text("new module")
            self.assertNotEqual(fingerprint(root, receipt), before)


if __name__ == "__main__":
    unittest.main()
