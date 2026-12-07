# 2D exports vs Remotion

vork exported the Hello World logo animation and Bar Chart 6–13× faster
than Remotion. Remotion exported the 500 moving shadow cards faster.

| 1080p30 export | Frames | vork (s) | Remotion (s) | Remotion / vork |
| --- | ---: | ---: | ---: | ---: |
| Hello World | 150 | 0.987 | 6.055 | 6.14× |
| Bar Chart | 120 | 0.901 | 11.995 | 13.32× |
| 500 moving shadow cards | 150 | 24.988 | 6.963 | 0.28× |

Each time is the median of three warm, complete H.264 exports. The timer
starts at process launch and includes scene loading, rendering, encoding
and writing the MP4. Setup, dependencies and bundle preparation are outside
the timer. Each pair used the same Linux NVIDIA L4 with eight Xeon vCPUs and
driver 595.91.07. The cards ran on a separate L4.

The logo and chart used vork 0.6.2, Remotion 4.0.547 and Node 24.22.3.
Remotion reused bundles with Headless Shell and SwiftShader for the logo
(eight tabs), and Chrome for Testing with ANGLE EGL for the chart (two tabs).
Stock Remotion also exported the chart in 5.43 s at 65 kb/s. The timed pair
delivered 388 kb/s in Remotion and 436 kb/s in vork.

The cards used vork build `b27346d15` and Remotion 4.0.547 with Node 24.22.0.
Remotion cached the striped Canvas2D cards and used Headless Shell with EGL,
eight tabs and libx264 ultrafast. vork used its native H.264 encoder.

The comparison covers these three clips at roughly similar delivered bitrates.
Glyph placement, shadows, antialiasing and compression can differ.

[Logo and chart trials](measurements/logo-and-chart.json) · [Shadow-card summary](measurements/shadow-cards.json)

## Rerun

With the vork 0.6.2 executable and Remotion 4.0.547 CLI on PATH, prepare the
original ports and the two browser bundles, then run from the checkout root:

```sh
bash benchmarks/vs-remotion/run.sh "$PORTS" "$HELLO_BUNDLE" "$CHART_BUNDLE" /tmp/vork-2d-exports
```

`PORTS` contains the original `01-hello-world` and `02-bar-chart` ports. This
command replays the two headline pairs with prepared inputs. The shadow-card
row is retained from the published run summary.
