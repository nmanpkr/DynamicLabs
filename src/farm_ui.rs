//! File → Render → Render farm helper: help another machine's render job (or one of this
//! machine's own) through a shared scratch folder, the same as `dynamics-lab --farm`.
use crate::{render_jobs, theme, App};
use eframe::egui;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};

struct Run {
    checkpoint: PathBuf,
    cancel: Arc<AtomicBool>,
    rendered: Arc<AtomicUsize>,
    rx: mpsc::Receiver<Result<usize, String>>,
    started: std::time::Instant,
}
#[derive(Default)]
pub struct FarmUi {
    pub open: bool,
    /// Folder to look for jobs in; empty = this machine's scratch folder.
    folder: String,
    run: Option<Run>,
    status: String,
}

fn start(ui_state: &mut FarmUi, checkpoint: PathBuf) {
    let cancel = Arc::new(AtomicBool::new(false));
    let rendered = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = mpsc::channel();
    let (c, r, p) = (cancel.clone(), rendered.clone(), checkpoint.clone());
    std::thread::spawn(move || {
        let _ = tx.send(render_jobs::farm(&p, &c, &r));
    });
    ui_state.status.clear();
    ui_state.run = Some(Run { checkpoint, cancel, rendered, rx, started: std::time::Instant::now() });
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if let Some(run) = &app.farm_ui.run {
        if let Ok(result) = run.rx.try_recv() {
            let secs = run.started.elapsed().as_secs_f64();
            app.farm_ui.status = match result {
                Ok(n) => format!("Finished: rendered {n} frames here in {secs:.0} s. No unclaimed frames left."),
                Err(e) => format!("Stopped: {e} ({} frames rendered here)", run.rendered.load(Ordering::Relaxed)),
            };
            app.farm_ui.run = None;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }
    if !app.farm_ui.open {
        return;
    }
    let mut open = true;
    let scratch = app.scratch_path();
    egui::Window::new("Render farm helper").open(&mut open).default_width(520.).show(ctx, |ui| {
        let s = &mut app.farm_ui;
        theme::note(ui, "Put the render scratch folder on a shared or network drive (File → Render scratch storage), start the job on the main machine, then help it here or with `dynamics-lab --farm <job>\\checkpoint.json`. Frames are claimed so none is rendered twice; the main machine encodes the result.");
        ui.horizontal(|ui| {
            ui.label("Jobs folder");
            ui.add(egui::TextEdit::singleline(&mut s.folder).hint_text(scratch.display().to_string()).desired_width(360.));
        });
        let folder = if s.folder.trim().is_empty() { scratch.clone() } else { PathBuf::from(s.folder.trim()) };
        ui.separator();
        if let Some(run) = &s.run {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Helping {} · {} frames rendered here · {:.0} s", run.checkpoint.parent().and_then(|p| p.file_name()).map_or_else(String::new, |n| n.to_string_lossy().into()), run.rendered.load(Ordering::Relaxed), run.started.elapsed().as_secs_f64()));
                if ui.button("Stop").on_hover_text("Finishes nothing further; the frame in progress is released for others").clicked() {
                    run.cancel.store(true, Ordering::Relaxed);
                }
            });
            return;
        }
        let jobs = render_jobs::scratch_jobs(&folder);
        if jobs.is_empty() {
            ui.label(format!("No render jobs in {}", folder.display()));
        }
        let mut chosen = None;
        egui::ScrollArea::vertical().max_height(260.).show(ui, |ui| {
            for (path, done, total) in &jobs {
                ui.horizontal(|ui| {
                    let name = path.parent().and_then(|p| p.file_name()).map_or_else(String::new, |n| n.to_string_lossy().into());
                    ui.add(egui::ProgressBar::new(*done as f32 / (*total).max(1) as f32).desired_width(120.).text(format!("{done}/{total}")));
                    ui.monospace(name);
                    let finished = done >= total;
                    if ui.add_enabled(!finished, egui::Button::new("Help render")).clicked() {
                        chosen = Some(path.clone());
                    }
                    if ui.small_button("Copy command").on_hover_text("Command line for another machine (adjust the drive letter if the share is mapped differently)").clicked() {
                        let exe = std::env::current_exe().map_or_else(|_| "dynamics-lab".into(), |e| e.display().to_string());
                        ui.ctx().copy_text(format!("\"{exe}\" --farm \"{}\"", path.display()));
                    }
                });
            }
        });
        if let Some(path) = chosen {
            start(s, path);
        }
        if !s.status.is_empty() {
            ui.separator();
            ui.label(&s.status);
        }
    });
    app.farm_ui.open = open;
}

/// Network farm (no shared storage): announce/discover apps on the LAN, host the running job,
/// join a host from the list or by address.
#[derive(Default)]
pub struct NetUi {
    pub open: bool,
    discovery: Option<crate::netfarm::Discovery>,
    host: Option<crate::netfarm::Host>,
    helping: Vec<NetRun>,
    manual: String,
    code: String,
    status: String,
    started: bool,
    pending_toggle: Option<bool>,
    allow_multi_ui: bool,
    pending_multi: Option<bool>,
    /// Network view: selected computer (announce id).
    selected: Option<String>,
    /// Network view camera (pan in screen pixels, zoom), dragged node positions (world units
    /// around the centre) and the map/details split (fraction of the width).
    pan: egui::Vec2,
    zoom: f32,
    node_pos: std::collections::HashMap<String, egui::Vec2>,
    split: f32,
    /// Progress samples per hosted job (for farm rates): (time, frames done).
    rates: std::collections::HashMap<String, std::collections::VecDeque<(std::time::Instant, usize)>>,
}
struct NetRun {
    target: String,
    cancel: Arc<AtomicBool>,
    rendered: Arc<AtomicUsize>,
    status: Arc<std::sync::Mutex<String>>,
    rx: mpsc::Receiver<Result<usize, String>>,
}
fn net_join(ui: &mut NetUi, addr: &str, code: &str) {
    let parsed: Result<std::net::SocketAddr, String> = addr.trim().parse().map_err(|e| format!("Address must look like 192.168.1.20:51234 ({e})"));
    let addr = match parsed {
        Ok(a) => a,
        Err(e) => {
            ui.status = e;
            return;
        }
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let rendered = Arc::new(AtomicUsize::new(0));
    let status = Arc::new(std::sync::Mutex::new("Connecting…".to_string()));
    let (tx, rx) = mpsc::channel();
    let (c, r, s, code) = (cancel.clone(), rendered.clone(), status.clone(), code.trim().to_string());
    std::thread::spawn(move || {
        let _ = tx.send(crate::netfarm::join(addr, &code, &c, &r, &s));
    });
    ui.status.clear();
    ui.helping.push(NetRun { target: addr.to_string(), cancel, rendered, status, rx });
}
/// Turn all networking on or off (and remember it). Off stops discovery, hosting and helping.
pub fn set_networking(app: &mut App, on: bool) {
    app.prefs.networking = on;
    let _ = app.prefs.save();
    let n = &mut app.net_ui;
    if on {
        if n.discovery.is_none() {
            n.discovery = Some(crate::netfarm::Discovery::start());
        }
    } else {
        n.discovery = None;
        n.host = None;
        for run in &n.helping {
            run.cancel.store(true, Ordering::Relaxed);
        }
    }
}
/// Top-bar switch for networking (like airplane mode).
pub fn network_chip(app: &mut App, ui: &mut egui::Ui) {
    let on = app.prefs.networking;
    let (text, color) = if on { ("🖧 Network on", theme::OK) } else { ("✈ Network off", theme::MUTED) };
    let r = theme::chip(ui, text, color).interact(egui::Sense::click()).on_hover_text(if on { "Networking is on: this app is visible on the local network and can host or help renders. Click to turn all networking off." } else { "Networking is off (nothing is sent or received). Click to turn it on for the network render farm." });
    if r.clicked() {
        set_networking(app, !on);
    }
    if r.secondary_clicked() {
        app.net_ui.open = true;
    }
}
pub fn net_window(app: &mut App, ctx: &egui::Context) {
    // Networking restored from the last session.
    if app.prefs.networking && app.net_ui.discovery.is_none() && !app.net_ui.started {
        app.net_ui.started = true;
        app.net_ui.discovery = Some(crate::netfarm::Discovery::start());
    }
    // Keep the announce current (activity and hosted job).
    let job = app.render_ui.job.as_ref().map(|j| (j.checkpoint.clone(), j.label.clone(), j.progress.load(Ordering::Relaxed), j.total));
    let allow_multi = app.prefs.net_allow_multi;
    let n = &mut app.net_ui;
    n.allow_multi_ui = allow_multi;
    let mut finished = vec![];
    for (k, run) in n.helping.iter().enumerate() {
        if let Ok(r) = run.rx.try_recv() {
            n.status = match r {
                Ok(f) => format!("Done helping {}: rendered {f} frames here", run.target),
                Err(e) => format!("Stopped helping {}: {e} ({} frames rendered here)", run.target, run.rendered.load(Ordering::Relaxed)),
            };
            finished.push(k);
        }
    }
    for k in finished.into_iter().rev() {
        n.helping.remove(k);
    }
    if !n.helping.is_empty() {
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
    if let Some(d) = &n.discovery {
        let mut me = d.me.lock().unwrap();
        let helping: Vec<String> = n.helping.iter().map(|h| format!("helping {} ({} frames)", h.target, h.rendered.load(Ordering::Relaxed))).collect();
        me.activity = match (&job, helping.is_empty()) {
            (Some((_, label, done, total)), true) => format!("rendering {label} {done}/{total}"),
            (Some((_, label, done, total)), false) => format!("rendering {label} {done}/{total} + {}", helping.join(", ")),
            (None, false) => helping.join(", "),
            (None, true) => "idle".into(),
        };
        me.hosting = n.host.as_ref().and_then(|h| job.as_ref().filter(|j| j.0 == h.checkpoint).map(|(_, label, done, total)| crate::netfarm::Hosting { port: h.port, label: label.clone(), done: *done, total: *total, workers: h.stats.lock().unwrap().workers_info() }));
        me.helping = n.helping.first().map(|r| r.target.clone());
        me.helping_all = n.helping.iter().map(|r| r.target.clone()).collect();
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
    }
    // A hosted job that is no longer running stops being hosted.
    if n.host.as_ref().is_some_and(|h| job.as_ref().is_none_or(|j| j.0 != h.checkpoint)) {
        n.host = None;
    }
    if !n.open {
        return;
    }
    let mut open = true;
    egui::Window::new("Network farm").open(&mut open).default_width(640.).show(ctx, |ui| {
        theme::note(ui, "Spread a render over other computers on your network, with no shared folder: the host hands out frames and receives the finished ones. Every computer needs this app; Windows may ask to allow it through the firewall the first time.");
        let mut toggle = None;
        ui.horizontal(|ui| {
            let on = n.discovery.is_some();
            if ui.selectable_label(on, if on { "🖧 Networking on" } else { "✈ Networking off" }).on_hover_text("Master switch (also in the top bar): when off, nothing is sent or received — no discovery, hosting or helping. Remembered between sessions.").clicked() {
                toggle = Some(!on);
            }
            if let Some(e) = n.discovery.as_ref().and_then(|d| d.error.clone()) {
                ui.colored_label(theme::WARN, e);
            }
        });
        if let Some(on) = toggle {
            // Applied after the window (needs &mut App).
            n.status = String::new();
            n.pending_toggle = Some(on);
        }
        let net_on = n.discovery.is_some();
        if !net_on {
            theme::note(ui, "Networking is off. Turn it on to see other computers, host this render or help another one.");
        }
        ui.add_enabled_ui(net_on, |ui| {
        ui.separator();
        ui.label(egui::RichText::new("This computer").strong());
        match (&n.host, &job) {
            (Some(h), _) => {
                let (port, code) = (h.port, h.code.clone());
                let (workers, received) = { let s = h.stats.lock().unwrap(); (s.workers, s.received) };
                ui.horizontal(|ui| {
                    ui.label(format!("Hosting on port {port} · join code "));
                    ui.label(egui::RichText::new(&code).monospace().strong());
                    ui.label(format!("· {workers} helper(s) · {received} frames received"));
                });
                if ui.button("Stop hosting").clicked() {
                    n.host = None;
                }
            }
            (None, Some((cp, label, done, total))) => {
                ui.horizontal(|ui| {
                    ui.label(format!("Rendering {label} ({done}/{total})"));
                    if ui.button("Host this render").on_hover_text("Let other computers help: they need the join code shown next").clicked() {
                        match crate::netfarm::host(cp.clone()) {
                            Ok(h) => n.host = Some(h),
                            Err(e) => n.status = e,
                        }
                    }
                });
            }
            (None, None) => theme::note(ui, "Start a render (File → Render) to host it for helpers."),
        }
        ui.separator();
        ui.label(egui::RichText::new("Help another computer").strong());
        for run in &n.helping {
            let msg = run.status.lock().unwrap().clone();
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("{} · {msg} · {} frames rendered here", run.target, run.rendered.load(Ordering::Relaxed)));
                if ui.button("Stop").clicked() {
                    run.cancel.store(true, Ordering::Relaxed);
                }
            });
        }
        // One task at a time unless allowed: own render or one host.
        let busy = !n.helping.is_empty() || job.is_some();
        let can_join = !busy || allow_multi;
        let busy_why = if job.is_some() { "This computer is rendering its own job" } else { "This computer is already helping another render" };
        ui.horizontal(|ui| {
            if ui.checkbox(&mut n.allow_multi_ui, "Allow several tasks at once").on_hover_text("Let this computer help more than one render at the same time (or help while rendering its own). Off: one task at a time. Remembered.").changed() {
                n.pending_multi = Some(n.allow_multi_ui);
            }
            if busy && !allow_multi {
                theme::note(ui, format!("{busy_why}; joining another is blocked."));
            }
        });
        {
            let mut join_target: Option<String> = None;
            if let Some(d) = &n.discovery {
                let peers = d.peers();
                if peers.is_empty() {
                    theme::note(ui, "No other apps heard yet. Turn on \"Announce on network\" on the other computers too, or connect by address below.");
                }
                egui::Grid::new("net-peers").striped(true).num_columns(5).show(ui, |ui| {
                    for p in &peers {
                        ui.label(egui::RichText::new(&p.info.host).strong()).on_hover_text(format!("{} · v{}", p.addr, p.info.version));
                        ui.label(format!("{} cores · {}", p.info.cores, p.info.gpu.clone().unwrap_or_else(|| "no GPU".into())));
                        ui.label(&p.info.activity);
                        match &p.info.hosting {
                            Some(h) => {
                                ui.add(egui::ProgressBar::new(h.done as f32 / h.total.max(1) as f32).desired_width(120.).text(format!("{} {}/{}", h.label, h.done, h.total)));
                                let already = n.helping.iter().any(|r| r.target == format!("{}:{}", p.addr, h.port));
                                if ui.add_enabled(can_join && !already, egui::Button::new("Join")).on_hover_text("Enter the host's join code below first").on_disabled_hover_text(if already { "Already helping this render" } else { busy_why }).clicked() {
                                    join_target = Some(format!("{}:{}", p.addr, h.port));
                                }
                            }
                            None => {
                                ui.label("—");
                                ui.label("");
                            }
                        }
                        ui.end_row();
                    }
                });
            }
            ui.horizontal(|ui| {
                ui.label("Address");
                ui.add(egui::TextEdit::singleline(&mut n.manual).hint_text("192.168.1.20:51234").desired_width(170.)).on_hover_text("Manual connect: the host's IP and the port it shows (use this when automatic discovery is blocked)");
                ui.label("Code");
                ui.add(egui::TextEdit::singleline(&mut n.code).hint_text("123456").desired_width(70.));
                if ui.add_enabled(can_join, egui::Button::new("Connect & help")).on_disabled_hover_text(busy_why).clicked() {
                    join_target = Some(n.manual.clone());
                }
            });
            if let Some(t) = join_target {
                n.manual = t.clone();
                let code = n.code.clone();
                net_join(n, &t, &code);
            }
        }
        if !n.status.is_empty() {
            ui.separator();
            ui.label(&n.status);
        }
        });
    });
    app.net_ui.open = open;
    if let Some(on) = app.net_ui.pending_toggle.take() {
        set_networking(app, on);
    }
    if let Some(m) = app.net_ui.pending_multi.take() {
        app.prefs.net_allow_multi = m;
        let _ = app.prefs.save();
    }
}

/// A node of the network view: this computer or a discovered one.
struct NetNode {
    id: String,
    info: crate::netfarm::Announce,
    addr: String,
    me: bool,
}
/// Network view, drawn in place of a panel (Network → Network view): topology on the left
/// (this PC in the middle, others around it, helper → host links with frame counts), details
/// of the selected computer and a render-task board (jobs, their workers and stats) on the
/// right.
pub fn network_view(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, i: usize, rect: egui::Rect) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0., egui::Color32::from_rgb(10, 12, 20));
    ctx.request_repaint_after(std::time::Duration::from_millis(500));
    let n = &mut app.net_ui;
    // Gather nodes.
    let mut nodes: Vec<NetNode> = vec![];
    if let Some(d) = &n.discovery {
        let me = d.me.lock().unwrap().clone();
        nodes.push(NetNode { id: me.id.clone(), addr: "this computer".into(), info: me, me: true });
        for p in d.peers() {
            nodes.push(NetNode { id: p.info.id.clone(), addr: p.addr.to_string(), info: p.info, me: false });
        }
    }
    if n.zoom <= 0. {
        n.zoom = 1.;
    }
    if !(0.25..=0.9).contains(&n.split) {
        n.split = 0.58;
    }
    let split = rect.left() + rect.width() * n.split;
    let left = egui::Rect::from_min_max(rect.min, egui::pos2(split, rect.max.y));
    let right = egui::Rect::from_min_max(egui::pos2(split, rect.min.y), rect.max).shrink(8.);
    // Draggable divider between the map and the details.
    let divider = ui.interact(egui::Rect::from_center_size(egui::pos2(split, rect.center().y), egui::vec2(8., rect.height())), egui::Id::new(("net-split", i)), egui::Sense::drag());
    if divider.hovered() || divider.dragged() {
        ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if divider.dragged() {
        n.split = (n.split + divider.drag_delta().x / rect.width()).clamp(0.25, 0.9);
    }
    // Pan (drag the background) and zoom (wheel, about the pointer).
    let bg = ui.interact(left, egui::Id::new(("net-bg", i)), egui::Sense::click_and_drag());
    if bg.dragged() {
        n.pan += bg.drag_delta();
    }
    if bg.hovered() {
        let scroll = ctx.input(|s| s.smooth_scroll_delta.y);
        if scroll != 0. {
            let factor = (scroll * 0.002).exp();
            let new_zoom = (n.zoom * factor).clamp(0.2, 5.);
            if let Some(p) = ctx.input(|s| s.pointer.hover_pos()) {
                let c = left.center() + n.pan;
                n.pan += (p - c) * (1. - new_zoom / n.zoom);
            }
            n.zoom = new_zoom;
        }
    }
    // Which node hosts on "ip:port".
    let host_of = |target: &str| -> Option<usize> {
        let port: u16 = target.rsplit(':').next()?.parse().ok()?;
        let ip = target.rsplit_once(':').map(|x| x.0).unwrap_or("");
        nodes.iter().position(|nd| nd.info.hosting.as_ref().is_some_and(|h| h.port == port) && (nd.me || nd.addr == ip))
    };
    // Layout: hosts inside (one in the centre, several on a small inner circle), everyone else
    // on the outer ring, ordered by the direction of the host(s) they help so each host's
    // helpers form one group on its side and links do not cross; idle computers fill the gaps.
    // Dragged nodes keep their place.
    let hosts: Vec<usize> = (0..nodes.len()).filter(|&k| nodes[k].info.hosting.is_some()).collect();
    // (With networking off there are no nodes at all: nothing to centre.)
    let centre_k = if hosts.is_empty() { nodes.iter().position(|nd| nd.me).or((!nodes.is_empty()).then_some(0)) } else { None };
    let inner: Vec<usize> = if hosts.is_empty() { centre_k.into_iter().collect() } else { hosts.clone() };
    let mut world = vec![egui::Vec2::ZERO; nodes.len()];
    let mut host_angle = std::collections::HashMap::new();
    for (j, &k) in inner.iter().enumerate() {
        let a = std::f32::consts::TAU * j as f32 / inner.len() as f32 - std::f32::consts::FRAC_PI_2;
        let r = if inner.len() > 1 { 70. + 12. * inner.len() as f32 } else { 0. };
        world[k] = r * egui::vec2(a.cos(), a.sin());
        host_angle.insert(k, a);
    }
    let link_targets = |nd: &NetNode| -> Vec<usize> {
        let mut all = nd.info.helping_all.clone();
        if all.is_empty() {
            all.extend(nd.info.helping.clone());
        }
        all.iter().filter_map(|t| host_of(t)).collect()
    };
    let outer: Vec<usize> = (0..nodes.len()).filter(|k| !inner.contains(k)).collect();
    // Preferred angle: mean direction of the hosts it helps (unit-vector average); idle → none.
    let mut keyed: Vec<(usize, Option<f32>)> = outer.iter().map(|&k| {
        let ts = link_targets(&nodes[k]);
        let v = ts.iter().filter_map(|t| host_angle.get(t)).fold(egui::Vec2::ZERO, |acc, a| acc + egui::vec2(a.cos(), a.sin()));
        (k, (v.length() > 1e-3).then(|| v.y.atan2(v.x)))
    }).collect();
    keyed.sort_by(|a, b| match (a.1, b.1) {
        (Some(x), Some(y)) => x.total_cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        _ => nodes[a.0].info.host.cmp(&nodes[b.0].info.host),
    });
    let m = keyed.len().max(1);
    // Rotate the ring so the first linked group starts at its host's direction.
    let start = keyed.first().and_then(|x| x.1).unwrap_or(-std::f32::consts::FRAC_PI_2);
    let outer_r = 220. + if inner.len() > 1 { 40. } else { 0. };
    for (slot, (k, _)) in keyed.iter().enumerate() {
        let a = start + std::f32::consts::TAU * slot as f32 / m as f32;
        world[*k] = outer_r * egui::vec2(a.cos(), a.sin());
    }
    for (k, nd) in nodes.iter().enumerate() {
        if let Some(p) = n.node_pos.get(&nd.id) {
            world[k] = *p;
        }
    }
    let centre_k = centre_k.unwrap_or(usize::MAX);
    let to_screen = |w: egui::Vec2| left.center() + n.pan + w * n.zoom;
    let pos: Vec<egui::Pos2> = world.iter().map(|w| to_screen(*w)).collect();
    for (k, nd) in nodes.iter().enumerate() {
      for t in link_targets(nd) {
        let (a, b) = (pos[k], pos[t]);
        painter.line_segment([a, b], egui::Stroke::new(2., egui::Color32::from_rgb(120, 220, 140)));
        let dir = (b - a).normalized();
        let tip = b - dir * 22.;
        let side = egui::vec2(-dir.y, dir.x) * 5.;
        painter.add(egui::Shape::convex_polygon(vec![tip, tip - dir * 10. + side, tip - dir * 10. - side], egui::Color32::from_rgb(120, 220, 140), egui::Stroke::NONE));
        let frames = nodes[t].info.hosting.as_ref().and_then(|h| h.workers.iter().find(|w| w.name == nd.info.host)).map(|w| w.frames);
        if let Some(f) = frames {
            painter.text(a.lerp(b, 0.5), egui::Align2::CENTER_BOTTOM, format!("{f} frames"), egui::FontId::proportional(11.), egui::Color32::from_rgb(160, 230, 170));
        }
      }
    }
    for (k, nd) in nodes.iter().enumerate() {
        let colour = if nd.info.hosting.is_some() { egui::Color32::from_rgb(255, 200, 80) } else if nd.info.helping.is_some() { egui::Color32::from_rgb(120, 220, 140) } else if nd.info.activity.starts_with("rendering") { egui::Color32::from_rgb(110, 170, 255) } else { egui::Color32::from_gray(150) };
        let r = (if k == centre_k || nd.info.hosting.is_some() { 22. } else { 18. }) * n.zoom.sqrt();
        let selected = n.selected.as_deref() == Some(nd.id.as_str());
        painter.circle(pos[k], r, colour.gamma_multiply(0.35), egui::Stroke::new(if selected { 3. } else { 1.5 }, colour));
        painter.text(pos[k], egui::Align2::CENTER_CENTER, if nd.me { "🖥" } else { "💻" }, egui::FontId::proportional(16.), egui::Color32::WHITE);
        if nd.me {
            painter.text(pos[k] - egui::vec2(0., r + 4.), egui::Align2::CENTER_BOTTOM, "You", egui::FontId::proportional(13.), egui::Color32::from_rgb(110, 170, 255));
        }
        painter.text(pos[k] + egui::vec2(0., r + 4.), egui::Align2::CENTER_TOP, &nd.info.host, egui::FontId::proportional(12.), egui::Color32::WHITE);
        painter.text(pos[k] + egui::vec2(0., r + 19.), egui::Align2::CENTER_TOP, &nd.info.activity, egui::FontId::proportional(10.), egui::Color32::from_gray(170));
        let hit = ui.interact(egui::Rect::from_center_size(pos[k], egui::vec2(2. * r + 8., 2. * r + 8.)), egui::Id::new(("net-node", i, &nd.id)), egui::Sense::click_and_drag());
        if hit.clicked() || hit.drag_started() {
            n.selected = Some(nd.id.clone());
        }
        if hit.dragged() {
            let w = world[k] + hit.drag_delta() / n.zoom;
            n.node_pos.insert(nd.id.clone(), w);
        }
        if hit.hovered() {
            ctx.set_cursor_icon(egui::CursorIcon::Grab);
        }
    }
    // Legend.
    let legend = [("hosting a render", egui::Color32::from_rgb(255, 200, 80)), ("helping", egui::Color32::from_rgb(120, 220, 140)), ("rendering", egui::Color32::from_rgb(110, 170, 255)), ("idle", egui::Color32::from_gray(150))];
    for (k, (label, c)) in legend.iter().enumerate() {
        let p = left.left_bottom() + egui::vec2(14., -16. - 16. * k as f32);
        painter.circle_filled(p, 5., *c);
        painter.text(p + egui::vec2(10., 0.), egui::Align2::LEFT_CENTER, *label, egui::FontId::proportional(11.), egui::Color32::from_gray(190));
    }
    painter.line_segment([egui::pos2(split, rect.top()), egui::pos2(split, rect.bottom())], egui::Stroke::new(1., egui::Color32::from_gray(50)));
    // Details and task board.
    let mut close = false;
    let mut reset = false;
    let mut toggle = None;
    ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Network");
                if ui.button("✕ Close view").clicked() {
                    close = true;
                }
                if ui.button("⟲ Reset layout").on_hover_text("Re-centre, reset zoom and put every computer back in its automatic place").clicked() {
                    reset = true;
                }
            });
            theme::note(ui, "Drag the background to pan, scroll to zoom, drag a computer to move it, drag the divider to resize.");
            if nodes.is_empty() {
                theme::note(ui, "Networking is off, so no other computers are visible.");
                if ui.button("🖧 Turn networking on").clicked() {
                    toggle = Some(true);
                }
                return;
            }
            let sel = n.selected.clone().and_then(|s| nodes.iter().find(|nd| nd.id == s)).or_else(|| nodes.first());
            if let Some(nd) = sel {
                ui.separator();
                ui.label(egui::RichText::new(&nd.info.host).strong().size(16.));
                egui::Grid::new(("net-info", i)).num_columns(2).show(ui, |ui| {
                    ui.label("Address");
                    ui.label(&nd.addr);
                    ui.end_row();
                    ui.label("Version");
                    ui.label(&nd.info.version);
                    ui.end_row();
                    ui.label("CPU");
                    ui.label(format!("{} cores", nd.info.cores));
                    ui.end_row();
                    ui.label("GPU");
                    ui.label(nd.info.gpu.clone().unwrap_or_else(|| "—".into()));
                    ui.end_row();
                    ui.label("Activity");
                    ui.label(&nd.info.activity);
                    ui.end_row();
                    if let Some(h) = &nd.info.helping {
                        ui.label("Helping");
                        ui.label(h);
                        ui.end_row();
                    }
                });
            }
            ui.separator();
            ui.label(egui::RichText::new("Render tasks").strong());
            let mut any = false;
            for nd in &nodes {
                let Some(h) = &nd.info.hosting else { continue };
                any = true;
                // Farm rate over the last minute, from the host's progress.
                let samples = n.rates.entry(format!("{}|{}", nd.id, h.label)).or_default();
                let now = std::time::Instant::now();
                if samples.back().is_none_or(|s| s.1 != h.done || now.duration_since(s.0).as_secs_f64() > 2.) {
                    samples.push_back((now, h.done));
                }
                while samples.len() > 2 && now.duration_since(samples[0].0).as_secs_f64() > 60. {
                    samples.pop_front();
                }
                let farm_rate = match (samples.front(), samples.back()) {
                    (Some(a), Some(b)) if b.0 > a.0 && b.1 >= a.1 => (b.1 - a.1) as f64 / b.0.duration_since(a.0).as_secs_f64().max(1e-3) * 60.,
                    _ => 0.,
                };
                ui.group(|ui| {
                    ui.label(egui::RichText::new(format!("{} — hosted by {}", h.label, nd.info.host)).strong());
                    ui.add(egui::ProgressBar::new(h.done as f32 / h.total.max(1) as f32).text(format!("{}/{} frames", h.done, h.total)));
                    let helpers: f64 = h.workers.iter().map(|w| w.per_minute).sum();
                    let left_frames = h.total.saturating_sub(h.done);
                    if farm_rate > 0.01 {
                        let eta = left_frames as f64 / farm_rate;
                        theme::note(ui, format!("Farm: {farm_rate:.1} frames/min ({:.2} frames/s) · host ≈ {:.1}/min · helpers {helpers:.1}/min · {} worker(s) · done in ≈ {}", farm_rate / 60., (farm_rate - helpers).max(0.), h.workers.len() + 1, crate::render_jobs::hms(eta * 60.)));
                    } else {
                        theme::note(ui, "Measuring the farm rate…");
                    }
                    if h.workers.is_empty() {
                        theme::note(ui, "No helpers yet (the host renders alone).");
                    } else {
                        let total_rate: f64 = h.workers.iter().map(|w| w.per_minute).sum();
                        egui::Grid::new(("net-workers", &nd.id)).striped(true).num_columns(5).show(ui, |ui| {
                            for head in ["Worker", "Frames", "Now", "Frames/min", "Last seen"] {
                                ui.label(egui::RichText::new(head).small().strong());
                            }
                            ui.end_row();
                            for w in &h.workers {
                                ui.label(&w.name).on_hover_text(&w.addr);
                                ui.label(w.frames.to_string());
                                ui.label(w.current.map_or("—".into(), |c| format!("#{c}")));
                                ui.label(format!("{:.1}", w.per_minute));
                                ui.label(if w.idle_s < 3. { "now".into() } else { format!("{:.0} s ago", w.idle_s) });
                                ui.end_row();
                            }
                        });
                        let left_frames = h.total.saturating_sub(h.done);
                        if total_rate > 0.01 {
                            theme::note(ui, format!("Helpers together: {total_rate:.1} frames/min · ≈ {:.0} min for the remaining {left_frames} frames at that rate alone", left_frames as f64 / total_rate));
                        }
                    }
                });
            }
            if !any {
                theme::note(ui, "No render is being hosted. Start a render, then Network → Host / join… → Host this render.");
            }
        });
    });
    if close {
        app.panels[i].network_view = false;
    }
    if reset {
        let n = &mut app.net_ui;
        n.pan = egui::Vec2::ZERO;
        n.zoom = 1.;
        n.node_pos.clear();
    }
    if let Some(on) = toggle {
        set_networking(app, on);
    }
}
