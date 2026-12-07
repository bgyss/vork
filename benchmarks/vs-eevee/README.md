# Seven movies vs Blender EEVEE

vork's `std/final` rendered seven 1080p movies 1.1–2.3× faster than Blender
EEVEE. The set covers a cube, a blocking scene, an interior, a camera pan
with a proxy car, a night scene, a toy car and a fabric chair. Each movie is
240 frames at 24 fps.

| Scene | vork (s) | EEVEE (s) | EEVEE / vork |
| --- | ---: | ---: | ---: |
| Cube | 35.125 | 48.140 | 1.37× |
| Blocking | 47.082 | 88.072 | 1.87× |
| Interior | 59.231 | 107.026 | 1.81× |
| Car pan | 81.740 | 93.489 | 1.14× |
| Night | 92.201 | 213.477 | 2.32× |
| Toy car | 41.417 | 81.295 | 1.96× |
| Sheen chair | 37.855 | 61.211 | 1.62× |

Linux NVIDIA L4, four CPUs and 32 GiB per vork worker. Build `81ae2b075`
used eight samples, OIDN denoising and seed 11. Each vork time is the median
of three warm commands, from process startup and scene loading through the
finished MP4. Setup, warmup and transfers are outside the timer. The retained
Blender 5.2.1 EEVEE times use 64 samples with ray tracing and include
encoding. They start after a still prime, with startup and loading outside
the timer.

The two workflows use different timing boundaries and picture settings.
The vork movies show softer edges, grainier defocus and some changed highlights.

[vork trials, including setup and first use](measurements/vork-81ae2b075.json) · [EEVEE movie trials](measurements/eevee-movies.json)

The ten scenes with retained EEVEE still times also favored vork by
1.15–1.90×. The still comparison uses five warm commands per renderer.
The records also retain the earlier 32-sample vork run.

[EEVEE still timings](measurements/eevee-stills.json) · [Earlier vork build `04a1a993a`](measurements/vork-04a1a993a.json)

## Rerun

From the checkout root with an installed vork build and a supported GPU:

```sh
python3 benchmarks/fetch.py && python3 benchmarks/run.py --profiles final --scenes B-blocking,B-interior,B-car-pan,B-night --video --denoise --seed 11 --repetitions 3 --out /tmp/vork-eevee
```

This reruns the four included vork movie scenes with the installed build and
the recorded denoising and seed settings. Exact historical replay requires
archived scene inputs, three additional scenes and private Blender projects.
