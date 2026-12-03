"""Read and verify the Linux build receipt beside a renderer executable."""
import hashlib
import json


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def read_build_receipt(binary, *, binary_sha256=None, required=False):
    """Return the binary-bound receipt, or None for an unstamped build."""
    path = binary.with_name("vork-build.json")
    try:
        receipt = json.loads(path.read_text())
    except FileNotFoundError:
        if required:
            raise
        return None
    if not isinstance(receipt, dict):
        raise ValueError(f"Build receipt at {path} must be a JSON object")
    if receipt.get("binary_sha256") != (binary_sha256 or digest(binary)):
        raise ValueError(f"Build receipt does not match the executable at {binary}")
    if "native_footage_reader" not in receipt:
        raise ValueError(f"Build receipt at {path} is missing native_footage_reader")
    reader = receipt["native_footage_reader"]
    if reader is not None and not isinstance(reader, str):
        raise ValueError(f"Build receipt at {path} must name a native footage reader or null")
    return receipt
