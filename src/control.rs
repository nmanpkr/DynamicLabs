use super::*;
use render_png::Target;
use serde_json::{Value, json};
use std::io::{BufRead, Write};

pub fn directory() -> PathBuf {
    storage::cache_dir().join("viewer-mcp")
}
/// Heartbeat the app writes while it listens for control requests.
fn alive_path() -> PathBuf {
    directory().join("viewer.alive")
}
/// Whether an app with control (MCP) on is running and answering right now.
pub fn running() -> bool {
    fs::metadata(alive_path()).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a.as_secs_f64() < 3.)
}
/// Call one control tool in the running app (the same channel the MCP bridge uses).
pub fn send(tool: &str, args: &Value) -> Result<Value, String> {
    if !running() {
        return Err("No running Dynamics Lab with control (MCP) on: open the app with --mcp, or turn MCP on in Workspace".into());
    }
    let dir = directory();
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let path = dir.join(format!("cli-{}-{stamp}.request", std::process::id()));
    let tmp = path.with_extension("tmp");
    let answer = path.with_extension("response");
    fs::write(&tmp, json!({"name":tool,"arguments":args}).to_string()).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    for _ in 0..300 {
        if let Ok(bytes) = fs::read(&answer) {
            let _ = fs::remove_file(&answer);
            let v: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            let text = v["content"][0]["text"].as_str().unwrap_or_default();
            if v["isError"] == true {
                return Err(text.to_string());
            }
            return Ok(serde_json::from_str(text).unwrap_or(Value::String(text.into())));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = fs::remove_file(&path);
    Err("The running app did not answer within 30 seconds".into())
}
pub fn client_config() -> Value {
    json!({"mcpServers":{"dynamics-lab":{"command":std::env::current_exe().unwrap_or_default(),"args":["--mcp-stdio"]}}})
}
fn read_patch(value: &str) -> Result<Value, String> {
    let text = if let Some(path) = value.strip_prefix('@') {
        fs::read_to_string(path).map_err(|e| e.to_string())?
    } else {
        value.to_string()
    };
    let patch: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if !patch.is_object() {
        return Err("View override must be a JSON object".into());
    }
    Ok(patch)
}
fn parse_preset(s: &str) -> Option<(usize, usize)> {
    if let Some(p) = layout::PRESETS.iter().find(|p| p.0 == s) {
        return Some((p.1, p.2));
    }
    let (c, r) = s.split_once(['x', 'X', '×'])?;
    Some((c.trim().parse().ok()?, r.trim().parse().ok()?))
}
pub fn startup(app: &mut App, args: &[String]) -> Result<(), String> {
    let mut i = 0;
    while i < args.len() {
        let flag = &args[i];
        match flag.as_str() {
            "--mcp" => {
                app.mcp_enabled = true;
                fs::create_dir_all(directory()).map_err(|e| e.to_string())?;
            }
            "--fit" => {
                for p in &mut app.panels {
                    p.fit_pending = true;
                }
            }
            "--project" | "--config" | "--left" | "--right" | "--active" | "--panel" | "--layout" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| format!("Missing value for {flag}"))?;
                match flag.as_str() {
                    "--project" => app.open_project(PathBuf::from(value))?,
                    "--config" => {
                        app.path = value.clone();
                        app.load()?;
                    }
                    "--active" => {
                        app.active = match value.as_str() {
                            "left" => 0,
                            "right" => 1,
                            n => n.parse::<usize>().map_err(
                                |_| "active must be left, right or a panel number (0-based)",
                            )?,
                        };
                        if app.active >= app.panel_count() {
                            return Err(format!("There is no panel {}", app.active));
                        }
                    }
                    "--layout" => {
                        let (c, r) = parse_preset(value)
                            .ok_or("layout must be a preset (1, 2, 2v, 3, 4, 6, 8) or COLSxROWS")?;
                        let n = app.panel_count();
                        app.experiment.layout.resize(c, r, n);
                    }
                    "--panel" => {
                        // --panel N JSON: merge into panel N, creating panels up to N if needed.
                        i += 1;
                        let index: usize = value
                            .parse()
                            .map_err(|_| "--panel needs a number then a JSON patch")?;
                        let patch = read_patch(args.get(i).ok_or("--panel needs a JSON patch")?)?;
                        apply_startup_patch(app, index, &patch)?;
                    }
                    _ => {
                        let index = if flag == "--left" { 0 } else { 1 };
                        apply_startup_patch(app, index, &read_patch(value)?)?;
                    }
                }
            }
            _ => return Err(format!("Unknown argument {flag}")),
        }
        i += 1;
    }
    validate(&app.experiment)
}
fn apply_startup_patch(app: &mut App, index: usize, patch: &Value) -> Result<(), String> {
    if index >= MAX_PANELS {
        return Err(format!("At most {MAX_PANELS} panels"));
    }
    while app.panel_count() <= index {
        let n = app.panel_count();
        app.add_panel(View::default(), String::new(), None)?;
        app.experiment.layout.reveal(n, n + 1);
    }
    let mut view = serde_json::to_value(&app.experiment.views[index]).unwrap();
    merge(&mut view, patch);
    app.experiment.views[index] = serde_json::from_value(view).map_err(|e| e.to_string())?;
    Ok(())
}
pub fn validate(e: &Experiment) -> Result<(), String> {
    validate_views(e)?;
    e.timeline.validate()?;
    if e.timeline
        .keys
        .first()
        .is_some_and(|k| k.views.len() != e.views.len())
    {
        return Err("Timeline keyframes must hold one view per panel".into());
    }
    Ok(())
}
pub fn validate_views(e: &Experiment) -> Result<(), String> {
    if e.schema != 1 {
        return Err("Unsupported schema".into());
    }
    if e.views.is_empty() || e.views.len() > MAX_PANELS {
        return Err(format!("A workspace has 1 to {MAX_PANELS} panels"));
    }
    e.views.iter().try_for_each(validate_view)
}
pub fn validate_view(v: &View) -> Result<(), String> {
    v.settings.validate()?;
    v.detail.validate()?;
    if !v.visual.validate()
        || v.transform
            .axes
            .iter()
            .chain([&v.transform.color])
            .any(|x| *x >= FIELDS.len())
        || !v
            .transform
            .scale
            .iter()
            .chain(v.transform.shift.iter())
            .chain(v.pan.iter())
            .chain([&v.transform.rotation, &v.yaw, &v.pitch, &v.zoom])
            .all(|x| x.is_finite())
        || v.zoom <= 0.
    {
        return Err("Invalid view projection".into());
    }
    Ok(())
}
pub fn merge(base: &mut Value, patch: &Value) {
    if let (Some(b), Some(p)) = (base.as_object_mut(), patch.as_object()) {
        for (k, v) in p {
            merge(b.entry(k.clone()).or_insert(Value::Null), v);
        }
    } else {
        *base = patch.clone();
    }
}
pub fn tools() -> Value {
    let panel = json!({"type":"integer","minimum":0,"description":"0-based panel index (see get_state.panels)"});
    let target = json!({"choice":{"type":"integer","minimum":0,"maximum":2,"description":"Legacy: 0 = panel 0, 1 = panel 1, 2 = panels 0 and 1 side by side"},"panels":{"type":"array","items":{"type":"integer","minimum":0},"description":"Panels side by side"},"layout":{"type":"boolean","description":"Render the visible grid as arranged"}});
    let mut png = target.clone();
    png["quality"] = json!({"type":"string","enum":["displayed","final"],"description":"displayed = what the viewport shows; final = recomputed in the background at width x height"});
    png["width"] = json!({"type":"integer","minimum":32,"maximum":4096});
    png["height"] = json!({"type":"integer","minimum":32,"maximum":4096});
    png["supersample"] = json!({"type":"integer","minimum":1,"maximum":8});
    png["file"] = json!({"type":"string","description":"File name inside exports"});
    let mut mp4 = target.clone();
    mp4["cancel"] = json!({"type":"boolean"});
    mp4["first"] = json!({"type":"integer","minimum":0});
    mp4["last"] = json!({"type":"integer","maximum":1200});
    mp4["width"] = json!({"type":"integer","minimum":32,"maximum":7680,"description":"Per panel for panel targets; overall for layout"});
    mp4["height"] = json!({"type":"integer","minimum":32,"maximum":4320});
    json!({"tools": [
        {"name":"get_state","description":"Read every panel's complete view, computed sources, layout, navigation, timeline and job status.","inputSchema":{"type":"object","properties":{}}},
        {"name":"discover","description":"Run the editor Discover search, inspect progress/results, cancel, try a known period-3 minibrot example, or go to a finding. f64 searches require true span >= 1e-11.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["status","start","cancel","example","go","target","dock","detach","timeline"]},"mode":{"type":"string","enum":["minibrots","julia"]},"grid":{"type":"integer","minimum":4,"maximum":64},"max_period":{"type":"integer","minimum":2,"maximum":5000},"index":{"type":"integer","minimum":0},"full_brot":{"type":"boolean"},"end":{"type":"integer","minimum":1,"maximum":1200}},"required":["action"]}},
        {"name":"project","description":"Get, save or open a full workspace project, or configure persistent render scratch storage. Saving needs an absolute path the first time. Opening never resumes jobs automatically.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["get","save","open","scratch"]},"path":{"type":"string"}},"required":["action"]}},
        {"name":"render_jobs","description":"List, pause, resume or open a saved render setup. options changes keep-awake and continuous editor follow during an active render.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["list","pause","resume","open_setup","options"]},"checkpoint":{"type":"string"},"keep_awake":{"type":"boolean"},"follow_editor":{"type":"boolean"}},"required":["action"]}},
        {"name":"cache_storage","description":"Configure persistent cache storage or start safe cleanup of marked viewer cache entries. Cleanup is asynchronous; poll get_state.cache_storage.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["get","configure","usage","clear_all","clear_older"]},"location":{"type":"string"},"enabled":{"type":"boolean"},"ram_mib":{"type":"integer","minimum":64,"maximum":4096},"disk_gib":{"type":"integer","minimum":1,"maximum":1024},"older_days":{"type":"integer","minimum":1,"maximum":36500},"on_close":{"type":"string","enum":["Keep","OlderThan","All"]},"automatic_temporary":{"type":"boolean"},"temporary_gib":{"type":"integer","minimum":1,"maximum":64}},"required":["action"]}},
        {"name":"cache_preview","description":"Build or clear a bounded timeline image cache for fast playback. Poll get_state for cache progress.","inputSchema":{"type":"object","properties":{"clear":{"type":"boolean"},"budget_mib":{"type":"integer","minimum":64,"maximum":4096}}}},
        {"name":"render_mp4","description":"Render or cancel an asynchronous timeline MP4 in workspace exports. Target: panels side by side or the arranged layout. Poll get_state for progress.","inputSchema":{"type":"object","properties":mp4}},
        {"name":"timeline","description":"Scrub, set/delete a keyframe, play/pause, or configure timeline end, fps and interpolation. Keyframes capture every panel.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["scrub","key","delete","play","pause","configure"]},"frame":{"type":"integer","minimum":0,"maximum":1200},"end":{"type":"integer","minimum":1,"maximum":1200},"fps":{"type":"integer","minimum":1,"maximum":120},"interpolate":{"type":"boolean"}},"required":["action"]}},
        {"name":"render_png","description":"Save a PNG in workspace exports: panels side by side or the arranged layout, as displayed or at final quality.","inputSchema":{"type":"object","properties":png}},
        {"name":"set_view","description":"Merge any view settings, transform, visual, detail or camera fields into a panel; generate optionally.","inputSchema":{"type":"object","properties":{"panel":panel,"patch":{"type":"object"},"generate":{"type":"boolean"}},"required":["panel","patch"]}},
        {"name":"generate","description":"Generate current source settings on a panel.","inputSchema":{"type":"object","properties":{"panel":panel},"required":["panel"]}},
        {"name":"fit","description":"Fit a panel camera to computed data.","inputSchema":{"type":"object","properties":{"panel":panel},"required":["panel"]}},
        {"name":"audio","description":"Audio nodes: open/close the window, set the song (path), apply a modulator preset (name substring; replace=true clears existing chains), start a live colour preview with sound (preview) or stop it, or report status.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["open","close","song","preset","preview","stop","status"]},"path":{"type":"string"},"name":{"type":"string"},"replace":{"type":"boolean"},"live":{"type":"boolean","description":"preview: use system audio instead of the song"},"on_panel":{"type":"boolean","description":"preview: draw on the active panel"}},"required":["action"]}},
        {"name":"dive","description":"Dive tool on a pixel-image panel: zoom in by an exact factor in scientific notation, straight away or animated, towards the view centre or a given point. Every option of the in-app Dive pop-up. action start (default) applies; stop halts a running animated dive (quality restored); status reports it. An animated dive advances while the panel is shown in pixel-image mode.","inputSchema":{"type":"object","properties":{"panel":panel,"action":{"type":"string","enum":["start","stop","status","play","pause","seek","save","keep","discard"],"description":"start/stop a dive; play, pause, seek (frame), save (PNG frames + MP4 in exports), keep (move the panel to the frame shown; seek first to choose) or discard a cached dive"},"factor":{"type":"string","description":"zoom factor, e.g. \"1e12\", \"2.5e300\", \"10^50\"; below 1 (\"1e-3\") zooms out"},"animate":{"type":"boolean","description":"true = smooth zoom over seconds (default), false = jump"},"seconds":{"type":"number","description":"animation length, 0.5-600 (default 8)"},"quality":{"type":"string","enum":["quick","editor"],"description":"quick = no antialiasing and a small realtime preview while diving, restored afterwards (default); editor = keep the panel's settings"},"target":{"type":"array","items":{"type":"string"},"minItems":2,"maxItems":2,"description":"[re, im] decimal strings to dive towards (recentres first); omit for the view centre"},"auto_iterations":{"type":"boolean","description":"raise iterations as it goes deeper"},"select_tool":{"type":"boolean","description":"also select the Dive tool in the panel's toolbar so the pop-up shows"},"cache":{"type":"boolean","description":"animated dives: build every frame first in the background, then play/scrub/save (default false = live zoom)"},"fps":{"type":"integer","minimum":1,"maximum":120,"description":"cached dive frame rate (default 30)"},"gpu":{"type":"boolean","description":"build cached frames on the GPU (fast; needs free video memory). Default false = CPU"},"frame":{"type":"integer","minimum":0,"description":"seek: frame to show"}},"required":["panel"]}},
        {"name":"render_tasks","description":"Render task files (JSON list of zoom / still / timeline / sequence renders with outputs, zooms, views and keyframes; see action example). queue checks every task and queues them (rendered one after another); status reports the running job and queue; clear empties the queue; example returns a sample file.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["queue","status","clear","example"]},"path":{"type":"string","description":"queue: task file path"}},"required":["action"]}},
        {"name":"panel","description":"Panels and their views. new: add a panel copying `panel` (returns its index). view: show image | nodes | audio | content | storage | perf | network in `panel`. nodes_panel: break `panel`'s node pipeline out into its own panel. realtime: on/off (Time nodes follow a live clock). popout: true opens the panel in its own window, false docks it. example: load a node-pipeline example by name substring into `panel` (compiled, enabled). list_examples: names.","inputSchema":{"type":"object","properties":{"panel":panel,"action":{"type":"string","enum":["new","show","view","nodes_panel","realtime","popout","example","list_examples","as_nodes","formula"]},"view":{"type":"string"},"on":{"type":"boolean"},"name":{"type":"string"}},"required":["action"]}},
        {"name":"save_setup","description":"Save complete setup (panels, layout, timeline) to the viewer's current configuration path.","inputSchema":{"type":"object","properties":{}}},
        {"name":"export_view","description":"Export a panel's PNG, OBJ, CSV, SVG and provenance to the workspace exports directory.","inputSchema":{"type":"object","properties":{"panel":panel},"required":["panel"]}},
        {"name":"layout","description":"Arrange panels in a grid. preset: 1, 2, 2v, 3, 4, 6, 8 (or cols/rows up to 4x3); cells: panel index or null per cell (row-major); place: {panel, cell}; col_weights/row_weights; maximize: panel or null; active panel; focus mode; sidebar and timeline visibility. Panels not in a cell are kept, not deleted. Legacy mode single|split is accepted.","inputSchema":{"type":"object","properties":{"preset":{"type":"string"},"cols":{"type":"integer","minimum":1,"maximum":4},"rows":{"type":"integer","minimum":1,"maximum":3},"cells":{"type":"array"},"place":{"type":"object","properties":{"panel":{"type":"integer"},"cell":{"type":"integer"}}},"col_weights":{"type":"array","items":{"type":"number"}},"row_weights":{"type":"array","items":{"type":"number"}},"maximize":{"type":["integer","null"]},"mode":{"type":"string","enum":["single","split"]},"active":panel,"focus":{"type":"boolean"},"sidebar":{"type":"boolean"},"timeline":{"type":"boolean"}}}},
        {"name":"panels","description":"Manage panels. list | add (optional patch merged into a default view, name) | duplicate (panel) | remove (panel) | rename (panel, name) | show (panel: bring into the layout and make active) | editor (panel; open: false closes; zoom 0.3…2.5 sets the canvas zoom). New panels are placed in an empty cell or the grid grows.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["list","add","duplicate","remove","rename","show","editor"]},"panel":panel,"name":{"type":"string"},"patch":{"type":"object"},"open":{"type":"boolean"},"zoom":{"type":"number"}},"required":["action"]}},
        {"name":"navigation","description":"Camera navigation for a panel without mouse input. mode: orbit|pan|fly (fly switches to a perspective camera). action: fit|reset. move: [forward, right, up] in units of the focus distance (free flight). look: [yaw, pitch] radians around the eye (free flight) or the scene (orbit). zoom: multiply zoom. speed / look_sensitivity set flight preferences. Camera movement never resamples the source.","inputSchema":{"type":"object","properties":{"panel":panel,"mode":{"type":"string","enum":["orbit","pan","fly"]},"action":{"type":"string","enum":["fit","reset"]},"move":{"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3},"look":{"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2},"zoom":{"type":"number","exclusiveMinimum":0},"speed":{"type":"number"},"look_sensitivity":{"type":"number"}},"required":["panel"]}},
        {"name":"bookmarks","description":"Named return points. list | save (name, group, scope panel|workspace, panel) | apply (id, panel for panel-scope bookmarks, animate) | rename (id, name, group) | delete (id) | move (id, by). Panel bookmarks hold one complete view; workspace bookmarks hold every panel and the layout. Separate from timeline keyframes.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["list","save","apply","rename","delete","move"]},"id":{"type":"integer"},"name":{"type":"string"},"group":{"type":"string"},"scope":{"type":"string","enum":["panel","workspace"]},"panel":panel,"animate":{"type":"boolean"},"by":{"type":"integer"}},"required":["action"]}},
        {"name":"misiurewicz","description":"Find a Misiurewicz (preperiodic spiral/branch) point near a seed (default: the panel's dense centre) at arbitrary precision. preperiod/period force the type (else the smallest type within radius is detected). digits: coordinate precision. go: centre the panel's dense view on it. Returns c, type and the cycle multiplier λ (the view repeats every factor |λ| of zoom, rotated by arg λ).","inputSchema":{"type":"object","properties":{"panel":panel,"seed":{"type":"array","items":{"type":"string"},"minItems":2,"maxItems":2},"preperiod":{"type":"integer","minimum":1,"maximum":64},"period":{"type":"integer","minimum":1,"maximum":64},"digits":{"type":"integer","minimum":20,"maximum":20000},"radius":{"type":"number","exclusiveMinimum":0},"go":{"type":"boolean"}},"required":["panel"]}},
        {"name":"history","description":"Undo or redo the last change to panels, layout, views, cameras or timeline keys, or report history depth.","inputSchema":{"type":"object","properties":{"action":{"type":"string","enum":["undo","redo","status"]}},"required":["action"]}}
    ]})
}
fn bookmark_json(b: &bookmarks::Bookmark) -> Value {
    json!({"id":b.id,"name":b.name,"group":b.group,"scope":if b.scope == bookmarks::Scope::Panel {"panel"} else {"workspace"},"panels":b.views.len(),"captured_from":b.panel,"summary":b.summary(),"created":b.created,"thumbnail":b.thumbnail})
}
impl App {
    fn panel_arg(&self, args: &Value, key: &str) -> Result<usize, String> {
        args[key]
            .as_u64()
            .map(|x| x as usize)
            .filter(|x| *x < self.panel_count())
            .ok_or(format!(
                "{key} must be a panel index from 0 to {}",
                self.panel_count() - 1
            ))
    }
    fn target_arg(&self, args: &Value) -> Result<Target, String> {
        let t = if args["layout"].as_bool() == Some(true) {
            Target::Layout(self.experiment.layout.clone())
        } else if let Some(p) = args["panels"].as_array() {
            Target::Panels(
                p.iter()
                    .map(|x| {
                        x.as_u64()
                            .map(|x| x as usize)
                            .ok_or("panels must be integers")
                    })
                    .collect::<Result<_, _>>()?,
            )
        } else if let Some(c) = args["choice"].as_u64() {
            Target::from_choice(c as usize).ok_or("choice must be 0, 1 or 2")?
        } else {
            Target::Panels(vec![self.active])
        };
        t.validate(self.panel_count())?;
        Ok(t)
    }
    fn panels_json(&self) -> Vec<Value> {
        (0..self.panel_count())
            .map(|i| {
                let p = &self.panels[i];
                json!({"index":i,"name":self.panel_name(i),"source":self.experiment.views[i].settings.source,"visible":self.experiment.layout.visible().contains(&i),"computed":p.computed,"busy":p.receiver.is_some(),"samples":p.data.rows.len(),"selected":p.selected,"nav_mode":p.nav_mode,"editor_open":p.editor.open,"editor_zoom":p.editor.zoom,"effective_mode":nav::effective(p.nav_mode,&self.experiment.views[i]),"mouse_captured":p.nav.captured})
            })
            .collect()
    }
    pub fn control_call(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        if name == "discover" {
            match args["action"].as_str().unwrap_or("status") {
                "status" => {},
                "start" => {
                    if self.discovery_status()["busy"].as_bool() == Some(true) { return Err("A discovery run is already in progress".into()); }
                    if let Some(mode) = args["mode"].as_str() { self.discover.mode = match mode {"minibrots"=>discover::Mode::Minibrots,"julia"=>discover::Mode::JuliaLikeness,_=>return Err("Unknown discovery mode".into())}; }
                    if let Some(grid) = args["grid"].as_u64() { self.discover.grid = grid.clamp(4,64) as usize; }
                    if let Some(period) = args["max_period"].as_u64() { self.discover.max_period = period.clamp(2,5000) as usize; }
                    self.discover.open = true; self.start_discovery()?;
                }
                "dock" => { self.prefs.discover_detached = false; self.discover.open = true; },
                "detach" => { self.prefs.discover_detached = true; self.discover.open = true; },
                "cancel" => self.cancel_discovery(),
                "example" => self.discovery_example()?,
                "timeline" => self.create_discovery_zoom(args["full_brot"].as_bool().unwrap_or(true), args["end"].as_u64().unwrap_or(120) as usize)?,
                action @ ("go" | "target") => {
                    let index = args["index"].as_u64().ok_or("index is required")? as usize;
                    let finding = self.discover.results.get(index).ok_or("No finding at that index")?.clone();
                    self.go_to_finding(&finding,action == "target");
                }
                _ => return Err("Unknown discovery action".into()),
            }
            return Ok(self.discovery_status());
        }
        if name == "project" {
            match args["action"].as_str().unwrap_or("get") {
                "get" => {},
                "save" => {
                    let path = args["path"].as_str().map(PathBuf::from).or_else(||self.project.path.clone()).ok_or("Supply an absolute path for the first Save Project")?;
                    self.save_project_at(path)?;
                }
                "open" => self.open_project(PathBuf::from(args["path"].as_str().ok_or("path is required")?))?,
                "scratch" => {
                    let location = args["path"].as_str().ok_or("path is required (empty resets to project-local storage)")?;
                    if !location.is_empty() && !std::path::Path::new(location).is_absolute() { return Err("Scratch path must be absolute".into()); }
                    if !location.is_empty() { fs::create_dir_all(location).map_err(|e|e.to_string())?; }
                    self.prefs.scratch_location = location.into(); self.prefs.save()?;
                    if let Some(path) = self.project.path.clone() { self.save_project_at(path)?; }
                }
                _ => return Err("Unknown project action".into()),
            }
            return Ok(json!({"path":self.project.path,"scratch":self.scratch_path(),"checkpoints":self.project.jobs}));
        }
        if name == "render_jobs" {
            match args["action"].as_str().unwrap_or("list") {
                "options" => {
                    if let Some(path) = args["checkpoint"].as_str() {
                        render_jobs::Checkpoint::read(std::path::Path::new(path))?;
                        self.render_ui.follow_checkpoint = Some(path.into());
                    }
                    if let Some(enabled) = args["keep_awake"].as_bool() { self.render_ui.keep_awake = enabled; }
                    if let Some(enabled) = args["follow_editor"].as_bool() { self.render_ui.follow_editor = enabled; }
                    crate::render_follow::sync_awake(self);
                    return Ok(json!({"keep_awake":self.render_ui.keep_awake,"keep_awake_active":self.render_ui.awake.active(),"keep_awake_error":self.render_ui.awake.error,"follow_editor":self.render_ui.follow_editor,"follow_frame":self.render_ui.follow.ordinal,"follow_status":self.render_ui.follow.caption,"follow_error":self.render_ui.follow.error}));
                }
                "list" => {
                    let jobs: Vec<_> = self.project.jobs.iter().map(|p| match render_jobs::Checkpoint::read(p) {
                        Ok(c) => json!({"checkpoint":p,"status":c.status,"done":c.completed,"total":c.recipe.count(),"label":c.recipe.label(),"destination":c.destination,"error":c.error,"render_seconds":c.render_seconds,"sessions":c.sessions}),
                        Err(e) => json!({"checkpoint":p,"error":e}),
                    }).collect();
                    return Ok(json!({"jobs":jobs}));
                }
                "pause" => { self.pause_all_renders(); return Ok(json!({"pause_requested":true})); }
                "resume" => {
                    self.start_checkpoint(PathBuf::from(args["checkpoint"].as_str().ok_or("checkpoint is required")?))?;
                    return Ok(json!({"started":true}));
                }
                "open_setup" => {
                    let msg = self.open_job_setup(&PathBuf::from(args["checkpoint"].as_str().ok_or("checkpoint is required")?))?;
                    return Ok(json!({"opened":msg}));
                }
                _ => return Err("Unknown render_jobs action".into()),
            }
        }
        if name == "cache_storage" {
            match args["action"].as_str().unwrap_or("get") {
                "get" => {}
                "configure" => {
                    let mut patch = args.clone();
                    patch.as_object_mut().unwrap().remove("action");
                    let mut value = serde_json::to_value(&self.prefs.cache).unwrap();
                    merge(&mut value, &patch);
                    let settings: disk_cache::Settings =
                        serde_json::from_value(value).map_err(|e| e.to_string())?;
                    disk_cache::apply_settings(self, settings)?;
                }
                "usage" => {
                    if self.cache_settings_ui.rx.is_some() {
                        return Err("Cache maintenance is already running".into());
                    }
                    let settings = self.prefs.cache.clone();
                    let (tx, rx) = mpsc::channel();
                    self.cache_settings_ui.rx = Some(rx);
                    self.timeline_runtime
                        .cache_jobs
                        .push(std::thread::spawn(move || {
                            let _ = tx.send(disk_cache::usage(&settings));
                        }));
                }
                "clear_all" => disk_cache::begin_cleanup(self, None)?,
                "clear_older" => {
                    let days = args["older_days"]
                        .as_u64()
                        .unwrap_or(self.prefs.cache.older_days as u64)
                        .clamp(1, 36500) as u32;
                    disk_cache::begin_cleanup(self, Some(days))?;
                }
                _ => return Err("Unknown cache storage action".into()),
            }
            return Ok(
                json!({"settings":self.prefs.cache,"busy":self.cache_settings_ui.rx.is_some(),"status":self.cache_settings_ui.status,"usage":self.cache_settings_ui.stats}),
            );
        }
        if name == "layout" {
            let n = self.panel_count();
            if args.get("active").is_some() {
                self.active = self.panel_arg(args, "active")?;
            }
            let mut grid = self.experiment.layout.clone();
            match args["mode"].as_str() {
                Some("single") => {
                    grid = layout::Grid::new(1, 1, &[self.active]);
                }
                Some("split") => {
                    let other = (0..n).find(|p| *p != self.active);
                    let panels: Vec<usize> = std::iter::once(self.active).chain(other).collect();
                    grid = layout::Grid::new(2, 1, &panels);
                }
                Some(_) => return Err("mode must be single or split".into()),
                None => {}
            }
            let preset = args["preset"]
                .as_str()
                .map(|s| parse_preset(s).ok_or("Unknown preset"))
                .transpose()?;
            let cols = args["cols"].as_u64().map(|x| x as usize);
            let rows = args["rows"].as_u64().map(|x| x as usize);
            if preset.is_some() || cols.is_some() || rows.is_some() {
                let (c, r) =
                    preset.unwrap_or((cols.unwrap_or(grid.cols), rows.unwrap_or(grid.rows)));
                if !(1..=layout::MAX_COLS).contains(&c) || !(1..=layout::MAX_ROWS).contains(&r) {
                    return Err("Grids are 1–4 columns by 1–3 rows".into());
                }
                grid.resize(c, r, n);
            }
            if let Some(cells) = args["cells"].as_array() {
                if cells.len() != grid.cells.len() {
                    return Err(format!(
                        "cells needs {} entries for a {}×{} grid",
                        grid.cells.len(),
                        grid.cols,
                        grid.rows
                    ));
                }
                grid.cells = cells
                    .iter()
                    .map(|c| match c {
                        Value::Null => Ok(None),
                        v => v
                            .as_u64()
                            .map(|x| Some(x as usize))
                            .filter(|x| x.is_some_and(|x| x < n))
                            .ok_or("cells entries must be panel indices or null"),
                    })
                    .collect::<Result<_, _>>()?;
            }
            if let Some(place) = args.get("place") {
                let p = place["panel"]
                    .as_u64()
                    .map(|x| x as usize)
                    .filter(|x| *x < n)
                    .ok_or("place.panel must be a panel index")?;
                let c = place["cell"]
                    .as_u64()
                    .map(|x| x as usize)
                    .filter(|x| *x < grid.cells.len())
                    .ok_or("place.cell must be a cell index")?;
                grid.place(p, c);
            }
            for (key, vertical) in [("col_weights", true), ("row_weights", false)] {
                if let Some(w) = args[key].as_array() {
                    let w: Vec<f32> = w
                        .iter()
                        .filter_map(|x| x.as_f64())
                        .map(|x| x as f32)
                        .collect();
                    let expected = if vertical { grid.cols } else { grid.rows };
                    if w.len() != expected || w.iter().any(|x| !(x.is_finite() && *x > 0.)) {
                        return Err(format!("{key} needs {expected} positive numbers"));
                    }
                    if vertical {
                        grid.col_weights = w
                    } else {
                        grid.row_weights = w
                    }
                }
            }
            if let Some(m) = args.get("maximize") {
                grid.maximized = match m {
                    Value::Null => None,
                    v => Some(
                        v.as_u64()
                            .map(|x| x as usize)
                            .filter(|x| *x < n)
                            .ok_or("maximize must be a panel index or null")?,
                    ),
                };
            }
            grid.sanitize(n);
            self.experiment.layout = grid;
            if let Some(f) = args.get("focus") {
                // Applied by the UI thread on the next frame (it also toggles full screen).
                self.focus_request = Some(f.as_bool().ok_or("focus must be boolean")?);
            }
            if let Some(s) = args.get("sidebar") {
                self.prefs.sidebar_open = s.as_bool().ok_or("sidebar must be boolean")?;
            }
            if let Some(t) = args.get("timeline") {
                self.prefs.timeline_open = t.as_bool().ok_or("timeline must be boolean")?;
            }
            return Ok(self.layout_state());
        }
        if name == "panels" {
            match args["action"].as_str().ok_or("Missing action")? {
                "list" => {}
                "add" => {
                    let mut view = View::default();
                    if let Some(patch) = args.get("patch") {
                        if !patch.is_object() {
                            return Err("patch must be an object".into());
                        }
                        let mut value = serde_json::to_value(&view).unwrap();
                        merge(&mut value, patch);
                        view = serde_json::from_value(value).map_err(|e| e.to_string())?;
                    }
                    validate_view(&view)?;
                    let i = self.add_panel(
                        view,
                        args["name"].as_str().unwrap_or("").to_string(),
                        None,
                    )?;
                    self.show_panel(i);
                    self.launch(i);
                }
                "duplicate" => {
                    let i = self.duplicate_panel(self.panel_arg(args, "panel")?)?;
                    self.show_panel(i);
                }
                "remove" => self.remove_panel(self.panel_arg(args, "panel")?)?,
                "rename" => {
                    let i = self.panel_arg(args, "panel")?;
                    self.experiment.names[i] = args["name"]
                        .as_str()
                        .ok_or("name is required")?
                        .trim()
                        .to_string();
                }
                "show" => {
                    let i = self.panel_arg(args, "panel")?;
                    self.show_panel(i);
                }
                "editor" => {
                    // Open (or with open: false, close) the panel's node editor.
                    let i = self.panel_arg(args, "panel")?;
                    if args["open"].as_bool().unwrap_or(true) {
                        self.show_panel(i);
                        self.open_node_editor(i);
                    } else {
                        self.panels[i].editor.open = false;
                    }
                    if let Some(z) = args["zoom"].as_f64() {
                        self.panels[i].editor.zoom = (z as f32).clamp(0.3, 2.5);
                    }
                }
                _ => {
                    return Err(
                        "action must be list, add, duplicate, remove, rename, show or editor".into(),
                    );
                }
            }
            return Ok(json!({"panels":self.panels_json(),"layout":self.layout_state()}));
        }
        if name == "history" {
            match args["action"].as_str().ok_or("Missing action")? {
                "undo" => {
                    let current = self.experiment.clone();
                    let e = self.history.undo(&current).ok_or("Nothing to undo")?;
                    self.experiment = e;
                    self.relaunch_stale();
                }
                "redo" => {
                    let current = self.experiment.clone();
                    let e = self.history.redo(&current).ok_or("Nothing to redo")?;
                    self.experiment = e;
                    self.relaunch_stale();
                }
                "status" => {}
                _ => return Err("action must be undo, redo or status".into()),
            }
            let (u, r) = self.history.depth();
            return Ok(json!({"undo":u,"redo":r}));
        }
        if name == "bookmarks" {
            let action = args["action"].as_str().ok_or("Missing action")?;
            let id = || args["id"].as_u64().ok_or("id is required");
            match action {
                "list" => {}
                "save" => {
                    let scope = match args["scope"].as_str().unwrap_or("panel") {
                        "panel" => bookmarks::Scope::Panel,
                        "workspace" => bookmarks::Scope::Workspace,
                        _ => return Err("scope must be panel or workspace".into()),
                    };
                    let panel = if args.get("panel").is_some() {
                        self.panel_arg(args, "panel")?
                    } else {
                        self.active
                    };
                    let id = self.capture_bookmark(
                        args["name"].as_str().unwrap_or(""),
                        args["group"].as_str().unwrap_or(""),
                        scope,
                        panel,
                    )?;
                    return Ok(json!({"saved":bookmark_json(self.bookmarks.get(id).unwrap())}));
                }
                "apply" => {
                    let panel = if args.get("panel").is_some() {
                        Some(self.panel_arg(args, "panel")?)
                    } else {
                        None
                    };
                    let message = self.apply_bookmark(
                        id()?,
                        panel,
                        args["animate"].as_bool().unwrap_or(false),
                    )?;
                    return Ok(json!({"applied":true,"message":message,"active":self.active}));
                }
                "rename" => {
                    self.bookmarks
                        .rename(id()?, args["name"].as_str(), args["group"].as_str())?
                }
                "delete" => {
                    let id = id()?;
                    self.bookmarks.delete(id)?;
                    self.bookmark_ui.textures.remove(&id);
                }
                "move" => self.bookmarks.shift(
                    id()?,
                    args["by"].as_i64().unwrap_or(0).clamp(-1000, 1000) as i32,
                )?,
                _ => return Err("Unknown bookmarks action".into()),
            }
            return Ok(
                json!({"bookmarks":self.bookmarks.bookmarks.iter().map(bookmark_json).collect::<Vec<_>>()}),
            );
        }
        if name == "navigation" {
            let i = self.panel_arg(args, "panel")?;
            let mut candidate = self.experiment.views[i].clone();
            let mut nav_settings = self.prefs.nav.clone();
            let mut mode = self.panels[i].nav_mode;
            if let Some(m) = args.get("mode") {
                mode = m
                    .as_str()
                    .and_then(nav::Mode::parse)
                    .ok_or("mode must be orbit, pan or fly")?;
                if mode == nav::Mode::Fly {
                    if candidate.visual.dimensions < 3 {
                        return Err("Free flight needs a 3-D embedding".into());
                    }
                    candidate.three_d = true;
                    nav::enable_perspective(&mut candidate, &self.panels[i].data);
                }
            }
            if let Some(s) = args.get("speed") {
                nav_settings.speed = s
                    .as_f64()
                    .filter(|x| x.is_finite() && *x > 0.)
                    .ok_or("speed must be positive")?;
            }
            if let Some(s) = args.get("look_sensitivity") {
                nav_settings.look_sensitivity = s
                    .as_f64()
                    .filter(|x| x.is_finite() && *x > 0.)
                    .ok_or("look_sensitivity must be positive")?;
            }
            nav_settings.sanitize();
            match args["action"].as_str() {
                Some("fit") => visual::fit(&mut candidate, &self.panels[i].data),
                Some("reset") => nav::reset(&mut candidate, &self.panels[i].data),
                Some(_) => return Err("action must be fit or reset".into()),
                None => {}
            }
            let effective = nav::effective(mode, &candidate);
            if let Some(l) = args.get("look") {
                let l: Vec<f64> = l
                    .as_array()
                    .ok_or("look must be [yaw, pitch]")?
                    .iter()
                    .filter_map(|x| x.as_f64())
                    .collect();
                if l.len() != 2 || !l.iter().all(|x| x.is_finite()) {
                    return Err("look must be two finite numbers".into());
                }
                if effective == nav::Mode::Fly {
                    nav::look(&mut candidate, l[0], l[1]);
                } else {
                    candidate.yaw += l[0];
                    candidate.pitch += l[1];
                }
            }
            if let Some(m) = args.get("move") {
                let m: Vec<f64> = m
                    .as_array()
                    .ok_or("move must be [forward, right, up]")?
                    .iter()
                    .filter_map(|x| x.as_f64())
                    .collect();
                if m.len() != 3 || !m.iter().all(|x| x.is_finite()) {
                    return Err("move must be three finite numbers".into());
                }
                if effective != nav::Mode::Fly {
                    return Err("move requires free flight (mode: fly)".into());
                }
                let d = candidate.visual.eye_distance;
                nav::translate(&mut candidate, m[0] * d, m[1] * d, m[2] * d);
            }
            if let Some(z) = args.get("zoom") {
                let z = z
                    .as_f64()
                    .filter(|x| x.is_finite() && *x > 0.)
                    .ok_or("zoom must be positive")?;
                candidate.zoom = (candidate.zoom * z).clamp(1e-5, 1e8);
            }
            validate_view(&candidate)?;
            self.experiment.views[i] = candidate;
            self.prefs.nav = nav_settings;
            self.panels[i].nav_mode = mode;
            let v = &self.experiment.views[i];
            return Ok(
                json!({"panel":i,"mode":mode,"effective_mode":nav::effective(mode, v),"camera":{"yaw":v.yaw,"pitch":v.pitch,"zoom":v.zoom,"pan":v.pan,"perspective":v.visual.perspective,"focus_point":v.visual.fly_target,"focus_distance":v.visual.eye_distance,"eye":nav::eye(v)},"speed":self.prefs.nav.speed}),
            );
        }
        if name == "cache_preview" {
            if let Some(value) = args.get("budget_mib") {
                self.timeline_runtime.cache_budget_mib = value
                    .as_u64()
                    .filter(|v| (64..=4096).contains(v))
                    .ok_or("budget_mib must be 64..4096")?
                    as usize;
                self.prefs.cache.ram_mib = self.timeline_runtime.cache_budget_mib;
            }
            if args["clear"].as_bool() == Some(true) {
                timeline::clear_resident(&mut self.timeline_runtime);
            } else {
                timeline::start_cache(self)?;
            }
            return Ok(json!({"accepted":true}));
        }
        if name == "render_mp4" {
            if args["cancel"].as_bool() == Some(true) {
                self.timeline_runtime
                    .cancel
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                return Ok(json!({"cancel_requested":true}));
            }
            let target = self.target_arg(args)?;
            let first = args["first"].as_u64().unwrap_or(0) as usize;
            let last = args["last"]
                .as_u64()
                .unwrap_or(self.experiment.timeline.end as u64) as usize;
            let default = if matches!(target, Target::Layout(_)) {
                [1280, 720]
            } else {
                [640, 480]
            };
            let size = [
                args["width"].as_u64().map_or(default[0], |x| x as usize),
                args["height"].as_u64().map_or(default[1], |x| x as usize),
            ];
            let path = root().join("timeline.mp4");
            self.start_timeline_video(target, first, last, size, path.clone())?;
            return Ok(json!({"started":true,"path":path}));
        }
        if name == "render_png" {
            let target = self.target_arg(args)?;
            let default_name = match (&target, args["choice"].as_u64()) {
                (_, Some(c)) if c <= 2 => {
                    ["left.png", "right.png", "both.png"][c as usize].to_string()
                }
                (Target::Layout(_), _) => "layout.png".into(),
                (Target::Panels(p), _) if p.len() == 1 => format!("panel-{}.png", p[0] + 1),
                _ => "panels.png".into(),
            };
            let file = args["file"].as_str().unwrap_or(&default_name);
            let file = std::path::Path::new(file)
                .file_name()
                .ok_or("file must be a file name")?;
            let mut path = root().join(file);
            path.set_extension("png");
            if args["quality"].as_str() == Some("final") {
                let size = [
                    args["width"].as_u64().unwrap_or(1600) as usize,
                    args["height"].as_u64().unwrap_or(1000) as usize,
                ];
                let ss = args["supersample"].as_u64().unwrap_or(1) as usize;
                self.start_final_png(target, size, ss, path.clone())?;
                return Ok(
                    json!({"started":true,"path":path,"note":"Poll get_state.render_job until busy is false"}),
                );
            }
            self.render_png(&target, &path)?;
            return Ok(json!({"path":path}));
        }
        if name == "timeline" {
            let mut t = self.experiment.timeline.clone();
            if let Some(v) = args.get("end") {
                t.end = v.as_u64().ok_or("end must be integer")? as usize;
            }
            if let Some(v) = args.get("fps") {
                t.fps = v.as_u64().ok_or("fps must be integer")? as usize;
            }
            if let Some(v) = args.get("interpolate") {
                t.interpolate = v.as_bool().ok_or("interpolate must be boolean")?;
            }
            let frame = if let Some(v) = args.get("frame") {
                v.as_u64()
                    .filter(|f| *f <= t.end as u64)
                    .ok_or("Invalid frame")? as usize
            } else {
                t.frame
            };
            let action = args["action"].as_str().ok_or("Missing action")?;
            if !["scrub", "key", "delete", "play", "pause", "configure"].contains(&action) {
                return Err("Unknown timeline action".into());
            }
            match action {
                "key" => t.set_key(frame, &self.experiment.views),
                "delete" => t.keys.retain(|k| k.frame != frame),
                _ => {}
            }
            t.validate()?;
            self.experiment.timeline = t;
            match action {
                "scrub" => {
                    self.timeline_runtime.playing = false;
                    timeline::apply(self, frame);
                }
                "play" => self.timeline_runtime.playing = true,
                "pause" => self.timeline_runtime.playing = false,
                _ => {}
            }
            return Ok(
                json!({"timeline":self.experiment.timeline,"playing":self.timeline_runtime.playing}),
            );
        }
        if name == "get_state" {
            let (undo, redo) = self.history.depth();
            let job = self.render_ui.job.as_ref().map(|j| json!({"done":j.progress.load(std::sync::atomic::Ordering::Relaxed),"total":j.total}));
            return Ok(
                json!({"discovery":self.discovery_status(),"project":{"path":self.project.path,"scratch":self.scratch_path(),"checkpoints":self.project.jobs},"experiment":self.experiment,"active":self.active,"layout":self.layout_state(),"panels":self.panels_json(),"bookmarks":self.bookmarks.bookmarks.len(),"history":{"undo":undo,"redo":redo},"timeline_frame_state":format!("{:?}",timeline::frame_state(self)),"cache_storage":{"settings":self.prefs.cache,"busy":self.cache_settings_ui.rx.is_some(),"status":self.cache_settings_ui.status,"usage":self.cache_settings_ui.stats},"preview_cache":{"frames":timeline::available_frames(&self.timeline_runtime),"ram_frames":self.timeline_runtime.cache_frames.len(),"disk_frames":self.timeline_runtime.disk_index.len(),"building":self.timeline_runtime.cache_rx.is_some(),"status":self.timeline_runtime.cache_status,"budget_mib":self.timeline_runtime.cache_budget_mib},"timeline_render":{"busy":self.timeline_runtime.rx.is_some(),"frames":self.timeline_runtime.progress.load(std::sync::atomic::Ordering::Relaxed),"status":self.timeline_runtime.status},"render_job":{"busy":job.is_some(),"progress":job,"status":self.render_ui.status}}),
            );
        }
        if name == "panel" {
            let action = args["action"].as_str().unwrap_or("");
            if action == "list_examples" {
                return Ok(json!({"examples":crate::node_editor::examples().iter().map(|e| e.0).collect::<Vec<_>>()}));
            }
            let i = self.panel_arg(args, "panel")?;
            let on = args["on"].as_bool().unwrap_or(true);
            match action {
                "new" => {
                    let k = self.add_panel(self.experiment.views[i].clone(), { let b = self.panel_name(i); if b.ends_with(" copy") { b } else { format!("{b} copy") } }, None)?;
                    self.place_new_panel(k);
                    self.launch(k);
                    return Ok(json!({"panel":k}));
                }
                "view" => {
                    let v = match args["view"].as_str().unwrap_or("image") {
                        "image" => PanelView::Image,
                        "nodes" => PanelView::Nodes,
                        "audio" => PanelView::Audio,
                        "content" => PanelView::Content,
                        "storage" => PanelView::Storage,
                        "perf" => PanelView::Perf,
                        "network" => PanelView::Network,
                        _ => return Err("view must be image, nodes, audio, content, storage, perf or network".into()),
                    };
                    self.show_panel_view(i, v);
                }
                "as_nodes" => {
                    if !crate::presets::open_as_nodes(&mut self.experiment.views[i]) {
                        return Err("This source cannot be built from nodes yet (see docs/node-generators-roadmap.md)".into());
                    }
                    self.launch(i);
                }
                "formula" => {
                    let f = args["name"].as_str().ok_or("name (the formula) is required")?;
                    crate::formula::Program::parse(f)?;
                    let it = self.experiment.views[i].transform.graph.nodes.iter_mut().find(|n| n.op == crate::nodes::Op::Iterate).ok_or("This panel has no Iterate node (use as_nodes first)")?;
                    it.text = f.to_string();
                    self.launch(i);
                }
                "nodes_panel" => self.open_nodes_panel_for(i)?,
                "show" => {
                    self.show_panel(i);
                    self.active = i;
                }
                "realtime" => self.panels[i].realtime = on.then_some(self.now),
                "popout" => self.panels[i].popped = on,
                "example" => {
                    let want = args["name"].as_str().ok_or("name is required")?.to_lowercase();
                    let (_, build) = crate::node_editor::examples().into_iter().find(|e| e.0.to_lowercase().contains(&want)).ok_or("No such example (see list_examples)")?;
                    let mut g = build().spread(1.45);
                    g.enabled = true;
                    g.validate()?;
                    self.experiment.views[i].transform.graph = g;
                    self.node_drafts.remove(&i);
                }
                _ => return Err("Unknown panel action".into()),
            }
            let v = &self.experiment.views[i];
            return Ok(json!({"panel":i,"view":format!("{:?}",self.panel_view(i)),"realtime":self.panels[i].realtime.is_some(),"popped":self.panels[i].popped,"pipeline":v.transform.graph.enabled,"uses_time":v.transform.graph.uses_time(),"pixel_image":v.detail.enabled}));
        }
        if name == "render_tasks" {
            match args["action"].as_str().unwrap_or("status") {
                "queue" => {
                    let p = args["path"].as_str().ok_or("path is required")?;
                    let n = self.queue_task_file(std::path::Path::new(p))?;
                    self.toasts.push(Toast::info(format!("Queued {n} render task(s)"), self.now));
                }
                "clear" => self.render_queue.clear(),
                "example" => return Ok(json!({"example":serde_json::from_str::<Value>(&crate::render_tasks::example()).unwrap()})),
                "status" => {}
                _ => return Err("Unknown render_tasks action".into()),
            }
            let job = self.render_ui.job.as_ref().map(|j| json!({"label":j.label,"done":j.progress.load(std::sync::atomic::Ordering::Relaxed),"total":j.total,"destination":j.destination}));
            return Ok(json!({"busy":job.is_some(),"job":job,"queued":self.render_queue.len(),"queue":self.render_queue.iter().map(|q| json!({"name":q.name,"type":q.recipe.label(),"frames":q.recipe.count(),"output":q.destination})).collect::<Vec<_>>(),"log":self.render_queue_log}));
        }
        if name == "save_setup" {
            self.save()?;
            return Ok(json!({"path":self.path}));
        }
        if name == "audio" {
            let tl = &mut self.experiment.timeline;
            match args["action"].as_str().unwrap_or("status") {
                "open" => self.audio_window = true,
                "close" => { self.audio_window = false; self.audio_preview = None; }
                "song" => {
                    let p = args["path"].as_str().ok_or("path is required")?;
                    crate::audio::features(std::path::Path::new(p), tl.fps)?;
                    tl.audio = Some(p.to_string());
                }
                "preset" => {
                    let want = args["name"].as_str().ok_or("name is required")?;
                    let (_, mods) = crate::audio::presets().into_iter().find(|(n, _)| n.to_lowercase().contains(&want.to_lowercase())).ok_or("No such audio preset")?;
                    if args["replace"].as_bool().unwrap_or(true) { tl.mods.clear(); }
                    tl.mods.extend(mods);
                }
                "preview" => {
                    self.audio_live = args["live"].as_bool().unwrap_or(false);
                    self.audio_on_panel = args["on_panel"].as_bool().unwrap_or(false);
                    if tl.audio.is_none() && !self.audio_live { return Err("Set a song first (action song) or pass live=true".into()); }
                    self.audio_window = true;
                    timeline::start_audio_preview(self);
                }
                "stop" => self.audio_preview = None,
                "status" => {}
                _ => return Err("Unknown audio action".into()),
            }
            let tl = &self.experiment.timeline;
            return Ok(json!({"window":self.audio_window,"song":tl.audio,"modulators":tl.mods.len(),"previewing":self.audio_preview.is_some(),"presets":crate::audio::presets().iter().map(|p| p.0).collect::<Vec<_>>()}));
        }
        let i = self.panel_arg(args, "panel")?;
        if name == "dive" {
            let action = args["action"].as_str().unwrap_or("start");
            if action == "stop" {
                crate::tools::stop_dive(self, i);
            } else if action == "start" {
                if !self.experiment.views[i].detail.enabled {
                    return Err("Dive works on pixel-image panels; set detail.enabled first".into());
                }
                let st = &mut self.panels[i].tools.dive;
                if let Some(f) = args.get("factor") {
                    st.depth = f.as_str().map(str::to_string).unwrap_or_else(|| f.to_string());
                }
                crate::tools::dive_decades(&st.depth)?;
                if let Some(a) = args["animate"].as_bool() { st.animate = a; }
                if let Some(s) = args["seconds"].as_f64() { st.seconds = s.clamp(0.5, 600.); }
                if let Some(q) = args["quality"].as_str() { st.quick = q != "editor"; }
                if let Some(c) = args["cache"].as_bool() { st.cache = c; }
                if let Some(f) = args["fps"].as_u64() { st.fps = (f as usize).clamp(1, 120); }
                if let Some(g) = args["gpu"].as_bool() { st.cache_gpu = g; }
                st.target = match args["target"].as_array() {
                    Some(t) if t.len() == 2 => Some([t[0].as_str().ok_or("target values must be strings")?.to_string(), t[1].as_str().ok_or("target values must be strings")?.to_string()]),
                    Some(_) => return Err("target must be [re, im]".into()),
                    None => None,
                };
                if args["select_tool"].as_bool().unwrap_or(false) { st.tool_select = true; }
                if let Some(a) = args["auto_iterations"].as_bool() { self.experiment.views[i].detail.auto_iterations = a; }
                if self.panels[i].tools.dive.tool_select {
                    self.panels[i].tools.tool = crate::tools::Tool::Dive;
                    self.panels[i].tools.dive.tool_select = false;
                }
                crate::tools::start_dive(self, i);
                if !self.panels[i].tools.dive.error.is_empty() {
                    return Err(self.panels[i].tools.dive.error.clone());
                }
            } else if matches!(action, "play" | "pause" | "seek") {
                let c = self.panels[i].tools.dive.cached.as_mut().ok_or("no cached dive")?;
                match action {
                    "play" => c.playing = true,
                    "pause" => c.playing = false,
                    _ => {
                        c.pos = (args["frame"].as_u64().ok_or("frame is required")? as f64).min((c.total - 1) as f64);
                        c.playing = false;
                    }
                }
                self.panels[i].tools.tool = crate::tools::Tool::Dive;
            } else if action == "save" {
                let path = crate::tools::save_cached(self, i)?;
                return Ok(json!({"saved":path}));
            } else if action == "keep" {
                crate::tools::keep_cached_end(self, i)?;
            } else if action == "discard" {
                self.panels[i].tools.dive.cached = None;
            } else if action != "status" {
                return Err("Unknown dive action".into());
            }
            let st = &self.panels[i].tools.dive;
            let d = &self.experiment.views[i].detail;
            let cached = st.cached.as_ref().map(|c| json!({"built":c.built(),"total":c.total,"fps":c.fps,"frame":c.pos.round(),"playing":c.playing,"error":*c.error.lock().unwrap(),"saved_to":c.saved_to}));
            return Ok(json!({"cached":cached,"running":st.running.is_some(),"decades_left":st.running.as_ref().map(|r| r.remaining),"factor":st.depth,"animate":st.animate,"seconds":st.seconds,"quality":if st.quick {"quick"} else {"editor"},"span":d.span_label(),"center":d.center,"iterations":d.iterations,"auto_iterations":d.auto_iterations}));
        }
        match name {
            "set_view" => {
                if self.panels[i].receiver.is_some() {
                    return Err("Panel busy; retry after generation completes".into());
                }
                if !args["patch"].is_object() {
                    return Err("patch must be an object".into());
                }
                let mut value = serde_json::to_value(&self.experiment.views[i]).unwrap();
                merge(&mut value, &args["patch"]);
                let view: View = serde_json::from_value(value).map_err(|e| e.to_string())?;
                validate_view(&view)?;
                self.experiment.views[i] = view;
                self.panels[i].detail = Default::default();
                if args["generate"].as_bool().unwrap_or(true) {
                    self.launch(i);
                }
            }
            "misiurewicz" => {
                let d = &self.experiment.views[i].detail;
                let seed = match args["seed"].as_array() {
                    Some(a) => [a[0].as_str().ok_or("seed must be strings")?.to_string(), a[1].as_str().ok_or("seed must be strings")?.to_string()],
                    None => d.center.clone(),
                };
                let kind = match (args["preperiod"].as_u64(), args["period"].as_u64()) {
                    (Some(k), Some(p)) => Some((k as usize, p as usize)),
                    (None, None) => None,
                    _ => return Err("Give both preperiod and period, or neither".into()),
                };
                let digits = args["digits"].as_u64().unwrap_or(120) as usize;
                let radius = args["radius"].as_f64().unwrap_or(0.05);
                let m = crate::discover::deep_misiurewicz_near(&seed, kind, digits, radius, &std::sync::atomic::AtomicBool::new(false))?;
                if args["go"].as_bool().unwrap_or(false) {
                    let v = &mut self.experiment.views[i];
                    v.settings.source = Source::Mandelbrot;
                    v.detail.enabled = true;
                    v.detail.center = m.c.clone();
                    self.panels[i].detail.force = true;
                }
                let lambda = m.multiplier;
                return Ok(json!({"c":m.c,"preperiod":m.preperiod,"period":m.period,"multiplier":[lambda.re,lambda.im],"decades_per_cycle":lambda.norm().log10(),"twist_degrees":lambda.arg().to_degrees()}));
            }
            "generate" => {
                if self.panels[i].receiver.is_some() {
                    return Err("Panel busy".into());
                }
                self.launch(i);
            }
            "fit" => {
                if self.panels[i].data.rows.is_empty() {
                    return Err("No computed data".into());
                }
                visual::fit(&mut self.experiment.views[i], &self.panels[i].data);
            }
            "export_view" => {
                self.active = i;
                self.export()?;
            }
            _ => return Err("Unknown tool".into()),
        }
        Ok(json!({"accepted":true,"panel":i}))
    }
    fn layout_state(&self) -> Value {
        let g = &self.experiment.layout;
        json!({"cols":g.cols,"rows":g.rows,"cells":g.cells,"col_weights":g.col_weights,"row_weights":g.row_weights,"maximized":g.maximized,"visible":g.visible(),"label":g.label(),"mode":if g.visible().len() == 1 {"single"} else {"split"},"active":self.active,"panels":self.panel_count(),"focus":self.focus_request.unwrap_or(self.focus),"sidebar":self.prefs.sidebar_open,"timeline":self.prefs.timeline_open})
    }
    fn relaunch_stale(&mut self) {
        self.transition = None;
        self.sync_panels();
        for i in 0..self.panel_count() {
            if self.panels[i].computed.as_ref() != Some(&self.experiment.views[i].settings)
                && self.panels[i].receiver.is_none()
            {
                self.launch(i);
            }
        }
    }
    pub fn poll_control(&mut self, ctx: &egui::Context) {
        if !self.mcp_enabled {
            return;
        }
        let _ = fs::create_dir_all(directory());
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        let dir = directory();
        // Heartbeat so command-line calls know this app is listening (and do not start another).
        if fs::metadata(alive_path()).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_none_or(|a| a.as_millis() > 800) {
            let _ = fs::write(alive_path(), std::process::id().to_string());
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            return;
        };
        for entry in entries.flatten().take(32) {
            let path = entry.path();
            if path.extension().and_then(|x| x.to_str()) != Some("request") {
                continue;
            }
            let result = (|| -> Result<Value, String> {
                let bytes = fs::read(&path).map_err(|e| e.to_string())?;
                if bytes.len() > 1024 * 1024 {
                    return Err("Request too large".into());
                }
                let v: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                self.control_call(
                    v["name"].as_str().ok_or("Missing tool name")?,
                    &v["arguments"],
                )
            })();
            self.mcp_last = match &result {
                Ok(_) => "applied".into(),
                Err(e) => format!("error: {e}"),
            };
            let answer = match result {
                Ok(v) => json!({"content":[{"type":"text","text":v.to_string()}]}),
                Err(e) => json!({"isError":true,"content":[{"type":"text","text":e}]}),
            };
            let _ = fs::write(path.with_extension("response"), answer.to_string());
            let _ = fs::remove_file(path);
        }
    }
}
pub fn stdio() {
    let dir = directory();
    let _ = fs::create_dir_all(&dir);
    let mut out = std::io::stdout().lock();
    for (seq, line) in std::io::stdin().lock().lines().enumerate() {
        let Ok(line) = line else { break };
        // Some Windows clients prefix the first line with a UTF-8 byte-order mark.
        let line = line.trim_start_matches('\u{feff}');
        let response = match serde_json::from_str::<Value>(line) {
            Err(_) => {
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}})
            }
            Ok(v) => {
                if v.get("id").is_none() {
                    continue;
                }
                let result = match v["method"].as_str().unwrap_or("") {
                    "initialize" => Ok(
                        json!({"protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"dynamics-lab","version":env!("CARGO_PKG_VERSION")}}),
                    ),
                    "ping" => Ok(json!({})),
                    "tools/list" => Ok(tools()),
                    "tools/call" => {
                        let path = dir.join(format!("{}-{seq}.request", std::process::id()));
                        let tmp = path.with_extension("tmp");
                        let answer = path.with_extension("response");
                        let result = (|| -> Result<Value, String> {
                            fs::write(&tmp, v["params"].to_string()).map_err(|e| e.to_string())?;
                            fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
                            for _ in 0..100 {
                                if let Ok(bytes) = fs::read(&answer) {
                                    return serde_json::from_slice(&bytes)
                                        .map_err(|e| e.to_string());
                                }
                                std::thread::sleep(std::time::Duration::from_millis(100));
                            }
                            Err("Viewer unavailable or MCP disabled (10-second timeout)".into())
                        })();
                        let _ = fs::remove_file(path);
                        let _ = fs::remove_file(answer);
                        Ok(result.unwrap_or_else(
                            |e| json!({"isError":true,"content":[{"type":"text","text":e}]}),
                        ))
                    }
                    _ => Err("Method not found"),
                };
                match result {
                    Ok(r) => json!({"jsonrpc":"2.0","id":v["id"],"result":r}),
                    Err(e) => {
                        json!({"jsonrpc":"2.0","id":v["id"],"error":{"code":-32601,"message":e}})
                    }
                }
            }
        };
        let _ = writeln!(out, "{response}");
        let _ = out.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launch_and_control_validation() {
        let mut app = App::default();
        startup(&mut app,&["--left".into(),r#"{"settings":{"source":"Mandelbulb","resolution":64,"steps":14},"transform":{"axes":[0,1,9]}}"#.into(),"--right".into(),"{}".into(),"--active".into(),"right".into(),"--fit".into()]).unwrap();
        assert_eq!(app.active, 1);
        assert_eq!(
            app.panel_count(),
            2,
            "--right creates the second panel when needed"
        );
        startup(
            &mut app,
            &[
                "--panel".into(),
                "3".into(),
                r#"{"zoom":3.0}"#.into(),
                "--layout".into(),
                "4".into(),
                "--active".into(),
                "3".into(),
            ],
        )
        .unwrap();
        assert_eq!(app.panel_count(), 4);
        assert_eq!(app.experiment.views[3].zoom, 3.);
        assert_eq!(
            (app.experiment.layout.cols, app.experiment.layout.rows),
            (2, 2)
        );
        assert!(startup(&mut app, &["--active".into(), "9".into()]).is_err());
        assert_eq!(app.experiment.views[0].settings.source, Source::Mandelbulb);
        let before = app.experiment.clone();
        assert!(
            app.control_call(
                "set_view",
                &json!({"panel":0,"patch":{"transform":{"axes":[900,1,2]}},"generate":false})
            )
            .is_err()
        );
        assert_eq!(
            app.experiment.views[0].transform.axes,
            before.views[0].transform.axes
        );
        app.control_call(
            "set_view",
            &json!({"panel":0,"patch":{"visual":{"fill":false},"zoom":2.},"generate":false}),
        )
        .unwrap();
        assert_eq!(app.experiment.views[0].zoom, 2.);
        assert!(startup(&mut app, &["--wat".into()]).is_err());
        assert!(startup(&mut app, &["--active".into()]).is_err());
        assert_eq!(tools()["tools"].as_array().unwrap().len(), 24);
    }
    #[test]
    fn mcp_controls_layout_navigation_bookmarks_and_history() {
        let mut app = App::default();
        app.duplicate_panel(0).unwrap();
        app.bookmarks =
            bookmarks::Library::load(root().join("test-smoke/mcp-bookmarks/bookmarks.json"))
                .unwrap();
        for b in app.bookmarks.bookmarks.clone() {
            app.bookmarks.delete(b.id).unwrap();
        }
        let c = app.experiment.views[0].settings.clone();
        app.panels[0].data = generate(&c).unwrap();
        app.panels[0].computed = Some(c);
        let state = app
            .control_call(
                "layout",
                &json!({"mode":"single","active":1,"timeline":false}),
            )
            .unwrap();
        assert_eq!(state["mode"], "single");
        assert_eq!(app.active, 1);
        assert!(!app.prefs.timeline_open);
        assert!(
            app.control_call("layout", &json!({"mode":"triple"}))
                .is_err()
        );
        // Free flight: forward motion moves the eye along the view direction, look keeps it fixed.
        let r = app
            .control_call("navigation", &json!({"panel":0,"mode":"fly"}))
            .unwrap();
        assert_eq!(r["effective_mode"], "Fly");
        let eye = nav::eye(&app.experiment.views[0]);
        let f = nav::forward(&app.experiment.views[0]);
        app.control_call("navigation", &json!({"panel":0,"move":[0.5,0.,0.]}))
            .unwrap();
        let d = app.experiment.views[0].visual.eye_distance;
        let moved = nav::eye(&app.experiment.views[0]);
        for k in 0..3 {
            assert!((moved[k] - eye[k] - f[k] * 0.5 * d).abs() < 1e-9);
        }
        app.control_call("navigation", &json!({"panel":0,"look":[0.4,-0.2]}))
            .unwrap();
        let after_look = nav::eye(&app.experiment.views[0]);
        assert!((0..3).all(|k| (after_look[k] - moved[k]).abs() < 1e-9));
        assert!(
            app.control_call("navigation", &json!({"panel":0,"move":[1.,0.]}))
                .is_err()
        );
        // Bookmark round trip through the tool interface.
        let saved = app
            .control_call(
                "bookmarks",
                &json!({"action":"save","name":"Flight start","scope":"panel","panel":0}),
            )
            .unwrap();
        let id = saved["saved"]["id"].as_u64().unwrap();
        let camera = app.experiment.views[0].visual.fly_target;
        app.control_call("navigation", &json!({"panel":0,"move":[2.,1.,0.]}))
            .unwrap();
        app.control_call("bookmarks", &json!({"action":"apply","id":id,"panel":0}))
            .unwrap();
        assert_eq!(app.experiment.views[0].visual.fly_target, camera);
        let list = app
            .control_call(
                "bookmarks",
                &json!({"action":"rename","id":id,"name":"Renamed"}),
            )
            .unwrap();
        assert_eq!(list["bookmarks"][0]["name"], "Renamed");
        // History: observe a change as an idle step, then undo through MCP.
        app.history.clear(&app.experiment);
        app.experiment.views[1].yaw += 1.;
        app.history.observe(&app.experiment, true, 10., "edit");
        let yaw = app.experiment.views[1].yaw;
        app.control_call("history", &json!({"action":"undo"}))
            .unwrap();
        assert!((app.experiment.views[1].yaw - (yaw - 1.)).abs() < 1e-12);
        assert!(
            app.control_call("history", &json!({"action":"undo"}))
                .is_err()
        );
        let s = app.control_call("get_state", &json!({})).unwrap();
        assert_eq!(s["bookmarks"], 1);
        assert_eq!(s["layout"]["mode"], "single");
        assert_eq!(s["panels"].as_array().unwrap().len(), 2);
    }
    #[test]
    fn mcp_panels_and_grid_layouts() {
        let mut app = App::default();
        let r = app.control_call("panels", &json!({"action":"add","name":"Bulb","patch":{"settings":{"source":"Mandelbulb","resolution":24,"steps":8}}})).unwrap();
        assert_eq!(r["panels"][1]["name"], "Bulb");
        assert_eq!(r["panels"][1]["visible"], true, "new panels are shown");
        app.control_call("panels", &json!({"action":"duplicate","panel":0}))
            .unwrap();
        app.control_call(
            "panels",
            &json!({"action":"rename","panel":2,"name":"Copy"}),
        )
        .unwrap();
        assert!(
            app.control_call("panels", &json!({"action":"add","patch":{"zoom":-1.0}}))
                .is_err(),
            "invalid views are rejected"
        );
        let l = app.control_call("layout", &json!({"preset":"4"})).unwrap();
        assert_eq!((l["cols"].as_u64(), l["rows"].as_u64()), (Some(2), Some(2)));
        assert_eq!(l["visible"].as_array().unwrap().len(), 3);
        app.control_call("layout", &json!({"cells":[2,null,0,1]}))
            .unwrap();
        assert_eq!(
            app.experiment.layout.cells,
            vec![Some(2), None, Some(0), Some(1)]
        );
        app.control_call("layout", &json!({"place":{"panel":1,"cell":1}}))
            .unwrap();
        assert_eq!(app.experiment.layout.cells[1], Some(1));
        app.control_call("layout", &json!({"col_weights":[2.0,1.0],"maximize":0}))
            .unwrap();
        assert_eq!(app.experiment.layout.maximized, Some(0));
        assert!(app.control_call("layout", &json!({"cells":[0]})).is_err());
        assert!(app.control_call("layout", &json!({"cols":9})).is_err());
        // Removing a panel keeps the rest of the workspace consistent; settings are untouched.
        let zoom = app.experiment.views[2].zoom;
        app.control_call("panels", &json!({"action":"remove","panel":1}))
            .unwrap();
        assert_eq!(app.panel_count(), 2);
        assert_eq!(app.experiment.names[1], "Copy");
        assert_eq!(app.experiment.views[1].zoom, zoom);
        assert!(app.experiment.layout.cells.iter().flatten().all(|p| *p < 2));
        // Render targets accept panel lists and the arranged layout.
        app.experiment.layout.maximized = None;
        assert!(
            app.control_call("render_png", &json!({"panels":[5]}))
                .is_err()
        );
    }
    #[test]
    fn local_queue_dispatch_and_restore_setup() {
        let mut app = App::default();
        app.duplicate_panel(0).unwrap();
        let left = &mut app.experiment.views[0];
        left.settings.source = Source::Mandelbulb;
        left.settings.resolution = 64;
        left.settings.steps = 14;
        left.transform = Transform::default();
        left.transform.axes = [0, 1, 9];
        left.transform.color = 6;
        left.visual.points = true;
        left.visual.fill = false;
        left.visual.field_colors = false;
        left.yaw = 0.5;
        left.pitch = 0.4;
        let data = generate(&left.settings).unwrap();
        let row = &data.rows[11809.min(data.rows.len() - 1)];
        let parameter = [row.fields[0], row.fields[1], row.fields[9]];
        visual::fit(left, &data);
        let right = &mut app.experiment.views[1];
        right.settings.source = Source::MandelbulbOrbit;
        right.settings.bulb_center = parameter;
        right.settings.bulb_power = 8;
        right.settings.steps = 14;
        right.transform = Transform::default();
        right.transform.axes = [2, 3, 9];
        right.transform.color = 6;
        right.visual.points = true;
        right.visual.lines = true;
        right.visual.fill = false;
        right.visual.field_colors = true;
        visual::fit(right, &generate(&right.settings).unwrap());
        // Write into the test directory: the real exports/mandelbulb-orbit-setup.json is user data.
        app.path = root()
            .join("test-smoke/mandelbulb-orbit-setup.json")
            .display()
            .to_string();
        app.save().unwrap();
        let mut loaded = App::default();
        startup(
            &mut loaded,
            &[
                "--config".into(),
                app.path.clone(),
                "--active".into(),
                "right".into(),
            ],
        )
        .unwrap();
        assert_eq!(loaded.experiment.views[1].settings.bulb_center, parameter);
        let dir = root().join("test-smoke/mcp-queue");
        fs::create_dir_all(&dir).unwrap();
        // Exercise the same command handler used by the file queue without depending on a live viewer.
        assert_eq!(
            loaded.control_call("get_state", &json!({})).unwrap()["active"],
            1
        );
        loaded.control_call("save_setup", &json!({})).unwrap();
    }
}
