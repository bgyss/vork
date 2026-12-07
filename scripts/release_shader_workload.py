"""Record immutable source inputs of a real release generator, including failed probes.

Worker: record SOURCE RECEIPT -- COMMAND ...
Submitter: replay SOURCE RECEIPT. A missing dependency changes the returned digest.
Only SOURCE is traced as a revision input. The runtime package, tools and target are
other inputs of release admission. SOURCE must be the full pristine revision.
"""

import argparse
from functools import lru_cache
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile


# -xx hex-escapes every pathname byte, including quotes and angle brackets.
STRING = r'(?:\\x[\da-fA-F]{2})*'
FD = r'(?:AT_FDCWD|-?\d+)<(' + STRING + r')>'
AT_PATH = re.compile(r'^' + FD + r', "(' + STRING + r')"')
PATH = re.compile(r'^"(' + STRING + r')"')
DIRECTORY = re.compile(r'^' + FD + r',')
AT_CALLS = {"openat", "openat2", "newfstatat", "statx", "faccessat", "faccessat2",
            "readlinkat", "execveat", "unlinkat", "mkdirat", "utimensat"}
PATH_CALLS = {"open", "stat", "lstat", "access", "execve", "readlink", "chdir", "statfs", "listxattr"}
FD_CALLS = {"fstat", "fstatfs", "fchdir"}
MAX_PATH = 4096


@lru_cache(maxsize=8192)
def decoded(value):
    return os.fsdecode(bytes.fromhex(value.replace("\\x", "")))


def observe(trace, root):
    paths = set()
    listings = set()
    complete = True
    # Resolve each distinct observed spelling once, after collection from the
    # immutable revision. Generated scratch trees can already have disappeared.
    seen = set()
    relative_lookups = set()
    working_directories = {os.getcwd()}
    for file in trace:
        with file.open() as lines:
            for line in lines:
                name, separator, args = line.partition("(")
                if not separator or line.startswith(("---", "+++")):
                    continue
                if name == "getcwd":
                    continue
                if name in AT_CALLS:
                    match = AT_PATH.match(args)
                    if match:
                        directory, path = map(decoded, match.groups())
                        if args.startswith("AT_FDCWD<"):
                            working_directories.add(directory)
                        path = os.path.join(directory, path)
                    elif name == "utimensat" and (match := re.match(r"^" + FD + r", NULL,", args)):
                        # Linux also accepts an already opened file descriptor
                        # and a null pathname when touching an output.
                        path = decoded(match[1])
                    else:
                        # A raw fd or an unrecognised strace encoding cannot attest a lookup.
                        complete = False
                        continue
                elif name in PATH_CALLS:
                    match = PATH.match(args)
                    if not match:
                        complete = False
                        continue
                    path = decoded(match[1])
                    if not os.path.isabs(path):
                        relative_lookups.add(path)
                        if name == "chdir" and args.rstrip().endswith(" = 0"):
                            complete = False
                        continue
                elif name in {"getdents", "getdents64", *FD_CALLS}:
                    match = DIRECTORY.match(args)
                    if not match:
                        complete = False
                        continue
                    path = decoded(match[1])
                else:
                    # A new syscall, including a two-path operation, needs a
                    # conservative full-tree key until its inputs can be resolved.
                    # These calls use only pathname arguments for their file
                    # operands. Ignore output mutations outside the source archive.
                    if name in {"rename", "link", "symlink", "unlink", "mkdir", "rmdir", "chmod", "utime", "utimes"}:
                        quoted = re.findall(r'"(' + STRING + r')"', args.split(" = ", 1)[0])
                        if quoted and all(os.path.isabs(decoded(v)) and not Path(decoded(v)).resolve().is_relative_to(root)
                                          for v in quoted):
                            continue
                    complete = False
                    continue
                listing = name.startswith("getdents")
                if name in {"open", "openat", "openat2"}:
                    # The opened file descriptor names the real backing file,
                    # even through a temporary symlink gone by replay time.
                    target = re.search(r" = " + FD + r"\s*$", args)
                    if target:
                        actual = decoded(target[1])
                        if actual != path and Path(actual).is_relative_to(root):
                            paths.add(Path(actual).relative_to(root).as_posix())
                if name in {"chdir", "fchdir"} and args.rstrip().endswith(" = 0"):
                    working_directories.add(path)
                seen.add((path, listing))
    # Path-only syscalls do not print the calling thread's cwd. The process
    # tree inherits the initial cwd, or enters a directory through chdir/fchdir.
    # Checking their union also covers CLONE_FS without reconstructing timing.
    seen.update((os.path.join(directory, path), False)
                for path in relative_lookups for directory in working_directories)
    for path, listing in seen:
        candidate = Path(path)
        try:
            relative = candidate.relative_to(root)
        except ValueError:
            try:
                relative = candidate.resolve(strict=False).relative_to(root)
            except (OSError, RuntimeError, ValueError):
                continue
        prefix = root
        for part in relative.parts:
            if part == "..":
                if prefix == root:
                    complete = False
                    break
                # The traversed component must continue to exist as a directory.
                paths.add(prefix.relative_to(root).as_posix())
                prefix = prefix.parent
            else:
                prefix = prefix / part
                if prefix.is_symlink():
                    complete = False
                    break
        else:
            name = prefix.relative_to(root).as_posix()
            paths.add(name)
            if listing:
                listings.add(name)
    return {"version": 1, "scope": "observed" if complete else "tree",
            "paths": sorted(paths), "listings": sorted(listings)}


def fingerprint(root, receipt):
    if receipt["version"] != 1 or receipt["scope"] not in {"observed", "tree"}:
        raise ValueError("unknown generator input receipt")
    if receipt["scope"] == "tree":
        paths = sorted(path.relative_to(root).as_posix() for path in root.rglob("*"))
        listings = set()
    else:
        paths = sorted(set(receipt["paths"]))
        listings = set(receipt["listings"])
    h = hashlib.sha256()

    def add(value):
        h.update(len(value).to_bytes(8, "little"))
        h.update(value)

    add(b"vork-release-generator-inputs-v1")
    for name in paths:
        if Path(name).is_absolute() or ".." in Path(name).parts:
            raise ValueError("generator input outside source tree")
        path = root / name
        add(os.fsencode(name))
        if any(p.is_symlink() for p in path.parents if p.is_relative_to(root)):
            raise ValueError(f"generator input now traverses a symlink: {name}")
        if path.is_symlink():
            add(b"link")
            add(os.fsencode(os.readlink(path)))
        elif path.is_file():
            add(b"file")
            add((path.stat().st_mode & 0o777).to_bytes(2, "little"))
            with path.open("rb") as stream:
                add(hashlib.file_digest(stream, "sha256").digest())
        elif path.is_dir():
            add(b"directory")
            if name in listings:
                for child in sorted(path.iterdir()):
                    add(os.fsencode(child.name))
        elif path.exists():
            raise ValueError(f"unsupported source entry {name}")
        else:
            add(b"absent")
    return h.hexdigest()


def record(root, command, destination):
    with tempfile.TemporaryDirectory() as temporary:
        prefix = Path(temporary) / "read"
        subprocess.run(["strace", "-qq", "-ff", "-yy", "-xx", "-s", str(MAX_PATH),
                        "-e", "trace=%file,getdents,getdents64,io_uring_setup,io_uring_enter,io_uring_register,unshare,mount", "-o", prefix,
                        "--", *command], check=True, env=dict(os.environ, PYTHONDONTWRITEBYTECODE="1"))
        traces = list(prefix.parent.glob("read.*"))
        if not traces or not any(trace.stat().st_size for trace in traces):
            raise RuntimeError("release generator produced no file trace")
        receipt = observe(traces, root)
        receipt["digest"] = fingerprint(root, receipt)
        with tempfile.NamedTemporaryFile(mode="w", dir=destination.parent, delete=False) as stream:
            json.dump(receipt, stream, sort_keys=True)
            stream.write("\n")
        os.replace(stream.name, destination)
        return receipt["digest"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=["replay", "record"])
    parser.add_argument("source", type=Path)
    parser.add_argument("receipt", type=Path)
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    root = args.source.resolve(strict=True)
    if args.operation == "replay":
        if args.command:
            parser.error("replay takes no command")
        print(fingerprint(root, json.loads(args.receipt.read_text())))
    else:
        command = args.command[1:] if args.command[:1] == ["--"] else args.command
        if not command:
            parser.error("record needs a generator command")
        print(record(root, command, args.receipt))
