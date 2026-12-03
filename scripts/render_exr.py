"""Shared EXR reader and scene frame-count helper for rendering checks (stdlib only)."""
from pathlib import Path
import struct
import json
import math
from fractions import Fraction
from functools import cache


def read_exr(path):
    """Uncompressed single-part scanline EXR (`--exr-codec none`) -> {channel: [floats]}."""
    data = Path(path).read_bytes()
    assert data[:4] == b'\x76\x2f\x31\x01', 'not an EXR'
    pos, attrs = 8, {}
    while data[pos] != 0:
        end = data.index(b'\0', pos)
        name = data[pos:end].decode()
        end2 = data.index(b'\0', end + 1)
        kind = data[end + 1:end2].decode()
        size = struct.unpack_from('<i', data, end2 + 1)[0]
        attrs[name] = (kind, data[end2 + 5:end2 + 5 + size])
        pos = end2 + 5 + size
    pos += 1
    assert attrs['compression'][1] == b'\0', 'expected uncompressed EXR'
    xmin, ymin, xmax, ymax = struct.unpack('<4i', attrs['dataWindow'][1])
    width, height = xmax - xmin + 1, ymax - ymin + 1
    channels, raw, i = [], attrs['channels'][1], 0
    while raw[i] != 0:
        end = raw.index(b'\0', i)
        ptype = struct.unpack_from('<i', raw, end + 1)[0]
        channels.append((raw[i:end].decode(), ptype))
        i = end + 17
    sizes = {0: 4, 1: 2, 2: 4}
    fmt = {0: 'I', 1: 'e', 2: 'f'}
    pos += 8 * height  # offset table
    out = {name: [] for name, _ in channels}
    for _ in range(height):
        pos += 8  # y, byte count
        for name, ptype in channels:
            n = width * sizes[ptype]
            out[name].extend(struct.unpack_from(f'<{width}{fmt[ptype]}', data, pos))
            pos += n
    return out, width, height



@cache
def timing_defaults():
    # Generated from the Rust scene types; do not duplicate field defaults here.
    schema = json.loads((Path(__file__).resolve().parents[1] / 'packages/ts/scene.schema.json').read_text())
    fields = schema['$defs']['Render']['properties']
    return {name: fields[name]['default'] for name in ('fps', 'duration')}


def frame_count(scene):
    """Match the renderer's exact authored clock product before ceil."""
    render = scene.get('render', {})
    defaults = timing_defaults()
    rate = Fraction(str(render.get('fps', defaults['fps'])))
    duration = Fraction(str(render.get('duration', defaults['duration'])))
    return math.ceil(rate * duration)
