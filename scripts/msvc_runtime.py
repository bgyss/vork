"""Collect the transitive app-local Microsoft CRT dependencies of a native runtime."""
import shutil

# Visual C++ runtime DLL names (the Microsoft.VC14x.CRT redist set). UCRT
# (api-ms-win-crt-*, ucrtbase) is part of Windows 10 and later and is not shipped.
VC_RUNTIME = ('vcruntime', 'msvcp', 'concrt', 'vccorlib', 'vcamp', 'vcomp')


def pe_imports(path):
    """DLL names in a PE file's import and delay-import tables."""
    import struct
    d = path.read_bytes()
    pe = struct.unpack_from('<I', d, 0x3c)[0]
    if d[pe:pe + 4] != b'PE\0\0':
        raise ValueError(f'{path} is not a PE file')
    sections, optional_size = struct.unpack_from('<H', d, pe + 6)[0], struct.unpack_from('<H', d, pe + 20)[0]
    optional = pe + 24
    directories = optional + (112 if struct.unpack_from('<H', d, optional)[0] == 0x20b else 96)
    table = [struct.unpack_from('<8sIIII', d, optional + optional_size + i * 40)[1:] for i in range(sections)]
    def offset(rva):
        return next(rva - va + raw for size, va, raw_size, raw in table if va <= rva < va + max(size, raw_size))
    names = []
    for index, step, field in ((1, 20, 12), (13, 32, 4)):
        rva = struct.unpack_from('<I', d, directories + index * 8)[0]
        if not rva:
            continue
        entry = offset(rva)
        while (name := struct.unpack_from('<I', d, entry + field)[0]):
            start = offset(name)
            names.append(d[start:d.index(b'\0', start)].decode('ascii'))
            entry += step
    return names


def ship_vc_runtime(directory, msvc_runtime):
    """Copy the VC++ runtime DLLs that this directory's DLLs/EXEs import (transitively) beside them."""
    pending = sorted(f for f in directory.iterdir() if f.suffix.lower() in ('.dll', '.exe'))
    present = {f.name.lower() for f in pending}
    redist = {f.name.lower(): f for f in msvc_runtime.glob('*.dll')}
    while pending:
        for name in pe_imports(pending.pop()):
            if not name.lower().startswith(VC_RUNTIME) or name.lower() in present:
                continue
            if name.lower() not in redist:
                raise ValueError(f'{msvc_runtime} has no {name}, which {directory.name} imports')
            shutil.copy2(redist[name.lower()], directory / redist[name.lower()].name)
            present.add(name.lower())
            pending.append(directory / redist[name.lower()].name)
