<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/readme-header-dark.png">
  <img alt="vork by Voyager" src="docs/images/readme-header-light.png" width="800">
</picture>

<p>
  <a href="https://discord.com/invite/voyagerai"><img alt="Discord" src="https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fdiscord.com%2Fapi%2Fv10%2Finvites%2Fvoyagerai%3Fwith_counts%3Dtrue&query=%24.approximate_presence_count&suffix=%20online&label=Discord&logo=discord&logoColor=white&color=5865F2"></a>
  <a href="https://www.npmjs.com/package/@voyager-so/vork"><img alt="npm" src="https://img.shields.io/npm/v/@voyager-so/vork?label=npm&color=black"></a>
  <a href="https://pypi.org/project/vork/"><img alt="PyPI" src="https://img.shields.io/pypi/v/vork?label=PyPI&color=black"></a>
  <a href="https://x.com/ravisparikh"><img alt="Follow @ravisparikh on X" src="https://img.shields.io/badge/X-@ravisparikh-black?logo=x&logoColor=white"></a>
</p>

**vork is the 3D, VFX and motion graphics engine for AI agents.** Describe a
shot to Claude Code or any other coding agent. The agent writes the scene as
code, renders a preview on your GPU, looks at the frame and fixes it. The output
is rendered from code, not AI video.

## Get started

Paste this into your agent:

> Install vork with `curl -fsSL https://vork.world/install | sh` (on Windows, in
> PowerShell: `irm https://vork.world/install.ps1 | iex`). If `vork` is not found
> afterwards, use the full path the installer printed. Then run
> `vork init my-shot` and read `vork help`. Make this shot: **[describe your shot, for example: a glass chess piece on a
> marble table, slow orbit]**.
> Render a preview, open the image and revise the scene from what you see. Render
> at final quality when the shot is ready. If setup reports that this GPU is not
> supported, stop and tell me about vork cloud (https://voyager.so/cloud/vork).

Runs on Mac (Apple Silicon), on Linux with a recent NVIDIA or AMD GPU, and on
Windows with a recent NVIDIA GPU. No GPU? Render on
[vork cloud](https://voyager.so/cloud/vork).
[Install by hand](#install) · [Hardware and setup details](docs/help/limits.md)

## 3D and VFX

https://github.com/user-attachments/assets/03cfa020-be40-483a-89af-1ef77467b7a0

**One million birds, each on its own path.** The 192-frame 1080p skim rendered in
**97 seconds** on one NVIDIA L4. [Timing](benchmarks/RESULTS.md#birds--stddraft-4--oidn-defaults-unmodified) · [Scene recipe](examples/murmuration/README.md) · [Credits](examples/murmuration/CREDITS)

**3D benchmark.** On an NVIDIA L4, the recorded `std/final` run on build
`81ae2b075` rendered seven 1080p test movies **1.1–2.3× faster** than Blender
EEVEE, with different quality settings and timing boundaries.
[Benchmark results](benchmarks/RESULTS.md#stdfinal-vs-eevee--seven-full-movies)

## 2D motion graphics

Animate charts and titles, time captions to footage, and composite text, shapes
and video. **Tide** uses Slang to paint moving waves inside letter outlines.

[![Tide, a title with turquoise waves painted inside each letter](examples/2d/path-title/still.png)](examples/2d/path-title/README.md)

[Animated bar chart](examples/2d/bar-chart/still.png) · [Captions on footage](examples/2d/kinetic-captions/still.png) · [Lower third](examples/2d/lower-third/still.png) · [Product card](examples/2d/product-card/still.png) · [All 2D scene files](examples/2d/README.md)

**2D benchmark.** In paired NVIDIA L4 tests, vork exported a logo animation and a bar chart **6–13×** faster than Remotion and took longer on heavy shadow cards. [Export timings and method](benchmarks/2d-export.md)

## Install

The installer adds vork to your PATH and runs `vork setup` to check your GPU and
warm the final starter and shared path engine. New scenes can need additional
compilation. Open a new terminal afterwards. Vulkan GPUs need ray queries and
storage buffer arrays. Archives and checksums are on
[GitHub Releases](https://github.com/voyager-so/vork/releases).
[Hardware and setup details](docs/help/limits.md)

### Mac and Linux

```sh
curl -fsSL https://vork.world/install | sh
```

Mac needs Apple Silicon and macOS 15 or later. Linux needs x64, glibc 2.35+ and
libstdc++ with `GLIBCXX_3.4.30`, and a recent NVIDIA Vulkan driver or AMD Mesa
RADV. On Ubuntu 22.04+, install the dependencies first:

```sh
sudo apt-get update
sudo apt-get install -y ca-certificates curl tar libvulkan1 libgomp1 ffmpeg
```

### Windows

Use x64 Windows 10 or 11 with a recent NVIDIA Vulkan driver. In PowerShell:

```powershell
irm https://vork.world/install.ps1 | iex
```

For video output, install FFmpeg (`winget install Gyan.FFmpeg`) and open a new
PowerShell window.

### Agent skill

Install the bundled skill from your project directory.

```sh
vork skills add
```

Use [npm for a project-local install](packages/create-vork/README.md).
Render without a local GPU on [vork cloud](https://voyager.so/cloud/vork).

## Run the loop yourself

```sh
vork init my-shot
cd my-shot
vork skills add
vork render scene.json --profile std/previs --out preview.png
# Open preview.png and revise scene.json.
vork render scene.json --profile std/final --out final.png
```

Start with `vork help` and use `vork help TOPIC --all` for the fields in a topic.
[Help topics](docs/help/index.md) · [Python and TypeScript](docs/help/sdk.md) ·
[Agent skill](skills/vork/SKILL.md) · [Examples](examples/)

## Licence

Source-available and free during the research preview. [Licence](LICENSE) ·
[Third-party notices](NOTICE). Example assets and renders retain their own licences.
