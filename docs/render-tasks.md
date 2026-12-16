# Render task files

A render task file is a JSON file that lists renders to make, such as zoom videos, stills, timeline videos and PNG sequences. You can write it outside the editor, by hand or with a script. Bring it to the app (or a render machine) and it renders every task, one after another.

An example covering all four types is in [`render-tasks-example.json`](render-tasks-example.json).

## Running a task file

| Where | How |
|---|---|
| Editor | **File → Render tasks from file…**: paste the path and press **Queue**. The window shows the running job, the queue (✕ removes a task) and a history. **Write an example task file…** saves a starter file. |
| Terminal | `dynamics-lab --render tasks.json` |
| Terminal, follow progress | `dynamics-lab --render tasks.json --wait` |
| Terminal, no window | `dynamics-lab --render tasks.json --headless` |
| MCP / scripts | tool `render_tasks` with `{"action":"queue","path":"…"}`. Other actions: `status`, `clear`, `example`. |

**No stray copies of the app.** `--render` first checks whether an app is already open and listening for remote control (MCP on). If one is, the file is handed to that app and the command returns at once; with `--wait` it reports progress until the queue is empty. Only when no such app is running does it render in the terminal itself, without a window, and exit when finished. Either way the command never leaves a second app running.

**Checked before anything starts.** Every task is checked when the file is loaded. A mistake in task 7 is reported as `task 7: …` (or by the task's name) and **nothing** from the file is queued, so you never end up with tasks 1–6 half-rendered.

The renders are ordinary restartable render jobs. They write lossless checkpoints, can be paused and resumed, can be shared with farm helpers, and each one writes a `*.frames.jsonl` diagnostics file next to its output.

## Calling the running app from a terminal

`dynamics-lab --send TOOL JSON` calls any remote-control (MCP) tool in the running app and prints the JSON result. `JSON` can be `@file.json`.

```bash
dynamics-lab --send render_tasks @status.json
```

Examples of what you can call this way:
- `dive` (with every option of the Dive tool)
- `set_view`
- `render_png`
- `timeline`
- `get_state`

If no app is listening, `--send` fails with a clear message instead of starting one.

The app signals that it is listening by updating a heartbeat file (`viewer.alive` in its control folder) about once a second while MCP is on. To turn MCP on, launch with `--mcp` or switch it on in **Workspace → Remote control (MCP)**.

## File format

```json
{
  "output_dir": "renders",
  "project": "optional-start.mdyn.json",
  "tasks": [ { … }, { … } ]
}
```

| Top-level field | Meaning |
|---|---|
| `output_dir` | Folder for relative `output` paths, itself relative to the task file. Defaults to the task file's folder. |
| `project` | Optional project (`.mdyn.json`) or configuration file to start from, instead of the editor's current panels and timeline. When rendering headless, without it every task starts from the default view. |
| `tasks` | The renders, in order. |

### Fields of a task

| Field | Types | Meaning |
|---|---|---|
| `name` | all | Label shown in the queue and in error messages. Defaults to "task N". |
| `type` | all | `zoom`, `still`, `timeline` or `sequence`. |
| `output` | all | Output file or folder. The extension is set for you: `.mp4` for zoom and timeline, `.png` for still, a folder for sequence. |
| `size` | all | `[width, height]` in pixels. Default `[1920, 1080]`. Videos need even sizes. |
| `panel` | all | Which panel's view to start from (0-based). Default: the active panel. |
| `view` | all | Patch merged into that panel's view. Any view field can be set: `settings` (source, parameters), `detail` (pixel image), `visual`, `transform`, … |
| `detail` | all | Patch merged into the view's `detail` (pixel-image settings: palette, iterations, relief, …). |
| `center` | all | `["re", "im"]` as decimal strings, so deep coordinates keep full precision. |
| `span` | all | Width of the view in plane units (e.g. `3.5` shows the whole Mandelbrot set). |
| `iterations` | all | Iteration cap. |
| `auto_iterations` | all | Raise the cap automatically while zooming deeper. |
| `supersample` | all | Antialiasing samples per axis, 1–8. 1 = no antialiasing. |
| `project` | all | Render from this project / configuration file instead of the base state. |
| `target` | zoom, sequence | `["re", "im"]` point to zoom into. Default: `center`. |
| `zoom` | zoom, sequence | Zoom factor in scientific notation: `"1e12"`, `"2.5e300"`, `"10^50"`. |
| `target_span` | zoom, sequence | Alternative to `zoom`: the final width. |
| `seconds`, `fps` | zoom, sequence, timeline | Length and frame rate. Defaults: 10 s at 30 fps. |
| `panels` | still, timeline | Panels rendered side by side, e.g. `[0, 2]`. A still defaults to its own panel; a timeline defaults to all panels. |
| `layout` | still, timeline | `true` = render the grid as arranged in the editor. |
| `frames` | timeline | `[first, last]` frame range, inclusive. Default: the whole timeline (with `keyframes`, it ends at the last keyframe unless `timeline.end` is set). |
| `timeline` | timeline | Patch merged into the timeline (`fps`, `end`, `interpolate`, `audio`, …). |
| `keyframes` | timeline | Replaces the keyframes: `[{"frame": N, "views": [patch for panel 0, patch for panel 1, …]}]`. Each patch is merged into that panel's base view; panels without a patch keep it unchanged. |

### Types

- **zoom**: an MP4 that zooms at constant speed from `center`/`span` into `target`, by `zoom` (or down to `target_span`). It needs a Mandelbrot or Julia view; the pixel image is switched on for you.
- **sequence**: the same zoom, written as numbered lossless PNG frames with per-frame metadata, for compositing or your own encoder.
- **still**: one PNG of the view (or `panels` / `layout`).
- **timeline**: an MP4 of a keyframed animation. It uses the editor's (or `project`'s) timeline, or the `keyframes` you give, with the song and audio modulators when the timeline has them.

### Tips

- Write coordinates as strings. `"-0.743643887037158704752191506114774"` keeps every digit, but a JSON number would be cut to about 16 digits.
- Draft a zoom first with `"supersample": 1`, a small `size` and few `seconds`. Then raise them for the final render.
- To reproduce something you set up in the editor, save the project and point `project` at it. Then patch only what changes.
