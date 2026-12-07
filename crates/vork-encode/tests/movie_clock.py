"""Exact packet and ISO BMFF extent oracle shared by encoder tests and release checks."""
import argparse
from fractions import Fraction
import json
from pathlib import Path
import struct
import subprocess


def atom(data, kind):
    offset = 0
    while offset < len(data):
        size, name = struct.unpack_from('>I4s', data, offset)
        header = 8
        if size == 1:
            size, = struct.unpack_from('>Q', data, offset + 8)
            header = 16
        elif size == 0:
            size = len(data) - offset
        if not header <= size <= len(data) - offset:
            raise AssertionError((name, size))
        if name == kind:
            return data[offset + header:offset + size]
        offset += size
    raise AssertionError(f'missing atom {kind!r}')


def extent(header):
    if header[0] not in (0, 1):
        raise AssertionError(header[0])
    return struct.unpack_from('>IQ' if header[0] else '>II', header, 20 if header[0] else 12)


def check_extent(path, rate, frames):
    expected = frames / rate
    movie = atom(path.read_bytes(), b'moov')
    scale, duration = extent(atom(movie, b'mvhd'))
    if Fraction(duration, scale) != expected:
        raise AssertionError(('mvhd', duration, scale, expected))
    track = atom(movie, b'trak')
    header = atom(track, b'tkhd')
    if header[0] not in (0, 1):
        raise AssertionError(header[0])
    duration, = struct.unpack_from('>Q' if header[0] else '>I', header, 28 if header[0] else 20)
    if Fraction(duration, scale) != expected:
        raise AssertionError(('tkhd', duration, scale, expected))
    media = atom(track, b'mdia')
    media_scale, duration = extent(atom(media, b'mdhd'))
    if Fraction(duration, media_scale) != expected:
        raise AssertionError(('mdhd', duration, media_scale, expected))
    edits = atom(atom(track, b'edts'), b'elst')
    if edits[0] not in (0, 1):
        raise AssertionError(edits[0])
    count, = struct.unpack_from('>I', edits, 4)
    if count != 1:
        raise AssertionError(('elst count', count))
    duration, start, speed, fraction = struct.unpack_from('>Qqhh' if edits[0] else '>Iihh', edits, 8)
    if Fraction(duration, scale) != expected:
        raise AssertionError(('elst', duration, scale, expected))
    if (start, speed, fraction) != (0, 1, 0):
        raise AssertionError(('elst media start/rate', start, speed, fraction))
    timing = atom(atom(atom(media, b'minf'), b'stbl'), b'stts')
    count, = struct.unpack_from('>I', timing, 4)
    entries = [struct.unpack_from('>II', timing, 8 + i * 8) for i in range(count)]
    if sum(n for n, _ in entries) != frames:
        raise AssertionError(entries)
    if not all(Fraction(delta, media_scale) == 1 / rate for _, delta in entries):
        raise AssertionError(entries)


def read_probe(path, *, dimensions=False):
    fields = 'avg_frame_rate,r_frame_rate,time_base,nb_frames,duration_ts'
    if dimensions:
        fields += ',width,height'
    return subprocess.run(['ffprobe', '-v', 'error', '-select_streams', 'v:0', '-show_entries',
        f'stream={fields}:packet=pts,dts,duration',
        '-of', 'json', str(path)], check=True, capture_output=True, text=True, timeout=60).stdout


def check_packets(data, rate, frames):
    stream, = data['streams']
    if Fraction(stream['time_base']) != Fraction(1, rate.numerator):
        raise AssertionError(stream)
    for field in ('avg_frame_rate', 'r_frame_rate'):
        if Fraction(stream[field]) != rate:
            raise AssertionError(stream)
    if int(stream['nb_frames']) != frames or stream['duration_ts'] != frames * rate.denominator:
        raise AssertionError(stream)
    if len(data['packets']) != frames:
        raise AssertionError(('packet count', len(data['packets']), frames))
    for index, packet in enumerate(data['packets']):
        if packet['pts'] != index * rate.denominator or packet['dts'] != index * rate.denominator:
            raise AssertionError((index, packet))
        if packet['duration'] != rate.denominator:
            raise AssertionError((index, packet))


def check(path, rate, frames):
    check_extent(path, rate, frames)
    data = json.loads(read_probe(path, dimensions=True))
    check_packets(data, rate, frames)
    return data


def identities(path, data, first):
    stream, = data['streams']
    width, height = stream['width'], stream['height']
    # FFmpeg 5.1+ spells passthrough as -fps_mode; later releases removed -vsync.
    help_text = subprocess.run(['ffmpeg', '-hide_banner', '-h', 'full'], capture_output=True, text=True, timeout=60).stdout
    passthrough = ['-fps_mode', 'passthrough'] if any(line.split()[:1] and line.split()[0].split('[')[0] == '-fps_mode'
        for line in help_text.splitlines()) else ['-vsync', '0']
    raw = subprocess.check_output(['ffmpeg', '-v', 'error', '-i', str(path), *passthrough,
        '-f', 'rawvideo', '-pix_fmt', 'gray', 'pipe:1'], timeout=60)
    size = width * height
    if len(raw) != len(data['packets']) * size:
        raise AssertionError(('decoded byte count', len(raw), len(data['packets']) * size))
    for index in range(len(data['packets'])):
        identity = sum((raw[index * size + width * (height // 2) + 4 * bit + 2] > 127) << bit for bit in range(16))
        if identity != first + index:
            raise AssertionError(('decoded identity', index, identity, first + index))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('movie', type=Path)
    parser.add_argument('rate', type=Fraction)
    parser.add_argument('frames', type=int)
    parser.add_argument('--identity-start', type=int)
    parser.add_argument('--packets-only', action='store_true')
    args = parser.parse_args()
    if args.packets_only:
        raw = read_probe(args.movie, dimensions=args.identity_start is not None)
        print(raw, end='')
        data = json.loads(raw)
        check_packets(data, args.rate, args.frames)
    else:
        data = check(args.movie, args.rate, args.frames)
    if args.identity_start is not None:
        identities(args.movie, data, args.identity_start)
