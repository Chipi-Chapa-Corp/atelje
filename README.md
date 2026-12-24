<div align="center">
  <img src="build/icon.svg" width="88" height="88" alt="Atelje">
  <h1>Atelje</h1>
  <p><strong>Native burst culling and local-AI photo studio — across Linux and Windows.</strong></p>

  <p>
    <a href="https://github.com/Chipi-Chapa-Corp/atelje/releases/latest">
      <img src="docs/download-button.svg" width="236" alt="Download Latest">
    </a>
  </p>

  <p>
    <a href="https://github.com/Chipi-Chapa-Corp/atelje/releases/latest/download/atelje-linux-x64.flatpak">Linux (Flatpak)</a>
    &nbsp;·&nbsp;
    <a href="https://github.com/Chipi-Chapa-Corp/atelje/releases/latest/download/atelje-windows-x64-setup.exe">Windows Installer</a>
    &nbsp;·&nbsp;
    <a href="https://github.com/Chipi-Chapa-Corp/atelje/releases">All Releases</a>
  </p>
</div>

<br>

<p align="center">
  <img src="docs/screenshots/gallery.webp" width="100%" alt="Atelje justified burst-stacked gallery">
</p>

<p align="center">
  <img src="docs/screenshots/cull.webp" width="48.5%" alt="Burst culling table with synchronized movable loupes">&nbsp;&nbsp;<img src="docs/screenshots/darkroom.webp" width="48.5%" alt="Material 3 Expressive darkroom with dynamic color and interactive masks">
</p>

<p align="center">
  <img src="docs/screenshots/settings.webp" width="66%" alt="VRAM profile, dynamic theme, and ASDF culling settings">
</p>

<br>

## Features

- **Burst stacks & live skimming** — Automatically collapses near-duplicate bursts into ranked stacks and lets you skim frames directly inside gallery tiles.
- **One-hand Culling Table** — Review bursts with `ASDF` (or arrow keys), synchronized movable & zoomable loupes (`1× / 2× / 4×`), multi-keep selection, and safe non-destructive trimming.
- **Material 3 Expressive & Dynamic Color** — Pure tonal surfaces with zero visual clutter and dynamic HCT palettes adapted from your album and active photo.
- **Interactive masks & local-AI retouching** — Click to segment objects, refine with brush or invert, apply masked tone adjustments, erase objects via native Vulkan `FLUX.1-Fill` (or fast local inpainting), selective B&W color pick, double exposure, horizon straightening, and document scanning.
- **Auto-Inspector** — Flags real haze, horizon tilt, blown highlights, crushed shadows, high-ISO noise, and document pages as one-click assist pills.
- **Google Photos, phone & local folders** — Browse Google Photos albums directly from your signed-in browser session (with local thumbnail caching and on-demand high-res fetching), sync Android albums over USB (ADB), or open any local directory.
- **Native & fast** — Built in pure Rust with GPUI (zero Python, zero Electron) with automatic GPU VRAM detection (`Lazy / Hybrid / Speed`).

## Build from source

With Rust installed:

```sh
cargo run --release
```

See [`build/README.md`](build/README.md) for Flatpak and Windows packaging instructions.

## License

[GNU General Public License v3.0](LICENSE).
