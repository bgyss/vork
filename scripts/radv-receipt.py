"""Look up V710 receipts offline during shader preparation."""
import os
from pathlib import Path
import sys

from radv_receipts import contract, matching_receipts, module_identity, read_snapshot


def main(digest, entry):
    sha, identity = module_identity(digest, entry, sys.stdin.buffer.read())
    identity = f"{identity} SHA-256 {sha}"
    snapshot = os.environ.get("VORK_RADV_RECEIPT_SNAPSHOT")
    gpu, driver, settings = contract(Path(os.environ.get("VORK_RADV_SOURCE", Path(__file__).resolve().parents[1])))
    try:
        matches = matching_receipts(read_snapshot(snapshot), sha, dict(settings, blake3=digest, entry=entry), gpu, driver)
    except (OSError, ValueError) as error:
        print(f"V710 receipt snapshot infrastructure failure: {error}", file=sys.stderr)
        sys.exit(2)
    if rid := matches.get("crashed"):
        sys.exit(f"V710 stored negative receipt: {identity} record {rid}. "
                 "This raygen was refused by RADV; see the stored compiler diagnostic.")
    if rid := matches.get("compiled"):
        print(f"V710 stored positive receipt: {identity} record {rid}", file=sys.stderr)
    else:
        print(f"V710 unseen over-budget raygen: {identity}; admitted for post-merge qualification", file=sys.stderr)


if __name__ == "__main__":
    main(*sys.argv[1:])
