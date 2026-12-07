#!/usr/bin/env bash
set -euo pipefail
if [[ $# -lt 1 || $# -gt 2 || (${2:-} != "" && ${2:-} != --nvenc) ]]; then
    echo "Usage: $0 NEW_FFRAMES_CHECKOUT [--nvenc]" >&2
    exit 2
fi
here=$(cd "$(dirname "$0")" && pwd)
revision=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["fframes"])' "$here/engines.json")
git clone https://github.com/dmtrKovalenko/fframes.git "$1"
cd "$1"
git checkout --detach "$revision"
mkdir -p render-bench/vs-remotion/src/bin
cp "$here/fframes.rs" render-bench/vs-remotion/src/bin/vork-suite.rs
# Build FFmpeg against the host's x264 headers and library so their ABI matches.
if [[ $(uname -s) == Linux ]]; then
    # Keep builds portable between the build VM and the NVIDIA workers.
    export FFMPEG_MARCH="" FFMPEG_MTUNE=""
fi
build=(build --release -p vs-remotion-bench --bins)
cargo_args=(+stable)
if [[ ${2:-} == --nvenc ]]; then
    pkg-config --exists ffnvcodec
    build+=(-p fframes-media --features ffmpeg-sys-fframes/build-nvenc)
    # The pinned FFmpeg build disables autodetection. Use the same dependency
    # source with ffnvcodec explicitly enabled along with nvenc.
    : "${FFRAMES_FFMPEG_SYS:?Set FFRAMES_FFMPEG_SYS to the patched ffmpeg-sys-fframes 9.0.0 source}"
    cargo_args+=(--config "patch.crates-io.ffmpeg-sys-fframes.path='$FFRAMES_FFMPEG_SYS'")
else
    build+=(--locked)
fi
VS2D_FFRAMES_COMMIT=$(git rev-parse HEAD) FFMPEG_FORCE_BUILD=1 cargo "${cargo_args[@]}" "${build[@]}"
