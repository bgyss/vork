#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."

if [[ $# -ne 2 ]]; then
    echo "Usage: $0 {skim|dive|reveal} NEW_OUTPUT_DIR" >&2
    exit 2
fi

shot=$1
case $shot in
    skim) first=216; last=407 ;;
    dive) first=216; last=455 ;;
    reveal) first=288; last=575 ;;
    *) echo "Unknown bird shot: $shot" >&2; exit 2 ;;
esac

out=$2
scene_root=${VORK_MURMURATION_ROOT:-examples/murmuration}
if [[ ! -f "$scene_root/prepare_launch.py" ]]; then
    echo 'This rerun needs the development murmuration scene. Set VORK_MURMURATION_ROOT to its directory.' >&2
    exit 2
fi
mkdir "$out"
python3 "$scene_root/prepare_launch.py" "$out"
cp "benchmarks/birds/$shot.json.in" "$out/scene.json"
cp benchmarks/birds/shaders/birds3/*.slang "$out/"
export VORK_CACHE_DIR="$(cd "$out" && pwd)/cache"
vork setup
render=(vork render "$out/scene.json" --profile std/final --set samples=4 --set denoise=true --set seed=11 --diagnostics)
"${render[@]}" --at "$((first / 24))" \
    --set resolution=320x180 --out "$out/warmup.png"
for rep in 1 2 3; do
    time "${render[@]}" --frame-start "$first" --frame-end "$last" --out "$out/movie-$rep.mp4"
done
