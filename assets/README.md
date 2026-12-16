# Application icon

`app-icon.png` is an original period-3 Mandelbrot minibrot rendered by Dynamics
Lab itself through its `render_png` MCP tool (final quality, 1024 x 1024,
3 x supersampling). No external artwork or standalone fractal renderer is used.
`icon-view.json` contains the panel patch used for the render. Apply it with
`set_view` and export panel 0 with `render_png` at the settings above.
To package the exported PNG into Windows icon sizes:

```
powershell -File assets/package_icon.ps1
```

The 1024px PNG is shared by the editor and detached windows. `app-icon.ico`
contains downsampled 16, 20, 24, 32, 40, 48, 64, 128 and 256px
images. `../build.rs` compiles `app.rc` with the Windows SDK resource compiler
and links the icon into the Windows executable for Explorer and taskbar use.
Use `build.bat` from a Visual Studio developer prompt with `rc.exe` on PATH.
Other platforms skip the Windows resource step.

Rebuild and relaunch to see the new icon. Existing pinned Windows shortcuts may
retain a cached icon; unpin and re-pin the rebuilt executable if necessary.
