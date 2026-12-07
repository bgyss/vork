#!/usr/bin/env bash
set -euo pipefail
if [[ $# -ne 3 ]]; then
    echo "Usage: $0 FFRAMES_CHECKOUT HEADLESS_SHELL NEW_OUTPUT_DIRECTORY" >&2
    exit 2
fi
source=$(cd "$1" && pwd)
browser=$(realpath "$2")
here=$(cd "$(dirname "$0")" && pwd)
case $(uname -s) in
    Darwin|Linux) ;;
    *) echo "The upstream replay is supported on Linux and macOS" >&2; exit 2 ;;
esac
mkdir "$3"
output=$(cd "$3" && pwd)
cd "$source/render-bench/vs-remotion"
cp "$here/upstream-package-lock.json" package-lock.json
npm ci --no-audit --no-fund
# The upstream runner has its own timing scope and warm-up.
exec node run.mjs --binary "$source/target/release/vs-remotion-bench" \
    --chrome "$browser" --ffmpeg-chrome "$browser" --out "$output"
