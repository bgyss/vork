#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 4 ]]; then
    echo "Usage: $0 PORTS HELLO_BUNDLE CHART_BUNDLE NEW_OUTPUT_DIR" >&2
    exit 2
fi

ports=$1
hello_bundle=$2
chart_bundle=$3
out=$4
mkdir "$out"

export TIMEFORMAT='%3R s'
for rep in 0 1 2 3; do
    echo "Hello World, repetition $rep (0 primes the caches)"
    time vork render "$ports/01-hello-world/port.json" --out "$out/hello-vork-$rep.mp4"
    time remotion render "$hello_bundle" HelloWorld "$out/hello-remotion-$rep.mp4" \
        --gl=swiftshader --concurrency=100% --video-bitrate=7271K

    echo "Bar Chart, repetition $rep (0 primes the caches)"
    time vork render "$ports/02-bar-chart/port.json" --out "$out/chart-vork-$rep.mp4"
    time remotion render "$chart_bundle" VerticalBarChart "$out/chart-remotion-$rep.mp4" \
        --gl=angle-egl --chrome-mode=chrome-for-testing --concurrency=2 --video-bitrate=12M
done
