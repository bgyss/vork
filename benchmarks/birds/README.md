# One million birds

One NVIDIA L4 renders the 192-frame, 1080p million-bird skim in **92 s**,
including the flock simulation, ray-traced lighting, denoising and video
encoding. Blender EEVEE, drawing the same finished flock at a matched four
samples with ray tracing, projects to **774–1,059 s for drawing alone**: 8.4–11.5×
longer, before any simulation or encoding.

The 92 s figure is the median of three full exports with four-sample
`std/final`, ray-traced lighting and OIDN, all four samples at one instant
(build `87403377e5`, after setup and a still warmup). With the samples spread
over a 0.2-frame shutter for motion blur, the same export takes **116 s**
(build `c0c8124b2a`).

Skim, dive and
reveal each show one million simulated birds and nine authored foreground
birds at 1080p and 24 fps. The templates and compute shaders are here.
Scene downloads are maintained in [vork-examples](https://github.com/voyager-so/vork-examples).

| Shot | Frames | Historical draft movie (s) | EEVEE 16-sample projection (s) | Projection / vork |
| --- | ---: | ---: | ---: | ---: |
| Skim | 192 | 96.942 | 1,511.108–1,817.625 | 15.6–18.7× |
| Dive | 240 | 124.718 | 2,417.831–2,517.891 | 19.4–20.2× |
| Reveal | 288 | 153.411 | 2,889.758–2,916.237 | 18.8–19.0× |

On Linux with an NVIDIA L4, four CPUs and 32 GiB per worker, vork build
`81ae2b075` ran the old `std/draft` preset at four samples with OIDN and
seed 11. The median of three full movie commands includes simulation and
encoding. Setup and a 320×180 still warmup came before the timer. On skim
these took 243.809 s and 166.030 s respectively.

Blender 5.2.1 EEVEE drew the finished flock from eight sampled warm frames.
Its projected movie times exclude simulation, startup and encoding. At four samples with ray tracing enabled, the two EEVEE skim projections
were 773.7 s and 1,059.1 s. This is the closest recorded settings match
for four-sample vork final with ray-traced lighting and OIDN.

The EEVEE figures extrapolate draw time. Render settings, materials and motion
differ between the two workflows.

[Movie trials](measurements/vork-81ae2b075.json) · [EEVEE frame timings and projections](measurements/eevee-projections.json)

## Rerun

In the development checkout, with an installed vork build and a supported GPU,
run from the checkout root:

```sh
bash benchmarks/birds/run.sh skim /tmp/vork-bird-skim
```

Choose `dive` or `reveal` for the other measured shots. This runs the vork
side with the current scene templates at four samples and seed 11.
The skim template keeps the original 0.2-frame shutter, which `std/final`
honours, so its four samples span the shutter. Compare a skim rerun with the
116.021 s shutter figure above, not with the 92.121 s headline, which renders
all four samples at one instant. Use
the frozen inputs and build for historical replay. The paired Blender
adapter requires the private checkout.


