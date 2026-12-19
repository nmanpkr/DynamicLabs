# Dynamics Lab

A Rust desktop laboratory for exploring Mandelbrot and Julia sets, deep zooms,
3D fractals, iterated function systems, and other mathematical dynamics.
Built with egui/eframe and wgpu.

<img src="assets/app-icon.png" width="192" alt="A period-3 minibrot rendered by Dynamics Lab">

Features include configurable coloring, CPU and GPU rendering, high-precision
deep zooms, multiple viewports, keyframed animation, audio-reactive effects,
PNG and video exports, and optional local render helpers and MCP controls.
Numerical results are exploratory; finite iteration limits and floating-point
calculations are not proofs of set membership or mathematical equivalence.

## Download for Windows

No Rust or build tools needed. On Windows 10 or 11 (64-bit):

1. Download `dynamics-lab-<version>-windows-x64.zip` from the
   [latest release](https://github.com/nmanpkr/DynamicLabs/releases/latest).
2. Extract the whole zip and double-click `dynamics-lab.exe`.

The program is not code-signed, so Windows may show "Windows protected your PC".
Choose **More info**, then **Run anyway**. To check the download first, compare
`Get-FileHash <zip>` in PowerShell with the `.sha256` file on the release page.
There are no macOS downloads yet.

## Download for Linux (experimental)

The Linux version is new and has only been tested on Ubuntu 22.04 with X11 and an
NVIDIA graphics card. It needs 64-bit x86, glibc 2.35 or newer (Ubuntu 22.04,
Debian 12, Fedora 36 or later), ALSA and a Vulkan graphics driver.

1. Download `dynamics-lab-<version>-linux-x64.tar.gz` from the
   [releases page](https://github.com/nmanpkr/DynamicLabs/releases), if the
   release has one. Versions up to 0.1.2 are Windows only.
2. Extract it with `tar -xzf <file>` and run `./dynamics-lab` in the extracted folder.

To check the download first, put the `.sha256` file beside it and run
`sha256sum -c <file>.sha256`. Keeping the computer awake during renders does not
work on Linux yet.

## Help and community

Need help or have a question? Join the
[Discord server](https://discord.gg/8zNyXcF5xv) and ask there.

## Gallery

Every image below was rendered by Dynamics Lab at 1280x720, with no retouching.
The complete settings are in [docs/gallery/gallery.json](docs/gallery/gallery.json).
"AA" is the number of antialiasing samples per axis.

| | |
|---|---|
| <img src="docs/gallery/minibrot.png" alt="Period-3 minibrot with cyan and gold filaments"><br>**Period-3 minibrot**<br>Center `-1.7548776662466927 + 0i`<br>Span `0.12`, 1,600 iterations, AA 3<br>Custom five-stop gradient, relief 0.2, edges 0.1 | <img src="docs/gallery/seahorse.png" alt="Minibrot surrounded by multicolored spirals"><br>**Seahorse valley minibrot**<br>Center `-0.743643887037151 + 0.131825904205330i`<br>Span `2e-5`, 6,000 iterations, AA 3<br>Carnival palette, relief 0.5, edges 0.3 |
| <img src="docs/gallery/deep-zoom.png" alt="Branching three-armed filament at a span of 1e-50"><br>**Deep zoom, span 1e-50**<br>Center near `-0.10109636384562 + 0.95628651080914i` (64 decimals in the file)<br>Span `1e-50`, 20,000 iterations, AA 2<br>Aurora palette, relief 0.4, edges 0.2 | <img src="docs/gallery/julia.png" alt="Julia set with paired spiral arms"><br>**Julia set**<br>c = `-0.8 + 0.156i`, centered on 0<br>Span `3.4`, 3,000 iterations, AA 3<br>Ocean palette, relief 0.3, edges 0.2 |
| <img src="docs/gallery/mandelbulb.png" alt="Blue-gray Mandelbulb surface"><br>**Mandelbulb**<br>Power 8, 10 iterations, up to 300 ray steps<br>Eye `(1.7, 1.5, 2.1)`, target `(0, 0, 0)`, 50° field of view<br>Shadows on, fog 0.004, AA 2 | <img src="docs/gallery/mandelbox.png" alt="Cube-shaped Mandelbox with eroded edges"><br>**Mandelbox**<br>Scale -1.5, 14 iterations, up to 300 ray steps<br>Eye `(4.2, 4.6, 7.6)`, target `(0, 0, 0)`, 50° field of view<br>Shadows on, fog 0.002, AA 2 |
| <img src="docs/gallery/nebulabrot.png" alt="Glowing orbit-density image of the Mandelbrot set"><br>**Nebulabrot**<br>Red/green/blue limits 5,000 / 500 / 50, minimum 20<br>60 million samples, seed 1, exposure 1.0, gamma 0.5<br>Rotated, view center `(0, 0.45)`, span `5.6` | <img src="docs/gallery/lyapunov.png" alt="Blue and yellow Markus-Lyapunov fractal"><br>**Markus-Lyapunov, "Zircon City"**<br>Sequence `BBBBBBAAAAAA`, 200 warm-up + 1,000 iterations<br>Center `(2.95, 3.74)`, span `0.9`<br>Contrast 1.5, AA 2 |

To render the set again after building (this overwrites the images in
`docs/gallery`):

```sh
cargo run --release --locked -- --render docs/gallery/gallery.json --headless
```

See [render task files](docs/render-tasks.md) for the format.

## Build and run

Install Rust 1.95 or newer (edition 2024). Keep Cargo.lock for reproducible
dependency resolution. On Windows use the MSVC toolchain and a Visual Studio
developer terminal with the C++ build tools and Windows SDK (`rc.exe`) on PATH.
The resource compiler embeds the Windows app icon.

```sh
cargo build --release --locked
cargo run --release --locked
cargo test --release --locked
```

Windows convenience commands are `build.bat`, `run.bat`, and `test.bat`.
They optionally load a Git-ignored `local-env.bat` for a custom local toolchain.
`package.bat` builds the self-contained release zip in `dist`, along with draft
release notes from [the template](docs/release-notes-template.md).
On Debian or Ubuntu, install `build-essential`, `pkg-config` and `libasound2-dev`
first. `./package.sh` builds the Linux archive the same way; run it on Ubuntu 22.04,
because the program needs a glibc at least as new as the build machine's.
macOS builds have not been tested.

FFmpeg is an optional external executable on PATH for video encoding and
non-WAV audio decoding. It is not bundled; users supply their own licensed
installation and media. PNG rendering does not need it,
but four video export tests in `cargo test` do.

Runtime exports, preferences, and cache files use the current user's data
folder (`%LOCALAPPDATA%\DynamicsLab` on Windows, `~/.local/share/dynamics-lab`
on Linux). Set `DYNAMICS_LAB_DATA_DIR`
to an absolute path to override it. Existing local research exports and
preferences are left in place; import a saved setup or copy the desired
settings into the new data folder when migrating.

## Documentation

- [User guide and feature notes](docs/USER_GUIDE.md)
- [Recorded validation](docs/VALIDATION.md)
- [Release audit and remaining checks](RELEASE_AUDIT.md)
- [Mathematical credits](CREDITS.md)
- [AI assistance disclosure](AI_DISCLOSURE.md)
- [Third-party licenses and notices](THIRD_PARTY_NOTICES.md)
- [Contribution terms](CONTRIBUTING.md)
- [Making a release](docs/releasing.md)

The public repository contains this Rust application. Separate Python research,
reference checkouts, personal audio, machine configuration, and local exports
are not part of it. Historical feature notes may refer to local validation
artifacts that are not distributed.

## License

Copyright (c) 2026 Dynamics Lab contributors.

Original project code, documentation, and the app-rendered icon and gallery images are available
under **MIT OR Apache-2.0**, at your option. See [MIT](LICENSE-MIT) and
[Apache-2.0](LICENSE-APACHE). Third-party components and bundled fonts retain
their own licenses and notices; they are not relicensed by this choice.
