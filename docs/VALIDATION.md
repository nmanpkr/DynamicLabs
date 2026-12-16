# Disk cache validation ? 2026-10-24

73 Rust tests pass, with no failures or ignored tests. New coverage verifies exact lossless disk round trips, reopen/reuse through RAM, corrupt data and stale renderer rejection, age/all cleanup preserving unrelated files, partial-write cleanup, disk quota eviction, cancellation, default persistent retention, temporary-session cleanup, and RAM eviction favoring the playhead and nearby frames. UI smoke coverage includes File Settings. Full-quality cache planning and prior image-quality tests remain enabled.

# Quality and multi-panel validation — 2026-10-24

68 Rust tests pass; 0 fail and 0 are ignored. This includes the pre-existing layout, multi-panel, bookmark, free-flight, undo, render and MCP suite, plus:

- Dense cached pixels exactly match a direct selected-size/AA render. A different quality stored in keys cannot silently override current preview quality. Cache planning preserves requested dimensions and rejects a RAM overrun explicitly.
- Antialiasing changes the image, uses linear-light averaging (black/white midpoint = sRGB 188), and is deterministic across worker counts. Diagnostic highlighting changes unresolved colours without changing unresolved counts. Existing escape count tests remain unchanged.
- A saved-region audit at span 2.86218930272993e-11: 200/6144 samples unresolved at cap 1200, 0/6144 at 4800, and 0/98304 at 4800 with 4×4 AA. Outputs in exports/quality-audit.
- Exact-coordinate pixel inspection returns the known c=1 escape count (3) and a positive exterior distance estimate.
- The formerly ignored big-number test passes after increasing decimal guard places and constructing the intended 1e-150 test literal instead of the previous incorrectly counted 1e-146 literal. Perturbation rendering itself has not been implemented.

Independent mpmath audit rerun at 100 decimal digits: 24 samples, span 1e-18, cap 8000; zero stopping mismatches, maximum relative terminal squared-norm difference 1.73e-16. This remains a sampled finite-iteration check, not a global numerical certification.

Live verification: a copy of the autosaved single dense-panel workspace was opened with Fine (1120), 2×2 AA and cap 4800, with MCP enabled. MCP get_state confirmed those settings. MCP final PNG at 640×480 / 4×4 AA completed and was visually inspected (exports/quality-review.png). The original autosave was copied to before-quality-workspace.json before changes. Only a background legacy MCP bridge was running at relaunch; no native viewer window or unsaved live workspace was terminated. No mouse/keyboard automation or screen capture was used. New strip/grid interactions were covered by existing headless tests, not manually exercised on the desktop. The complete 1001-frame cache was not rendered.

Earlier validation history follows.
## Interface redesign validation — 2026-10-24

54 Rust tests pass (37 before; 17 added). New tests cover: free-flight geometry (camera/world inverse, eye fixed while looking, W along the view direction, D strafes right, pitch limit without snapping old cameras), keyboard focus blocking flight keys, mode fallbacks and large-jump rejection, zoom toward the cursor, entering perspective without a jump in centre or scale, undo/redo grouping and non-recording of timeline scrubbing, preference persistence and sanitising, bookmark persistence/order/rename/delete with a 31-digit dense centre returned exactly into either panel, bookmark transitions ending exactly on the target, command-palette search, split/single layout geometry, free flight leaving source settings untouched, background final-quality PNG at the requested size for a point panel plus a dense panel, the four new MCP tools, every icon glyph existing in egui's bundled fonts, and a UI smoke test that cycles focus mode, palette, dialogs, all inspector sections, bookmarks tab, free flight and a dense panel (including a regression check that idle frames never toggle the palette). Existing mapping, projection, timeline, cache, PNG and MP4 tests are unchanged and pass; the original-magnitude mapping test still checks all 25,600 points.

Live check through the MCP stdio bridge (`desktop/mcp-redesign-check.ps1`, no desktop input automation), on a copy of the last saved workspace (`spatial-dimensions-demo.json` copied to `before-redesign.json` and `redesign-workspace.json`): 14 tools listed; layout single/split and active panel; frame 30 reported Keyed and frame 15 Interpolated; workspace and panel bookmarks saved; free flight moved the eye exactly 0.35 × focus distance and looking kept the eye fixed; returning to the panel bookmark restored the camera exactly; undo changed the camera and redo restored it; PNG of both panels rendered; final setup saved. Report: `desktop/exports/redesign-mcp-verification.json`.

Problems found by inspecting window captures and fixed: (1) idle frames toggled the command palette, which ghosted it over the left viewport and disrupted input; (2) on a Windows light theme egui substituted its light style, making controls washed out — the studio style is now installed for both themes; (3) slider rails and checkbox boxes lacked contrast; (4) the default window was taller than a 1080p work area. Windows PowerShell adds a byte-order mark to redirected stdin, so the stdio bridge now ignores a leading BOM.

Builds are staged in `.cache/rust-studio` because MCP bridge processes started by another client held `.cache/rust-flight`. An earlier test wrote to `exports/mandelbulb-orbit-setup.json`; it now writes under `test-smoke`. The baseline run at the start of this work had already regenerated that file with the same deterministic test setup.

## Deep zoom and flight validation

30 Rust tests pass, including distinct neighboring coordinates below binary64 spacing, known escape cases, cancellation, deterministic rendering, target-anchored flight endpoints, perspective depth/clipping, real PNG/JSON still and sequence output, and headless UI construction. Existing original Mandelbrot mapping and surface topology tests remain in the suite.

`verify_detail.py` independently recomputed 24 double-double input samples at span 1e-18 and an 8000-iteration cap using mpmath at 100 decimal digits. There were zero stopping-iteration mismatches; maximum relative terminal squared-norm difference was 1.73e-16. This is a scoped sample audit, not a global accuracy guarantee. Inputs and report are in `desktop/exports/detail-validation/`. A dense preview was generated and inspected. No native UI interaction or desktop automation was performed; the running viewer was left untouched.

The release binary is staged in `.cache/rust-flight/release/dynamics-lab.exe`. PNG sequences are supported, not encoded video. Dense precision is approximately 30 digits, rendering is CPU-based, and black means unresolved at the cap. Geometry flight needs resampling for additional detail; cropped volume meshes can have open boundaries.
# First viewer validation — 2026-10-23

## N-D to 3D projection update

22 tests passed. New analytic tests check contributions from each hidden coordinate in a weighted projection, exact XYZ preservation at zero influence, a known 4D perspective result, and clipping at the perspective pole. An end-to-end dataset check verifies that entering 4D changes the original Mandelbrot geometry, returning to 3D restores it exactly, and constant fields add no normalized variation. Configuration serialization and the headless UI smoke test cover the projection settings and open 9D workbench.

Selecting 4D+ initializes weighted mixing and standardized extra fields; existing configurations retain their previous coordinate projection until changed. Available varying fields are prioritized by the UI. Modes and explicit equations are saved/exported. Release build is staged under `.cache/rust-projection`, with run.bat updated. The existing viewer process was left running; no desktop automation or relaunch was performed. Native interaction of the new controls has not been manually tested.

## Original mapping regression diagnosis

The preserved `pre-visual-update-original.json` and `experiment.json` both identify left-panel axes `[0,1,4]` = `[input.re,input.im,magnitude]`, unit scales, 160 resolution and 180 iterations. This establishes that the subsequently supplied `[2,3,1]` output cloud was not a restoration of the original visualization. Earlier claims treating those two mappings as the same view were incorrect; the output-coordinate audit below did not test that claim.

The restored preset uses the original axes/sampling/camera; output mapping is now explicitly experimental. A new regression checks all 25,600 original projected points against `[Re(c),Im(c),|z_stop|]` and verifies that disabling the 3D camera yields exactly `[Re(c),Im(c),0]`. 18 tests passed. The preserved configuration is available as `desktop/exports/mandelbrot-original-restored.json`. Builds use a separate `.cache/rust-restored` target, leaving the running viewer untouched. No UI control or process restart was used for this correction.

## Independent stopped-orbit coordinate audit

17 tests passed. The audit generated both the earlier 160-resolution / 180-iteration dataset and the current 240 / 240 dataset. All 83,200 projected coordinates exactly matched the selected embedding `[output.re, output.im, input.im]` at unit scale. A separately implemented Python/mppmath recurrence recomputed 128 stratified samples from each dataset at 80 decimal digits, using the exact represented binary64 inputs. Across these 256 samples there were zero escape-status or stopping-iteration mismatches; maximum output difference was approximately `4.29e-13` (older settings) and `6.22e-14` (current settings).

This historical comparison used separate research tools and artifacts that are not included in this Rust repository. It is a sampled numerical audit of stopped orbits and field projection, not certification of set membership, all trajectories, pixels or the interpretation of visual lobes.

## Mandelbrot preset correction

**16 tests passed, 0 failed**, including a regression starting with Mandelbulb sampling and a stale Z scale of `1/14`. It verifies the folded preset restores unit XYZ scale, 240 resolution / iterations, and a clean transform while preserving the background. The classic preset is checked for 2D mode and iteration coloring. Source selection resets Mandelbrot sampling; axis field changes clear the corresponding scale/translation.

Release build succeeded as `dynamics-lab.exe`; `run.bat` points to it. No computer-control actions, process interruptions or application launches were used for this update. Three JSON configurations were supplied for the existing viewer. Native UI validation of the new quick-view buttons has not been performed.

## Mandelbulb, lighting and interaction update

- Release build completed; **15 tests passed, 0 failed**. Added finite-iteration Mandelbulb interior/exterior checks, closed shared-edge mesh validation, depth order independence with opaque overlapping triangles and a hidden point, quick-drag event handling, and PNG/OBJ export checks. The RGB popup is included in the headless UI smoke test.
- Native view rendered a power-8 Mandelbulb from a 64³ sample volume (14 iterations), with 46,600 shared surface vertices. The final drag test visibly changed the mesh orientation and lighting. The first test exposed a quick-drag failure; the final renderer processes press/move/release events even when they arrive in one frame.
- Clicking **4D** directly in View changed the panel status to `4D -> 3D` without touching the sidebar camera checkbox. Opening the background swatch displayed the continuous picker, RGB sliders and preset swatches. Selecting black changed the left background while the right stayed unchanged.
- Unchecking **Fill surfaces** restored Draw points and visibly rendered the Mandelbulb as a dot cloud. Curves and original complex-plane sources remain available.
- The user's preceding live experiment was saved and retained as `desktop/exports/before-mandelbulb-experiment.json`. The preceding preserved file was also copied to `pre-visual-update-original.json`. The final executable remains open with the Mandelbulb and Lissajous example.
- Representative native captures in ignored exports: `final-mandelbulb-rotated.png`, `mandelbulb-dot-cloud.png`, `rgb-preset-applied.png`, `view-4d-verified.png`. WindowCapture was used after normal Windows Graphics Capture timed out.
- Finite-resolution occupancy meshing and CPU depth rasterization are exploratory approximations, not exact fractal boundaries. Geometry is rendered via wgpu UI textures; a custom GPU fractal shader remains future work.

## File / View update

`desktop\test.bat`: **10 passed, 0 failed** after adding menus, per-panel RGB backgrounds, line/grid topology, filled faces and 1D–9D projection. New checks exercise a known 4D rotation, 1D coordinate suppression, camera fitting after yaw/pitch, exact grid triangle counts, prevention of row-wrap and logistic parameter connections, escape-seam rejection, absence of faces for curves, background serialization and old-schema migration. Export smoke tests now write only into their own test directory.

The old live experiment was saved to `desktop/exports/pre-visual-update-experiment.json` before closing and rebuilding. The rebuilt executable was opened with that configuration. Native window captures confirmed File/View menus, the complete View control list, and the filled Mandelbrot escape-height preset. The right panel now computes its edited ZetaPath source rather than retaining the previously stale quadratic orbit. Windows Graphics Capture timed out; the user-configured WindowCapture utility captured readable pixels instead.

The original milestones below remain historical validation of the first build.

- Release build succeeded using Rust 1.99.0 and the VS 2022 toolchain from a Visual Studio 2022 developer environment. eframe 0.36.2 uses the wgpu renderer.
- `desktop\test.bat`: 5 passed, 0 failed. Covers known zeta values including the first nontrivial zero, explicit pole handling, escaped/unresolved quadratic trajectories, retained source fields through transformations, all eight sources, JSON save/load, CSV/SVG/metadata export, refusal to export changed settings, and a headless egui render.
- Native executable launched successfully, remained responsive, and its captured window was visually inspected. Mandelbrot and 3D Lissajous geometry rendered in the two panels. This is a launch/render smoke check, not exhaustive manual testing of every gesture.
- A 16-point exported zeta path at real coordinate 0.5 and imaginary coordinates -1.5 through 1.5 was checked through the existing Python `zeta_path` backend at 80 decimal digits. Largest absolute difference: `7.20701197367156e-15`. This validates that sample only; it is not a global error bound or mathematical certification.
- This historical cross-check used separate research tooling, which is not included or required by this Rust repository.
- Final build was rebuilt after the UI and export-safety fixes and reopened. Generated smoke artifacts live in ignored `desktop/exports/`.

Functional versus planned features and numerical limits are listed in `desktop/README.md`.

Mandelbulb selection update: 31 tests pass. The new orbit test verifies the selected XYZ parameter, the second iterate against the shared surface iteration map, power sensitivity and escape agreement. Native double-click interaction has not been automated.


Launch/MCP update: 33 Rust tests pass. Tests cover recursive CLI view overrides, invalid arguments, transactional rejection of invalid projections, saved setup restoration and the same command handlers used by MCP. The local bridge uses MCP 2025-03-26 stdio framing and a workspace file queue. Live stdio bridge verification is recorded separately after launching the new viewer. Exact unsaved cameras from the preceding build were unavailable; the restored bulb/orbit configuration uses fitted cameras.

Live verification succeeded after relaunch: stdio initialize negotiated 2025-03-26, tools/list returned all six controls, get_state confirmed Mandelbulb / MandelbulbOrbit with 46600 / 9 computed samples and right panel active, and set_view successfully applied a point-cloud appearance command. Transcript: desktop/exports/test-smoke/mcp-live.jsonl. No desktop input automation was used.


Timeline/render update: 36 Rust tests pass, including left/right/combined PNG dimensions, dense preview capture, keyframe interpolation endpoints and held field/boolean switches, disabled interpolation, duplicate-key rejection, real H.264 MP4 encoding via FFmpeg and cancellation preserving an existing destination. Timeline and key views are validated on configuration load and MCP mutations. Scrubbing queues regeneration of the latest selected frame if an older generation is still busy. Source changes during timeline playback preserve keyed cameras. No computer input automation was used.

Visual timeline/cache update: 37 tests pass. The added test checks that an intermediate 3D?4D projection equals the expected interpolation of endpoint projected coordinates, validates resuming a saved interpolated frame, builds cached preview frames and checks dimensions, and verifies that scrubbing retains cache identity while key edits invalidate it. Normal unchanged 3D scenes reuse depth textures. Full MP4 encoding remains independent of preview cache quality.

Live MCP demonstration completed: keys at frames 0/30/60, both panels in 3D/4D/5D respectively, all 61 previews cached, 61-frame 1280x480 H.264 MP4 at 24 FPS rendered successfully. FFmpeg decoded all frames (2.54 seconds); an extracted intermediate frame was visually inspected. Configuration and verification report: spatial-dimensions-demo.json and spatial-demo-verification.json in desktop/exports. Viewer was relaunched and MCP used for all setup, keyframing, caching and rendering; no computer input automation was used. The preceding viewer had closed, so its last saved bulb/orbit configuration was used as the starting point.
