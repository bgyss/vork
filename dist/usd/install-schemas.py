"""Install pinned, data-only NVIDIA schemas and their notice into a reader pack."""
from pathlib import Path
import hashlib
import json
import sys
import urllib.request

REVISION = "f87feb8a733d81fe168e427656bdcc11be104187"
ROOT = f"https://raw.githubusercontent.com/NVIDIA-Omniverse/PhysX/{REVISION}"
pack = Path(sys.argv[1])
manifest = json.loads(Path(__file__).with_name("schemas.json").read_text())
for source, spec in manifest.items():
    data = urllib.request.urlopen(f"{ROOT}/{source}", timeout=60).read()
    if hashlib.sha256(data).hexdigest() != spec["sha256"]:
        raise ValueError(f"NVIDIA schema digest mismatch for {source}")
    path = pack / spec["destination"]
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)

# Register exactly the resource directories installed with this component.
index = pack / "lib/usd"
includes = sorted(f"{p.name}/resources/" for p in index.iterdir()
                  if (p/"resources/plugInfo.json").is_file())
(index/"plugInfo.json").write_text(json.dumps({"Includes": includes}, indent=2)+"\n")
