#!/usr/bin/env python3
import importlib.util
import json
from fractions import Fraction
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


@unittest.skipUnless(
    shutil.which("ffmpeg") and shutil.which("ffprobe")
    and importlib.util.find_spec("numpy") and importlib.util.find_spec("PIL"),
    "requires FFmpeg, NumPy and Pillow",
)
class DepthVideoRate(unittest.TestCase):
    def test_metadata_rate_and_exact_override(self):
        from PIL import Image

        with tempfile.TemporaryDirectory() as directory:
            frames = Path(directory)
            Image.new("I;16", (4, 4), 100).save(frames / "000000.depth.png")
            for metadata_rate, override, expected in [
                (30, [], "30/1"),
                ("30000/1001", [], "30000/1001"),
                (30, ["--fps", "24000/1001"], "24000/1001"),
            ]:
                with self.subTest(metadata_rate=metadata_rate, override=override):
                    (frames / "meta.json").write_text(json.dumps({
                        "fps": metadata_rate, "frames": [{"index": 0, "depth_unit_m": 0.01}],
                    }))
                    movie = frames / "depth.mp4"
                    subprocess.run([
                        sys.executable, str(Path(__file__).with_name("previs-depth-video.py")),
                        str(frames), str(movie), "--near", "0", "--far", "10", *override,
                    ], check=True)
                    actual = subprocess.check_output([
                        "ffprobe", "-v", "error", "-select_streams", "v:0",
                        "-show_entries", "stream=avg_frame_rate", "-of", "csv=p=0", str(movie),
                    ], text=True).strip()
                    movie.unlink()
                    self.assertEqual(Fraction(actual), Fraction(expected))


if __name__ == "__main__":
    unittest.main()
