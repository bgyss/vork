#!/usr/bin/env python3
"""Bake mathematical samples from Blender 5.2.1's BSD-licensed OCIO config.
Run: uv run --python 3.12 --with opencolorio==2.6.0 --with numpy==2.5.5 --with pypng==0.20220715.0 --with OpenEXR==3.4.0 scripts/color/bake-agx-looks.py
The checked-in PNG16 input preserves the original Blender neutral samples.
Writes the std/agx library display image; each band uses Filmic's layout.
"""
import hashlib
import json
from pathlib import Path
import tempfile
import urllib.request
import numpy as np
import PyOpenColorIO as ocio
import OpenEXR
import png

ROOT = Path(__file__).resolve().parents[2]
BASE = 'https://raw.githubusercontent.com/blender/blender/v5.2.1/release/datafiles/colormanagement/'
# These are the upstream config and LUT inputs used by the committed atlas.
SOURCE_SHA256 = {
    'config.ocio': '47a7d83e79c1d21f49ba6c505efe311da723471688c614b5c366e1da7eb8ea3a',
    'luts/AgX_Base_sRGB.cube': 'e707a36f3e90ee79bc342332febf91334c02ce3974cac700ece00ca9d4507491',
    'luts/luminance_compensation_bt2020.cube': 'e3f5adcd8c08f77a96be141e8d504d58125cc80216a7a641abc970c85840cfd2',
}
LOOKS = ['Punchy', 'Greyscale', 'Very High Contrast', 'High Contrast',
         'Medium High Contrast', 'Base Contrast', 'Medium Low Contrast',
         'Low Contrast', 'Very Low Contrast']


def atlas_band(rgb):
    return rgb.astype(np.float16).reshape(65, 65, 65, 3).transpose(1, 0, 2, 3).reshape(65, 65 * 65, 3)


with tempfile.TemporaryDirectory() as tmp:
    tmp = Path(tmp)
    for name, expected in SOURCE_SHA256.items():
        with urllib.request.urlopen(BASE + name, timeout=60) as source:
            data = source.read()
        if hashlib.sha256(data).hexdigest() != expected:
            raise ValueError(f'Blender OCIO source hash mismatch: {name}')
        path = tmp / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    config = ocio.Config.CreateFromFile(str(tmp / 'config.ocio'))
    axis = np.r_[0., np.exp2(np.linspace(-12.47393, 12.5260688117, 65)[1:])]
    b, g, r = np.meshgrid(axis, axis, axis, indexing='ij')
    grid = np.stack([r,g,b], axis=-1).astype(np.float32).reshape(-1,3)
    display = ocio.DisplayViewTransform(src='Linear Rec.709', display='sRGB', view='AgX')
    display.setLooksBypass(True)
    # The historical Blender PNG16 codes are packed in (B, G, R) grid order.
    width, height, rows, info = png.Reader(filename=str(Path(__file__).with_name('agx-neutral.png'))).read()
    if (width, height, info['planes'], info['bitdepth']) != (65 * 65, 65, 3, 16):
        raise ValueError('AgX neutral input must be a 4225 × 65 RGB16 PNG')
    neutral = np.vstack(list(rows)).astype(np.float32) / 65535
    bands = [atlas_band(neutral)]
    for look in LOOKS:
        transform = ocio.GroupTransform()
        transform.appendTransform(ocio.LookTransform(src='Linear Rec.709', dst='Linear Rec.709', looks='AgX - '+look))
        transform.appendTransform(display)
        rgb = grid.copy()
        config.getProcessor(transform).getDefaultCPUProcessor().applyRGB(rgb)
        bands.append(atlas_band(rgb))
    image = np.ascontiguousarray(np.concatenate(bands))
    OpenEXR.File({'compression': OpenEXR.ZIP_COMPRESSION, 'type': OpenEXR.scanlineimage}, {'RGB': image}).write(str(ROOT / 'libraries/std/agx.exr'))
    (ROOT / 'libraries/std/agx-manifest.json').write_text(json.dumps({
        'blender': '5.2.1', 'display': 'sRGB', 'view': 'AgX', 'looks': ['None', *LOOKS],
        'size': 65, 'min_log2': -12.47393, 'max_log2': 12.5260688117,
        'format': 'OpenEXR half RGB, ZIP; sample (r,g,b) of look L at x = 65 b + r, y = 65 L + g; None retains the original PNG16-derived samples',
        'source_sha256': SOURCE_SHA256, 'ocio': ocio.__version__}, indent=2)+'\n')
