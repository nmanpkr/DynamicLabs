use super::*;
use crate::dd::Dd;
use detail::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
/// Colour layers: each reads a stored channel, colours it with its own palette and blends it
/// over the base colouring. Changes recolour instantly from the retained field.
fn layers_editor(ui: &mut egui::Ui, layers: &mut Vec<detail::Layer>, i: usize) {
    use detail::{Blend, LayerSource, Palette};
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Colour layers").color(theme::MUTED));
        crate::json_io::menu(ui, &format!("layers-{i}"), "effect-layers", layers, &|l: &Vec<detail::Layer>| if l.len() > 8 { Err("at most 8 layers".into()) } else { Ok(()) });
        if ui.small_button("+ Layer").on_hover_text("Add a colouring layer (distance-estimate overlay by default). Distance and slope need Relief or Edges on; Trap needs an orbit trap; Stripe (stripe-average colouring) recalculates when first added; at deep zooms the stripe contrast is low because pixels share a long orbit prefix, so raise the layer's scale (e.g. 5–20).").clicked() && layers.len() < 8 {
            layers.push(detail::Layer::default());
        }
    });
    let (mut remove, mut up) = (None, None);
    for (k, l) in layers.iter_mut().enumerate() {
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut l.enabled, format!("{}", k + 1));
            egui::ComboBox::from_id_salt(("layer-src", i, k)).selected_text(format!("{:?}", l.source)).show_ui(ui, |ui| {
                for s in [LayerSource::Iteration, LayerSource::Distance, LayerSource::Trap, LayerSource::Slope, LayerSource::Stripe, LayerSource::Angle, LayerSource::Binary, LayerSource::Period] {
                    ui.selectable_value(&mut l.source, s, format!("{s:?}"));
                }
            });
            egui::ComboBox::from_id_salt(("layer-pal", i, k)).selected_text(format!("{:?}", l.palette)).show_ui(ui, |ui| {
                for p in [Palette::Ember, Palette::Spectrum, Palette::Grayscale, Palette::Ocean, Palette::Aurora, Palette::Carnival, Palette::Custom] {
                    ui.selectable_value(&mut l.palette, p, format!("{p:?}"));
                }
            });
            egui::ComboBox::from_id_salt(("layer-blend", i, k)).selected_text(format!("{:?}", l.blend)).show_ui(ui, |ui| {
                for b in [Blend::Normal, Blend::Multiply, Blend::Screen, Blend::Overlay, Blend::Add, Blend::Difference] {
                    ui.selectable_value(&mut l.blend, b, format!("{b:?}"));
                }
            });
            ui.add(egui::DragValue::new(&mut l.scale).speed(0.005).range(0.0001..=100.0).prefix("scale "));
            ui.add(egui::DragValue::new(&mut l.offset).speed(0.005).prefix("offset "));
            ui.add(egui::Slider::new(&mut l.opacity, 0.0..=1.0).text("opacity"));
            if k > 0 && ui.small_button("⏶").on_hover_text("Move up").clicked() {
                up = Some(k);
            }
            if ui.small_button("✕").on_hover_text("Remove layer").clicked() {
                remove = Some(k);
            }
        });
        if l.palette == Palette::Custom {
            gradient_editor(ui, &mut l.gradient, i * 100 + k + 1);
        }
    }
    if let Some(k) = up {
        layers.swap(k, k - 1);
    }
    if let Some(k) = remove {
        layers.remove(k);
    }
}
/// Gradient preview bar plus editable stops (position, colour), add/remove and reverse.
fn gradient_editor(ui: &mut egui::Ui, stops: &mut Vec<detail::Stop>, i: usize) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width().min(320.), 18.), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let steps = 96;
    for k in 0..steps {
        let x0 = rect.left() + rect.width() * k as f32 / steps as f32;
        let x1 = rect.left() + rect.width() * (k + 1) as f32 / steps as f32;
        let c = detail::gradient_colour(stops, (k as f64 + 0.5) / steps as f64);
        painter.rect_filled(egui::Rect::from_min_max(Pos2::new(x0, rect.top()), Pos2::new(x1 + 0.5, rect.bottom())), 0., c);
    }
    for s in stops.iter() {
        let x = rect.left() + rect.width() * s.at.clamp(0., 1.) as f32;
        painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], egui::Stroke::new(1.5, Color32::WHITE));
    }
    let mut remove = None;
    egui::Grid::new(("gradient-stops", i)).num_columns(3).spacing([6., 3.]).show(ui, |ui| {
        for (k, s) in stops.iter_mut().enumerate() {
            ui.color_edit_button_srgb(&mut s.rgb);
            ui.add(egui::Slider::new(&mut s.at, 0.0..=1.0).show_value(true).max_decimals(3));
            if ui.small_button("✕").on_hover_text("Remove stop").clicked() {
                remove = Some(k);
            }
            ui.end_row();
        }
    });
    if let Some(k) = remove.filter(|_| stops.len() > 2) {
        stops.remove(k);
    }
    ui.horizontal(|ui| {
        if ui.small_button("+ Stop").on_hover_text("Add a stop in the widest gap").clicked() && stops.len() < 32 {
            let mut s = stops.clone();
            s.sort_by(|a, b| a.at.total_cmp(&b.at));
            let (mut at, mut gap) = (0.5, -1.);
            for k in 0..s.len() {
                let (a, b) = (s[k].at, if k + 1 < s.len() { s[k + 1].at } else { s[0].at + 1. });
                if b - a > gap {
                    gap = b - a;
                    at = ((a + b) / 2.).rem_euclid(1.);
                }
            }
            let c = detail::gradient_colour(stops, at);
            stops.push(detail::Stop { at, rgb: [c.r(), c.g(), c.b()] });
        }
        if ui.small_button("Reverse").clicked() {
            for s in stops.iter_mut() {
                s.at = (1. - s.at).rem_euclid(1.);
            }
        }
        if ui.add(theme::reset("Reset").small()).clicked() {
            *stops = detail::default_gradient();
        }
    });
}
/// Frame the IFS attractor: centre on its bounding box with a little margin.
fn fit_ifs(c: &mut Config, aspect: f64) {
    let Some(sys) = &c.ifs else { return };
    let b = sys.bounds();
    c.center = [format!("{:.12}", (b[0] + b[1]) / 2.), format!("{:.12}", (b[2] + b[3]) / 2.)];
    c.set_log10_span(((b[1] - b[0]).max((b[3] - b[2]) * aspect) * 1.15).clamp(1e-9, 20.).log10());
}
/// Frame the whole picture this panel shows, in a panel of the given width / height.
pub fn home(v: &mut View, aspect: f64) {
    let aspect = if aspect.is_finite() && aspect > 0. { aspect } else { 1. };
    let source = v.settings.source;
    let c = &mut v.detail;
    c.reset_full_view(aspect, source == Source::Julia);
    if crate::sieves::applies(source) {
        crate::sieves::home(c, source);
        // Their own width suits a square panel; the height must fit a wide one too.
        let height = if source == Source::KochSnowflake { 1.3 } else { 1.12 };
        c.span = c.span.max(height * aspect).min(20.);
    } else if c.ifs.is_some() {
        fit_ifs(c, aspect);
    } else if c.lyapunov.is_some() {
        c.center = ["3.4".into(), "3.4".into()];
        c.set_log10_span(1.2f64.log10());
    } else if c.buddhabrot.is_some() {
        c.center = ["0".into(), "-0.4".into()];
        c.set_log10_span(3.2f64.log10());
    }
}
/// Resample a smaller region around the selected sample. This is what reveals new detail;
/// camera zoom alone only magnifies existing samples.
pub fn refine(app: &mut App, i: usize) {
    let Some(p) = app.panels[i]
        .selected
        .and_then(|j| app.panels[i].data.rows.get(j))
        .map(|r| r.fields)
    else {
        return;
    };
    let v = &mut app.experiment.views[i];
    if v.settings.source == Source::Mandelbulb {
        v.settings.bulb_center = [p[0], p[1], p[9]];
        v.settings.bulb_extent = (v.settings.bulb_extent * 0.4).max(1e-9);
        v.settings.resolution = 96;
        v.settings.steps = v.settings.steps.max(24);
    } else {
        let dx = (v.settings.bounds[1] - v.settings.bounds[0]) * 0.2;
        let dy = (v.settings.bounds[3] - v.settings.bounds[2]) * 0.2;
        v.settings.bounds = [p[0] - dx, p[0] + dx, p[1] - dy, p[1] + dy];
        v.settings.resolution = 400;
        v.settings.steps = v.settings.steps.max(1000);
    }
    app.panels[i].fit_pending = true;
    app.launch(i);
}

/// Inspector section for the dense escape-time renderer (Mandelbrot / Julia only).
pub fn section(app: &mut App, ui: &mut egui::Ui) {
    let i = app.active;
    let selected = app.panels[i]
        .selected
        .and_then(|j| app.panels[i].data.rows.get(j))
        .map(|r| r.fields);
    let canvas = app.panels[i].canvas;
    let v = &mut app.experiment.views[i];
    let s = &mut app.panels[i].detail;
    if !inspector::dense_applies(v) {
        theme::note(
            ui,
            "Available for Mandelbrot and Julia sources: an escape-time image recomputed for every view, with deep-zoom precision.",
        );
        return;
    }
    if !v.detail.enabled {
        theme::note(ui, "Choose “Pixel image” at the top of the sidebar for deep zoom.");
        return;
    }
    theme::subheading(ui, "Location");
    if ui.add(theme::reset(if v.detail.ifs.is_some() || v.detail.lyapunov.is_some() || v.detail.buddhabrot.is_some() { "Home: whole picture" } else if v.settings.source == Source::Mandelbrot { "Home: whole Mandelbrot set" } else if v.settings.source == Source::Julia { "Home: whole Julia set" } else { "Home: whole fractal" }))
        .on_hover_text("Centre and zoom out to the whole set. Clears extended zoom depth; keeps colours and quality. Does not change timeline keys.")
        .clicked() {
        home(v, canvas[0] as f64 / canvas[1].max(1) as f64);
        s.pilot_running = false;
        s.force = true;
    }
    egui::Grid::new(("dense-loc", i)).num_columns(2).spacing([8., 6.]).show(ui, |ui| {
        for k in 0..2 {
            theme::row(ui, if k == 0 { "Centre (re)" } else { "Centre (im)" }, "Decimal string; about 30 significant digits are kept for deep zoom.", |ui| {
                ui.add(egui::TextEdit::singleline(&mut v.detail.center[k]).desired_width(210.).font(egui::TextStyle::Monospace));
            });
        }
        theme::row(ui, "Depth", "log10 of the visible width of the complex plane: −3 is a span of 0.001. Mandelbrot perturbation goes beyond f64 (to −300,000) with extended-range deltas; the coordinate precision and reference-orbit cost grow with depth, except at exactly repeating centres such as c = i.", |ui| {
            let mut l = v.detail.log10_span();
            if ui.add(egui::DragValue::new(&mut l).speed(0.02).range(-(detail::MAX_DECADES as f64) - 200.0..=1.3).custom_formatter(|x, _| format!("{x:.3}"))).on_hover_text(v.detail.span_label()).changed() {
                v.detail.set_log10_span(l);
            }
        });
        if crate::sieves::applies(v.settings.source) {
            theme::row(ui,"Subdivision depth","Number of recursive construction stages.",|ui|ui.add(egui::Slider::new(&mut v.detail.iterations,1..=24)));
        } else {
        theme::row(ui, "Iteration cap", "Black pixels have not escaped within this many iterations ('unresolved'). Deeper zooms usually need more. Auto: double the cap while pixels are unresolved and escapes reach above half the cap.", |ui| {
            ui.add(egui::Slider::new(&mut v.detail.iterations, 32..=detail::MAX_ITERATIONS).logarithmic(true));
            ui.checkbox(&mut v.detail.auto_iterations, "Auto");
        });
        }
        theme::row(ui, "Precision", "Auto switches to double-double (~32 digits) below span 1e-8. f64 cannot resolve pixels below ~1e-15 relative spacing.", |ui| {
            ui.selectable_value(&mut v.detail.precision, Precision::Auto, "Auto");
            ui.selectable_value(&mut v.detail.precision, Precision::Binary64, "f64");
            ui.selectable_value(&mut v.detail.precision, Precision::DoubleDouble, "Double-double");
            ui.selectable_value(&mut v.detail.precision, Precision::Perturbation, "Perturbation").on_hover_text("One high-precision reference orbit, fast f64 per pixel. Fastest and deepest for Mandelbrot (to 1e-290). Auto picks it below span 1e-10.");
        });
        if !crate::sieves::applies(v.settings.source) {
            theme::row(ui, "3D ray march", "Replace the escape-time image with a ray-marched 3D fractal (distance estimation with soft shadows, ambient occlusion and fog). Every number here blends between timeline keys.", |ui| {
                let mut on = v.detail.raymarch.is_some();
                if ui.checkbox(&mut on, "3D fractal").changed() {
                    v.detail.raymarch = on.then(crate::raymarch::Scene::default);
                }
            });
            if let Some(scene) = &mut v.detail.raymarch {
                use crate::raymarch::Shape;
                theme::row(ui, "Shape", "Mandelbox: box and sphere folds (scale −1.5 or 2…3). Menger sponge: exact distance. Mandelbulb: power from Scale (8 when |scale| < 2).", |ui| {
                    for (s, name, scale) in [(Shape::Mandelbox, "Mandelbox", -1.5), (Shape::Menger, "Menger", 3.), (Shape::Mandelbulb, "Mandelbulb", 8.), (Shape::Sierpinski, "Sierpinski", 2.), (Shape::Zetabulb, "Zetabulb", 8.)] {
                        if ui.selectable_label(scene.shape == s, name).clicked() && scene.shape != s {
                            scene.shape = s;
                            scene.scale = scale;
                        }
                    }
                });
                if scene.shape == Shape::Zetabulb {
                    theme::row(ui, "ζ shift c", "Zetabulb (Kuzma et al. 2026): (x, y) of each point becomes ζ(x + iy + c) before the Mandelbulb steps. Im c picks the stretch of the critical line; ½ + 30.4249i sits near a zero of ζ. Rendered on the CPU (slower).", |ui| {
                        ui.add(egui::DragValue::new(&mut scene.zeta_c[0]).speed(0.01).prefix("re "));
                        ui.add(egui::DragValue::new(&mut scene.zeta_c[1]).speed(0.05).prefix("im "))
                    });
                }
                theme::row(ui, "Scale / power", "Mandelbox scale or Mandelbulb power.", |ui| ui.add(egui::DragValue::new(&mut scene.scale).speed(0.01).range(-16.0..=16.0)));
                theme::row(ui, "Iterations", "Fold/formula iterations per distance estimate.", |ui| ui.add(egui::Slider::new(&mut scene.iterations, 1..=64)));
                // Orbit camera around the target: yaw, pitch, distance.
                let off = [scene.eye[0] - scene.target[0], scene.eye[1] - scene.target[1], scene.eye[2] - scene.target[2]];
                let dist = (off[0] * off[0] + off[1] * off[1] + off[2] * off[2]).sqrt().max(1e-6);
                let (mut yaw, mut pitch, mut d) = (off[0].atan2(off[2]).to_degrees(), (off[1] / dist).asin().to_degrees(), dist);
                let mut moved = false;
                theme::row(ui, "Camera", "Orbit around the target: yaw°, pitch°, distance.", |ui| {
                    moved |= ui.add(egui::DragValue::new(&mut yaw).speed(0.5).suffix("°")).changed();
                    moved |= ui.add(egui::DragValue::new(&mut pitch).speed(0.5).range(-89.0..=89.0).suffix("°")).changed();
                    moved |= ui.add(egui::DragValue::new(&mut d).speed(0.02).range(0.01..=100.0)).changed();
                });
                if moved {
                    let (y, p) = (yaw.to_radians(), pitch.to_radians());
                    scene.eye = [scene.target[0] + d * p.cos() * y.sin(), scene.target[1] + d * p.sin(), scene.target[2] + d * p.cos() * y.cos()];
                }
                theme::row(ui, "Navigate", "Fly: drag (or arrows) to look, WASD to move, E/Space up, Q down, Shift ×4, wheel sets speed. Speed is a multiple of the distance to the nearest surface per second, so the camera slows as it approaches and can dive into any detail without passing through. Walk: gravity and collision, the eye stays Height above the surface, Space jumps. GPU (f32) blurs past ~1e-5 from the surface; switch Device to CPU to go deeper.", |ui| {
                    ui.selectable_value(&mut s.walk, false, "Fly");
                    if ui.selectable_value(&mut s.walk, true, "Walk").clicked() {
                        s.fall = 0.;
                    }
                    ui.add(egui::DragValue::new(&mut s.fly_speed).speed(0.02).range(0.02..=50.0).prefix("speed ×"));
                    if s.walk {
                        ui.add(egui::DragValue::new(&mut s.pawn_height).speed(0.001).range(1e-6..=1.0).prefix("height "));
                    }
                });
                theme::row(ui, "Target", "Point the camera looks at.", |ui| {
                    for k in 0..3 {
                        ui.add(egui::DragValue::new(&mut scene.target[k]).speed(0.01));
                    }
                });
                theme::row(ui, "Field of view", "Horizontal field of view.", |ui| ui.add(egui::Slider::new(&mut scene.fov_degrees, 5.0..=150.0).suffix("°")));
                theme::row(ui, "Light", "Direction towards the light.", |ui| {
                    for k in 0..3 {
                        ui.add(egui::DragValue::new(&mut scene.light[k]).speed(0.01).range(-1.0..=1.0));
                    }
                });
                theme::row(ui, "Quality", "Detail: surface threshold in pixel footprints (smaller = finer, slower). Steps: march budget per ray.", |ui| {
                    ui.add(egui::DragValue::new(&mut scene.detail).speed(0.01).range(0.05..=8.0).prefix("detail "));
                    ui.add(egui::DragValue::new(&mut scene.max_steps).speed(2).range(8..=2000).prefix("steps "));
                });
                theme::row(ui, "Shading", "Soft shadows and distance fog.", |ui| {
                    ui.checkbox(&mut scene.shadows, "Shadows");
                    ui.add(egui::Slider::new(&mut scene.fog, 0.0..=1.0).text("fog"));
                });
                theme::row(ui, "Device", "GPU: f32 compute shader, about 20-70x faster at 1080p (4-5x with depth of field). CPU: f64, for extreme close-ups where f32 runs out of precision. Falls back to the CPU automatically if no GPU is available.", |ui| {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut scene.gpu, true, "GPU");
                        ui.selectable_value(&mut scene.gpu, false, "CPU");
                    });
                });
                theme::row(ui, "Hybrid", "Alternate formula steps each iteration: box (Mandelbox fold, uses Scale), bulb (Mandelbulb power step, uses Power), sier (Sierpinski fold). Empty = the single shape above.", |ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut scene.hybrid).hint_text("off (e.g. box,bulb)").desired_width(140.).font(egui::TextStyle::Monospace));
                            ui.add(egui::DragValue::new(&mut scene.power).speed(0.05).range(2.0..=16.0).prefix("power "));
                        });
                        theme::presets_menu(ui, |ui| {
                            for (name, seq) in crate::raymarch::HYBRID_PRESETS {
                                if ui.button(name).on_hover_text(seq).clicked() {
 ui.close();
                                    scene.hybrid = seq.into();
                                    scene.scale = 2.;
                                }
                            }
                            if ui.small_button("Off").clicked() {
                                scene.hybrid.clear();
                            }
                        });
                    });
                });
                theme::row(ui, "Materials", "Reflect: mirror bounce (Fresnel-weighted). Glow: halo where rays pass close to the surface.", |ui| {
                    ui.add(egui::Slider::new(&mut scene.reflect, 0.0..=1.0).text("reflect"));
                    ui.add(egui::Slider::new(&mut scene.glow, 0.0..=2.0).text("glow"));
                });
                theme::row(ui, "Depth of field", "Thin-lens camera: aperture 0 = everything sharp; focus 0 = focus on the target. Rays per pixel trade smoothness for time.", |ui| {
                    ui.add(egui::DragValue::new(&mut scene.aperture).speed(0.01).range(0.0..=10.0).prefix("aperture "));
                    ui.add(egui::DragValue::new(&mut scene.focus).speed(0.02).range(0.0..=1000.0).prefix("focus "));
                    ui.add(egui::DragValue::new(&mut scene.dof_samples).range(1..=64).prefix("rays "));
                });
                theme::row(ui, "Colours", "Surface base, orbit-trap accent and background.", |ui| {
                    ui.color_edit_button_srgb(&mut scene.base);
                    ui.color_edit_button_srgb(&mut scene.accent);
                    ui.color_edit_button_srgb(&mut scene.background);
                });
            }
            theme::row(ui, "Lyapunov", "Markus–Lyapunov fractal: the logistic map driven by an A/B sequence, with a = horizontal and b = vertical coordinate. Gold = stable (λ < 0), blue = chaotic. Interesting region: a, b in 2…4.", |ui| {
                let mut on = v.detail.lyapunov.is_some();
                if ui.checkbox(&mut on, "Lyapunov").changed() {
                    v.detail.lyapunov = on.then(crate::lyapunov::Lyapunov::default);
                    if on {
                        v.detail.raymarch = None;
                        v.detail.ifs = None;
                        v.detail.center = ["3.4".into(), "3.4".into()];
                        v.detail.set_log10_span(1.2f64.log10());
                    }
                }
            });
            if let Some(ly) = &mut v.detail.lyapunov {
                theme::row(ui, "Sequence", "Letters A and B: which parameter drives each step.", |ui| {
                    ui.vertical(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut ly.sequence).desired_width(160.).font(egui::TextStyle::Monospace));
                        theme::presets_menu(ui, |ui| {
                            for (name, seq) in crate::lyapunov::PRESETS {
                                if ui.button(name).on_hover_text(seq).clicked() {
 ui.close();
                                    ly.sequence = seq.into();
                                }
                            }
                        });
                    });
                });
                theme::row(ui, "Quality", "Warm-up iterations, measured iterations, colour contrast.", |ui| {
                    ui.add(egui::DragValue::new(&mut ly.warmup).range(0..=100_000).prefix("warm-up "));
                    ui.add(egui::DragValue::new(&mut ly.iterations).range(1..=100_000).prefix("measure "));
                    ui.add(egui::DragValue::new(&mut ly.contrast).speed(0.02).range(0.05..=20.0).prefix("contrast "));
                });
            }
            theme::row(ui, "Buddhabrot", "Orbit density of the Mandelbrot set: where escaping orbits travel, summed over millions of random c. Each colour channel has its own iteration limit (Nebulabrot). Anti = orbits that never escape. Slow: raise samples for less noise.", |ui| {
                let mut on = v.detail.buddhabrot.is_some();
                if ui.checkbox(&mut on, "Buddhabrot").changed() {
                    v.detail.buddhabrot = on.then(crate::buddhabrot::Buddhabrot::default);
                    if on {
                        v.detail.raymarch = None;
                        v.detail.ifs = None;
                        v.detail.lyapunov = None;
                        v.detail.center = ["0".into(), "-0.4".into()];
                        v.detail.set_log10_span(3.2f64.log10());
                    }
                }
            });
            if let Some(bb) = &mut v.detail.buddhabrot {
                theme::row(ui, "Limits", "Maximum iterations for the red, green and blue channels, and the minimum orbit length counted.", |ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            for (k, name) in ["R ", "G ", "B "].into_iter().enumerate() {
                                ui.add(egui::DragValue::new(&mut bb.limits[k]).range(2..=1_000_000).speed(10).prefix(name));
                            }
                            ui.add(egui::DragValue::new(&mut bb.min_iterations).range(0..=100_000).prefix("min "));
                        });
                        theme::presets_menu(ui, |ui| {
                            for (name, l) in crate::buddhabrot::PRESETS {
                                if ui.button(name).clicked() {
 ui.close();
                                    bb.limits = l;
                                }
                            }
                        });
                    });
                });
                theme::row(ui, "Sampling", "Millions of sampled orbits (time grows linearly; noise falls as 1/√samples). Metropolis concentrates samples on orbits crossing a zoomed view — many times faster when zoomed in; it has no effect on full views.", |ui| {
                    ui.add(egui::DragValue::new(&mut bb.samples_millions).range(0.01..=1000.0).speed(0.1).suffix(" M"));
                    ui.checkbox(&mut bb.metropolis, "Metropolis");
                    ui.add(egui::DragValue::new(&mut bb.seed).prefix("seed "));
                });
                theme::row(ui, "Look", "Anti-Buddhabrot, upright orientation (real axis vertical), exposure and gamma.", |ui| {
                    ui.checkbox(&mut bb.anti, "Anti");
                    ui.checkbox(&mut bb.rotate, "Upright");
                    ui.add(egui::DragValue::new(&mut bb.exposure).range(0.01..=100.0).speed(0.02).prefix("exposure "));
                    ui.add(egui::DragValue::new(&mut bb.gamma).range(0.1..=3.0).speed(0.01).prefix("gamma "));
                });
            }
            theme::row(ui, "IFS / flame", "Draw an iterated function system by the chaos game in this view (centre and depth pan/zoom it): weighted affine maps, optionally followed by a flame variation, coloured per map and log-density tone mapped.", |ui| {
                let mut on = v.detail.ifs.is_some();
                if ui.checkbox(&mut on, "IFS").changed() {
                    v.detail.ifs = on.then(crate::ifs::System::default);
                    v.detail.raymarch = None;
                    if on {
                        fit_ifs(&mut v.detail, canvas[0] as f64 / canvas[1].max(1) as f64);
                    }
                }
            });
            if v.detail.ifs.is_some() {
                theme::row(ui, "Preset", "Classic IFS and flame examples; Fit frames the attractor.", |ui| {
                    theme::presets_menu(ui, |ui| {
                        for name in crate::ifs::PRESETS {
                            if ui.button(name).clicked() {
 ui.close();
                                v.detail.ifs = crate::ifs::preset(name);
                                fit_ifs(&mut v.detail, canvas[0] as f64 / canvas[1].max(1) as f64);
                            }
                        }
                    });
                    if ui.button("⛶ Fit").on_hover_text("Frame the whole attractor").clicked() {
                        fit_ifs(&mut v.detail, canvas[0] as f64 / canvas[1].max(1) as f64);
                    }
                });
                let sys = v.detail.ifs.as_mut().unwrap();
                theme::row(ui, "Quality / tone", "Points per pixel, brightness and gamma of the log-density mapping.", |ui| {
                    ui.add(egui::DragValue::new(&mut sys.density).speed(1.).range(0.5..=2000.0).prefix("density "));
                    ui.add(egui::DragValue::new(&mut sys.smooth).speed(0.1).range(0.0..=20.0).prefix("smooth ").suffix(" px")).on_hover_text("Density-aware smoothing: sparse, noisy areas are averaged over up to this many pixels; dense detail stays sharp. 0 = off (raw chaos game).");
                    ui.add(egui::DragValue::new(&mut sys.brightness).speed(0.02).range(0.05..=20.0).prefix("bright "));
                    ui.add(egui::DragValue::new(&mut sys.gamma).speed(0.02).range(0.5..=5.0).prefix("γ "));
                });
                let mut remove = None;
                for (k, map) in sys.maps.iter_mut().enumerate() {
                    theme::row(ui, &format!("Map {}", k + 1), "x′ = a·x + b·y + e, y′ = c·x + d·y + f, then the variation; weight sets how often it is chosen, hue its colour.", |ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                for (label, x) in [("a", &mut map.a), ("b", &mut map.b), ("c", &mut map.c), ("d", &mut map.d), ("e", &mut map.e), ("f", &mut map.f)] {
                                    ui.add(egui::DragValue::new(x).speed(0.005).prefix(format!("{label} ")).max_decimals(3));
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(&mut map.weight).speed(0.01).range(0.0..=100.0).prefix("w "));
                                ui.add(egui::DragValue::new(&mut map.hue).speed(0.01).range(0.0..=1.0).prefix("hue "));
                                use crate::ifs::Variation::*;
                                egui::ComboBox::from_id_salt(("ifs-var", i, k)).selected_text(format!("{:?}", map.variation)).show_ui(ui, |ui| {
                                    for var in [Linear, Sinusoidal, Spherical, Swirl, Horseshoe, Polar] {
                                        ui.selectable_value(&mut map.variation, var, format!("{var:?}"));
                                    }
                                });
                                if ui.small_button("✕").on_hover_text("Remove map").clicked() {
                                    remove = Some(k);
                                }
                            });
                        });
                    });
                }
                if let Some(k) = remove.filter(|_| sys.maps.len() > 1) {
                    sys.maps.remove(k);
                }
                theme::row(ui, "", "", |ui| {
                    if ui.small_button("+ Map").clicked() && sys.maps.len() < 32 {
                        let mut m = sys.maps.last().cloned().unwrap();
                        m.e += 0.3;
                        m.hue = (m.hue + 0.3).fract();
                        sys.maps.push(m);
                    }
                });
            }
            theme::row(ui, "Interior check", "Periodicity checking: stop iterating once an orbit is captured by a cycle, so interior (black) pixels stop early instead of running to the iteration cap. Pixel-identical results; measured 55–68× faster on minibrot interiors.", |ui| {
                ui.checkbox(&mut v.detail.periodicity, "Detect interior early");
            });
            let gpu_help = if v.detail.ifs.is_some() {
                "GPU accelerates sampling and density smoothing for tinted, contractive linear IFS such as lace snowflakes. Deep views are normalized with CPU arbitrary precision first. Audio effects and antialiasing are preserved. Unsupported maps, insufficient f32 precision, smoothing above 8 pixels or GPU buffer limits fall back to CPU; the image status reports the actual backend."
            } else {
                "Compute Mandelbrot and supported custom formulas on the GPU. Mandelbrot uses approximate f32 perturbation around a CPU reference orbit, down to span 1e-30 and at most 1,000,000 iterations. Sampled CPU checks reject detected inaccurate Mandelbrot frames. Unsupported orbit layers or unavailable hardware fall back to CPU. Sampling does not certify every pixel; use CPU for strict reference comparisons."
            };
            theme::row(ui, "GPU", gpu_help, |ui| {
                ui.checkbox(&mut v.detail.gpu, "Use GPU when possible").on_hover_text(gpu_help);
            });
            theme::row(ui, "Formula", "Custom escape-time recurrence z ← f(z, c): + − * / ^, i, pi, e, z, c and sin cos tan sinh cosh exp log sqrt abs conj re im norm. Separate formulas with ';' for a hybrid that alternates them per iteration (e.g. z^2 + c; abs(z)^2 + c). Empty = built-in z² + c (deep zoom, relief). Custom formulas run in f64 to span ~1e-13, then automatically by perturbation to ~1e-300 for any formula (with BLA for complex-differentiable, single-stage formulas) (Mode › Deep zoom); with Deep zoom off, arithmetic-only formulas use double-double to ~1e-28; on a Julia panel z starts at the pixel and c is the Julia parameter.", |ui| {
                ui.vertical(|ui| {
                    let (draft, applied) = s.formula_draft.get_or_insert_with(|| (v.detail.formula.clone(), v.detail.formula.clone()));
                    // Loading a view, scrubbing the timeline, or an API edit can change the applied formula.
                    if *applied != v.detail.formula {
                        *draft = v.detail.formula.clone();
                        *applied = v.detail.formula.clone();
                    }
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(draft).hint_text("z^2 + c (built-in)").desired_width(210.).font(egui::TextStyle::Monospace));
                        let valid = draft.trim().is_empty() || crate::formula::Program::parse(draft).is_ok();
                        if ui.add_enabled(*draft != *applied && valid, theme::action("Apply"))
                            .on_hover_text("Apply this formula to the render. Typing alone does not change it.")
                            .clicked()
                        {
                            v.detail.formula = draft.clone();
                            *applied = draft.clone();
                            s.force = true;
                        }
                    });
                    if !draft.trim().is_empty() {
                        if let Err(error) = crate::formula::Program::parse(draft) {
                            theme::warn(ui, error);
                        }
                    }
                    theme::presets_menu(ui, |ui| {
                        for p in crate::formula::PRESETS {
                            if ui.button(p.name).on_hover_text(p.formula).clicked() {
 ui.close();
                                v.detail.formula = if p.name == "Mandelbrot" { String::new() } else { p.formula.into() };
                                *draft = v.detail.formula.clone();
                                *applied = v.detail.formula.clone();
                                v.detail.formula_z0 = p.z0;
                                v.detail.formula_pixel_z = p.pixel_z;
                                v.detail.formula_converge = p.converge;
                                // Convergent methods wander far before settling: don't treat that as escape.
                                v.detail.formula_bailout = if p.converge { 1e6 } else { 2. };
                                if p.pixel_z {
                                    v.detail.center = ["0".into(), "0".into()];
                                    v.detail.set_log10_span(0.6);
                                }
                            }
                        }
                    });
                });
            });
            if !v.detail.formula.trim().is_empty() {
                theme::row(ui, "Start z₀", "Starting value for Mandelbrot-style formulas; use a critical point of f (where f′ = 0).", |ui| {
                    ui.add(egui::DragValue::new(&mut v.detail.formula_z0[0]).speed(0.01));
                    ui.add(egui::DragValue::new(&mut v.detail.formula_z0[1]).speed(0.01));
                });
                theme::row(ui, "Bailout", "Escape radius for the custom formula.", |ui| ui.add(egui::DragValue::new(&mut v.detail.formula_bailout).speed(0.1).range(1.0..=1e10)));
                theme::row(ui, "Mode", "Newton plane: the pixel is the starting z and Start z₀ becomes the constant c. Root basins: also stop when z converges, colouring each basin by its root and shading by speed (Newton, Nova).", |ui| {
                    ui.checkbox(&mut v.detail.formula_pixel_z, "Newton plane");
                    ui.checkbox(&mut v.detail.formula_converge, "Root basins");
                    ui.checkbox(&mut v.detail.formula_perturbation, "Deep zoom").on_hover_text("Perturbation for typed formulas: below f64's resolution, iterate each pixel's difference from one arbitrary-precision reference orbit, op by op (exact difference rules for every operation, including sin, cos, tan, sinh, cosh, exp, log, sqrt and general powers; the reference orbit uses arbitrary-precision versions of those functions). Reaches about span 1e-300 on Mandelbrot-style, Julia and Newton planes, in escape or root-basin mode. Verified: typed z² + c matches the built-in renderer at 1e-100; Newton basins, Julia and Burning Ship match double-double at 1e-22…1e-25. Off: double-double to about 1e-28.");
                });
                if let Err(e) = crate::formula::Program::parse(&v.detail.formula) {
                    ui.label("");
                    theme::warn(ui, e);
                    ui.end_row();
                }
            }
        }
    });
    if let Err(e) = v.detail.validate() {
        theme::warn(ui, e);
    }
    let pixel = v.detail.span / if v.detail.preview_width == 0 { 1600 } else { v.detail.preview_width } as f64;
    let magnitude = v
        .detail
        .center
        .iter()
        .filter_map(|c| Dd::parse(c).ok())
        .map(|x| x.value().abs())
        .fold(1., f64::max);
    let perturbation = v.settings.source == Source::Mandelbrot && matches!(v.detail.precision, Precision::Auto | Precision::Perturbation);
    if pixel < magnitude * 1e-27 && !perturbation {
        theme::warn(
            ui,
            "Approaching the double-double precision limit at this coordinate; neighbouring pixels may become indistinguishable.",
        );
    }
    if let Some(field) = s.field.clone() {
        if ui.add(theme::action("⮋ Export raw data (PFM)").small()).on_hover_text("Write the last frame's per-pixel data (smooth iteration, distance estimate, orbit-trap distance) as a 32-bit float PFM with a JSON sidecar to desktop/exports, for colouring or compositing elsewhere.").clicked() {
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let path = crate::root().join("exports").join(format!("raw-panel{}-{stamp}", i + 1));
            match std::fs::create_dir_all(crate::root().join("exports")).map_err(|e| e.to_string()).and_then(|_| detail::export_field(&field, &v.detail, &path)) {
                Ok(p) => s.status = format!("Raw data written to {}", p.display()),
                Err(e) => s.status = e,
            }
        }
    }
    theme::note(ui, "Preview size and antialiasing are in the Quality section.");
    if ui.add(theme::action("Discover minibrots / Julia likeness…")).on_hover_text("Search this view for miniature copies of the set and Julia-set similarity").clicked() {
        app.discover.open = true;
    }
    ui.checkbox(&mut v.detail.bla, "Bilinear approximation (BLA)")
        .on_hover_text("Perturbation renders skip stretches within per-pixel validity radii. Speed and numerical agreement depend on the location; this is not a guarantee of pixel identity. Replaces series approximation when on.");
    ui.add_enabled(v.detail.bla, egui::Checkbox::new(&mut v.detail.quadratic_skipping, "Quadratic skipping (experimental)"))
        .on_hover_text("Retain second-order terms to skip longer stretches on the CPU. The experimental float32 GPU path uses them only at spans 1e-18 to 1e-30. Invalid shortcuts fall back to linear or ordinary perturbation. Extended-range CPU frames retain their existing method.");
    ui.add_enabled(!v.detail.bla, egui::Checkbox::new(&mut v.detail.series_approximation, "Series approximation (deep zooms)"))
        .on_hover_text("Perturbation renders skip the iterations all pixels share, using a cubic series checked against exact perturbation at probe points every frame. Turn off to compare or to rule it out.")
        .on_disabled_hover_text("BLA is on and supersedes series approximation");
    theme::subheading(ui, "Surface shading");
    egui::Grid::new(("dense-shading", i)).num_columns(2).spacing([8., 6.]).show(ui, |ui| {
        theme::row(ui, "Relief", "Slope lighting from the distance-estimate gradient: an embossed, 3-D look. Cosmetic — escape counts are unchanged.", |ui| ui.add(egui::Slider::new(&mut v.detail.relief, 0. ..=1.)));
        theme::row(ui, "Light angle", "Direction the relief is lit from (radians).", |ui| ui.add(egui::Slider::new(&mut v.detail.light_angle, -3.14159..=3.14159)));
        theme::row(ui, "Edge ink", "Darken pixels within ~1 pixel of the boundary (distance estimate): crisp filaments and outlines.", |ui| ui.add(egui::Slider::new(&mut v.detail.edges, 0. ..=1.)));
    });
    theme::subheading(ui, "Colouring");
    if let Some(point) = &s.inspection {
        ui.label(format!(
            "Pixel sample: {} at iteration {} / {}",
            if point.escaped {
                "escaped"
            } else {
                "not escaped at cap"
            },
            point.iteration,
            point.iteration_cap
        ));
        ui.monospace(format!(
            "c = {}\n    {}i",
            point.coordinate[0], point.coordinate[1]
        ));
        if let Some(d) = point.distance_estimate {
            ui.small(format!(
                "Exterior distance estimate ≈ {d:.5e} (not a certified bound)"
            ));
        }
    }
    ui.checkbox(&mut v.detail.show_unresolved,"Highlight samples at iteration limit").on_hover_text("Diagnostic: magenta replaces the dark colour of samples that have not escaped at the chosen cap. They may be interior or may need more iterations; no noise filter removes them.");
    ui.horizontal(|ui| {
        ui.label("CPU workers");
        ui.add(egui::DragValue::new(&mut v.detail.workers).range(0..=256));
        ui.small("0 = all available cores");
    });
    ui.horizontal(|ui| {
        ui.menu_button("Looks ⏷", |ui| {
            ui.label(egui::RichText::new("Colouring only — location and iterations are kept").small().weak());
            if ui.button("Deep-zoom video (vivid bands + relief)").on_hover_text("Carnival palette repeating every 40 iterations from the frame's lowest count, slope lighting and dark edges: the look of classic deep-zoom videos").clicked() {
                let d = &mut v.detail;
                d.palette = Palette::Carnival;
                d.palette_scale = 1. / 40.;
                d.log_colour = false;
                d.histogram = false;
                d.relative_colour = true;
                d.banded = false;
                d.relief = 0.6;
                d.edges = 0.35;
                ui.close();
            }
            if ui.button("Calm gradient (smooth, no relief)").on_hover_text("Ocean palette over broad bands with log scaling, no lighting").clicked() {
                let d = &mut v.detail;
                d.palette = Palette::Ocean;
                d.palette_scale = 1. / 400.;
                d.log_colour = true;
                d.histogram = false;
                d.relief = 0.;
                d.edges = 0.;
                ui.close();
            }
        }).response.on_hover_text("Ready-made colourings. Changes colours and lighting only (Ctrl+Z undoes).");
        ui.separator();
        ui.selectable_value(&mut v.detail.palette, Palette::Ember, "Ember");
        ui.selectable_value(&mut v.detail.palette, Palette::Spectrum, "Spectrum");
        ui.selectable_value(&mut v.detail.palette, Palette::Grayscale, "Grayscale");
        ui.selectable_value(&mut v.detail.palette, Palette::Ocean, "Ocean");
        ui.selectable_value(&mut v.detail.palette, Palette::Aurora, "Aurora");
        ui.selectable_value(&mut v.detail.palette, Palette::Carnival, "Carnival").on_hover_text("Vivid hues with dark seams: the classic deep-zoom video look");
        ui.selectable_value(&mut v.detail.palette, Palette::Custom, "Custom").on_hover_text("Edit your own gradient below");
    });
    if v.detail.palette == Palette::Custom {
        gradient_editor(ui, &mut v.detail.gradient, i);
    }
    ui.horizontal(|ui| {
        let mut on = v.detail.trap.is_some();
        if ui.checkbox(&mut on, "Orbit trap").on_hover_text("Colour by how close each orbit comes to a shape (Ultra Fractal style). Evaluated by replaying each orbit: in f64 down to span 1e-12, then by perturbation around the frame's reference down to ~1e-300 (built-in z² + c). Mix and scale recolour instantly.").changed() {
            v.detail.trap = on.then_some(detail::Trap { shape: detail::TrapShape::Point, center: [0., 0.], radius: 0.5 });
        }
        if let Some(tr) = &mut v.detail.trap {
            use detail::TrapShape::*;
            egui::ComboBox::from_id_salt(("trap-shape", i)).selected_text(format!("{:?}", tr.shape)).show_ui(ui, |ui| {
                for s in [Point, Circle, Cross, Line] {
                    ui.selectable_value(&mut tr.shape, s, format!("{s:?}"));
                }
            });
            ui.add(egui::DragValue::new(&mut tr.center[0]).speed(0.005).prefix("x "));
            ui.add(egui::DragValue::new(&mut tr.center[1]).speed(0.005).prefix("y "));
            if tr.shape == Circle {
                ui.add(egui::DragValue::new(&mut tr.radius).speed(0.005).range(0.0..=10.0).prefix("r "));
            }
        }
    });
    layers_editor(ui, &mut v.detail.layers, i);
    if v.detail.layers.iter().any(|l| l.enabled && l.source == detail::LayerSource::Stripe) {
        theme::row(ui, "Stripe layer", "Which orbit average the Stripe layer shows: Stripe (Härkönen, flowing stripes), Triangle inequality average (Ultra Fractal TIA, soft glowing filaments) or Curvature average (bends of the orbit). Changing it recalculates.", |ui| {
            for (a, name) in [(detail::Average::Stripe, "Stripe"), (detail::Average::Triangle, "Triangle (TIA)"), (detail::Average::Curvature, "Curvature"), (detail::Average::ExternalAngle, "External angle"), (detail::Average::ExternalGrid, "Böttcher grid")] {
                ui.selectable_value(&mut v.detail.average, a, name);
            }
        });
    }
    if v.detail.trap.is_some() {
        ui.horizontal(|ui| {
            ui.add(egui::Slider::new(&mut v.detail.trap_mix, 0.0..=1.0).text("trap mix"));
            ui.add(egui::DragValue::new(&mut v.detail.trap_scale).speed(0.02).range(0.01..=50.0).prefix("scale "));
        });
    }
    ui.horizontal(|ui|{ui.label("Colour cycle");ui.add(egui::DragValue::new(&mut v.detail.palette_offset).speed(0.005));ui.checkbox(&mut v.detail.log_colour,"Log colour scale").on_hover_text("Compress the palette's dependence on iteration count. Useful when deep zooms span large counts; this does not change the escape calculation.");ui.checkbox(&mut v.detail.histogram,"Histogram").on_hover_text("Histogram-equalised colouring: colour each pixel by its rank among the frame's escaped pixels, so the palette is spread evenly over the visible detail (one cycle over the full range). Recolours instantly.");ui.checkbox(&mut v.detail.relative_colour,"Relative to frame").on_hover_text("Start the palette at this frame's lowest escape count, so very deep frames are not washed out. Colour-only changes recolour instantly without recalculating.");});
    egui::Grid::new(("dense-colour", i))
        .num_columns(2)
        .spacing([8., 6.])
        .show(ui, |ui| {
            let unit = if v.detail.log_colour { " log steps" } else { " iterations" };
            theme::row(
                ui,
                "Colour repeats every",
                "How many (smooth) iterations one full trip through the palette takes. Small = dense, psychedelic bands (deep-zoom videos use ~20–60); large = broad, calm gradients. Colour-only: recolours instantly.",
                |ui| {
                    let mut n = 1. / v.detail.palette_scale.max(1e-7);
                    let speed = n * 0.01;
                    if ui.add(egui::DragValue::new(&mut n).range(1.0..=1e7).speed(speed).max_decimals(1).suffix(unit)).changed() {
                        v.detail.palette_scale = 1. / n.clamp(1., 1e7);
                    }
                },
            );
            theme::row(
                ui,
                "Bands",
                "Quantise colours into bands for a simpler, poster-like image.",
                |ui| {
                    ui.checkbox(&mut v.detail.banded, "");
                    ui.add_enabled(
                        v.detail.banded,
                        egui::Slider::new(&mut v.detail.band_width, 0.1..=100.).logarithmic(true),
                    );
                },
            );
        });
    ui.horizontal(|ui| {
        if ui.add(theme::action("⏵ Render now (F5)")).clicked() {
            s.force = true;
        }
        if ui
            .button("Cancel")
            .on_hover_text("Stop the current preview and pause live updates.")
            .clicked()
        {
            s.cancel.store(true, Ordering::Relaxed);
            v.detail.realtime = false;
            s.pilot_running = false;
        }
        if ui
            .button("Reset view")
            .on_hover_text("Back to the whole set (centre −0.5, span 3.2).")
            .clicked()
        {
            v.detail = Config {
                enabled: true,
                ..Config::default()
            };
            s.pilot_running = false;
            s.force = true;
        }
    });
    if !s.status.is_empty() {
        theme::note(ui, s.status.clone());
    }
    ui.collapsing("Zoom autopilot", |ui| {
        theme::note(ui, "Flies from the current location to a target, frame by frame. Alt-click the image to set the target.");
        egui::Grid::new(("dense-target", i)).num_columns(2).spacing([8., 6.]).show(ui, |ui| {
            for k in 0..2 {
                theme::row(ui, if k == 0 { "Target (re)" } else { "Target (im)" }, "Decimal string.", |ui| {
                    ui.add(egui::TextEdit::singleline(&mut v.detail.target[k]).desired_width(200.).font(egui::TextStyle::Monospace));
                });
            }
            theme::row(ui, "Target span", "Span at the end of the flight.", |ui| {
                let speed = v.detail.target_span * 0.01;
                ui.add(egui::DragValue::new(&mut v.detail.target_span).speed(speed).range(detail::MIN_SPAN..=20.).custom_formatter(|v, _| format!("{v:.6e}")));
            });
            theme::row(ui, "Frames", "Number of steps in the flight (also used by pre-rendered zoom sequences).", |ui| ui.add(egui::Slider::new(&mut v.detail.flight_frames, 2..=1200)));
            theme::row(ui, "Auto iterations", "Raise the iteration cap as the span shrinks.", |ui| ui.checkbox(&mut v.detail.flight_auto_iterations, ""));
        });
        if ui.add_enabled(selected.is_some(), egui::Button::new("Use selected sample as target")).on_disabled_hover_text("Select a sample in the point view first.").clicked() {
            if let Some(p) = selected {
                v.detail.target = [Dd::from(p[0]).decimal(), Dd::from(p[1]).decimal()];
            }
        }
        ui.horizontal(|ui| {
            if ui.add(theme::action("⏵ Start flight")).clicked() {
                match v.detail.validate() {
                    Ok(()) => {
                        s.plan = Some(Plan { start: v.detail.clone(), frames: v.detail.flight_frames });
                        s.pilot_frame = 0;
                        s.pilot_running = true;
                        s.force = true;
                    }
                    Err(e) => s.status = e,
                }
            }
            if ui.add_enabled(s.plan.is_some(), egui::Button::new(if s.pilot_running { "⏸ Pause" } else { "⏵ Resume" })).clicked() {
                s.pilot_running = !s.pilot_running;
                s.force = true;
            }
            if ui.add_enabled(s.plan.is_some(), egui::Button::new("⏹ Stop")).clicked() {
                s.pilot_running = false;
                s.plan = None;
            }
        });
        if let Some(plan) = &s.plan {
            ui.add(egui::ProgressBar::new(s.pilot_frame as f32 / plan.frames.max(1) as f32).text(format!("Frame {}/{} — advances when each frame finishes", s.pilot_frame, plan.frames)));
        }
    });
}
/// Where a rendered image of `size` belongs in `rect`: the view's span is its width, so it
/// spans the panel's width at its own aspect, centred (cropped or letterboxed vertically).
/// Never stretched, so a panel resize keeps the geometry right until the next render arrives.
/// Preview height: the fixed custom height when set (and the width is not native), otherwise
/// the panel's aspect ratio applied to `width`.
pub fn preview_height(c: &detail::Config, width: usize, panel: [f64; 2]) -> usize {
    let most = detail::MAX_PREVIEW_SIDE.min(detail::MAX_PREVIEW_PIXELS / width.max(1));
    if c.preview_height > 0 && c.preview_width > 0 {
        c.preview_height.clamp(1, most)
    } else {
        ((width as f64 * panel[1] / panel[0].max(1.)).round() as usize).clamp(1, most)
    }
}
pub fn fit_width(rect: egui::Rect, size: [usize; 2]) -> egui::Rect {
    let h = rect.width() * size[1].max(1) as f32 / size[0].max(1) as f32;
    egui::Rect::from_center_size(rect.center(), egui::vec2(rect.width(), h))
}
pub fn draw(
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: egui::Rect,
    response: &egui::Response,
    view: &mut View,
    state: &mut State,
) {
    let c = &mut view.detail;
    let mut manual = false;
    if let Some(scene) = c.raymarch.as_mut() {
        // First-person camera: drag or arrows look, WASD move, E/Space up, Q down, Shift
        // faster, wheel sets speed. Walk mode adds gravity (Space jumps).
        let mut look = [0.; 2];
        let can_start = ctx
            .input(|s| s.pointer.interact_pos())
            .is_none_or(|p| ctx.layer_id_at(p) == Some(painter.layer_id()));
        for event in ctx.input(|s| s.events.clone()) {
            match event {
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, .. }
                    if can_start && !state.tool_active && rect.contains(pos) => state.drag = Some(pos),
                egui::Event::PointerMoved(pos) => {
                    if let Some(old) = state.drag {
                        let d = pos - old;
                        let k = scene.fov_degrees.to_radians() / rect.width().max(1.) as f64;
                        look[0] -= d.x as f64 * k;
                        look[1] -= d.y as f64 * k;
                        state.drag = Some(pos);
                    }
                }
                egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, .. } | egui::Event::PointerGone => state.drag = None,
                _ => {}
            }
        }
        let dt = ctx.input(|s| s.stable_dt).clamp(0.005, 0.05) as f64;
        let mut walk = [0.; 3];
        let mut boost = 1.;
        if (response.hovered() || state.drag.is_some()) && !ctx.egui_wants_keyboard_input() {
            let key = |k| ctx.input(|s| s.key_down(k)) as i32 as f64;
            walk = [key(egui::Key::W) - key(egui::Key::S), key(egui::Key::D) - key(egui::Key::A), (key(egui::Key::E).max(key(egui::Key::Space))) - key(egui::Key::Q)];
            look[0] += (key(egui::Key::ArrowLeft) - key(egui::Key::ArrowRight)) * dt * 1.5;
            look[1] += (key(egui::Key::ArrowUp) - key(egui::Key::ArrowDown)) * dt * 1.5;
            if ctx.input(|s| s.modifiers.shift) {
                boost = 4.;
            }
            let scroll = ctx.input(|s| s.smooth_scroll_delta.y) as f64;
            if scroll != 0. {
                state.fly_speed = (state.fly_speed * (scroll * 0.002).exp()).clamp(0.02, 50.);
            }
            if ctx.input(|s| s.key_pressed(egui::Key::F5)) {
                state.force = true;
            }
        }
        let active = look != [0.; 2] || walk != [0.; 3] || state.walk;
        if active {
            let before = (scene.eye, scene.target);
            let pawn = state.walk.then_some((state.pawn_height, &mut state.fall));
            scene.fly(look, walk, state.fly_speed * boost, dt, pawn);
            if (scene.eye, scene.target) != before {
                manual = true;
                ctx.request_repaint();
            }
        }
    } else if !view.visual.sphere.enabled {
    if response.hovered() {
        let scroll = ctx.input(|s| s.smooth_scroll_delta.y);
        // Ctrl + wheel zooms about the current centre (egui reports it as a zoom gesture).
        let ctrl_zoom = ctx.input(|s| if s.modifiers.command { s.zoom_delta() as f64 } else { 1. });
        if (ctrl_zoom - 1.).abs() > 1e-6 || (scroll != 0. && ctx.input(|s| s.modifiers.command)) {
            let factor = if (ctrl_zoom - 1.).abs() > 1e-6 { 1. / ctrl_zoom } else { (-scroll as f64 * 0.003).exp() };
            if let Err(e) = c.zoom(factor, [0.; 2]) {
                state.status = e;
            }
            manual = true;
        } else if scroll != 0. {
            let pos = ctx
                .input(|s| s.pointer.hover_pos())
                .unwrap_or(rect.center());
            let anchor = [
                (pos.x - rect.center().x) as f64 / rect.width() as f64,
                (rect.center().y - pos.y) as f64 / rect.width() as f64,
            ];
            if let Err(e) = c.zoom((-scroll as f64 * 0.003).exp(), anchor) {
                state.status = e;
            }
            manual = true;
        }
        if !ctx.egui_wants_keyboard_input() {
            let dt = ctx.input(|s| s.stable_dt).clamp(0.01, 0.05) as f64;
            let key = |k| ctx.input(|s| s.key_down(k));
            let dx = (key(egui::Key::D) as i32 - key(egui::Key::A) as i32) as f64 * dt * 0.5;
            let dy = (key(egui::Key::W) as i32 - key(egui::Key::S) as i32) as f64 * dt * 0.5;
            if dx != 0. || dy != 0. {
                let _ = c.shift(dx, dy);
                manual = true;
                ctx.request_repaint();
            }
            let z = (key(egui::Key::Q) as i32 - key(egui::Key::E) as i32) as f64;
            if z != 0. {
                let _ = c.zoom((z * dt).exp(), [0.; 2]);
                manual = true;
                ctx.request_repaint();
            }
            if ctx.input(|s| s.key_pressed(egui::Key::F5)) {
                state.force = true;
            }
        }
    }
    let can_start = ctx
        .input(|s| s.pointer.interact_pos())
        .is_none_or(|p| ctx.layer_id_at(p) == Some(painter.layer_id()));
    for event in ctx.input(|s| s.events.clone()) {
        match event {
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                ..
            } if can_start && !state.tool_active && rect.contains(pos) => {
                state.drag = Some(pos);
            }
            egui::Event::PointerMoved(pos) => {
                if let Some(old) = state.drag {
                    let delta = pos - old;
                    let _ = c.shift(
                        -delta.x as f64 / rect.width() as f64,
                        delta.y as f64 / rect.width() as f64,
                    );
                    state.drag = Some(pos);
                    manual |= delta.length_sq() > 0.;
                }
            }
            egui::Event::PointerButton {
                button: egui::PointerButton::Primary,
                pressed: false,
                ..
            } => state.drag = None,
            egui::Event::PointerGone => state.drag = None,
            _ => {}
        }
    }
    // Ctrl + click re-centres the image on the clicked point (exact at any depth).
    if response.clicked() && ctx.input(|s| s.modifiers.command) {
        if let Some(pos) = response.interact_pointer_pos() {
            let dx = (pos.x - rect.center().x) as f64 / rect.width() as f64;
            let dy = (rect.center().y - pos.y) as f64 / rect.width() as f64;
            if let Err(e) = c.shift(dx, dy) {
                state.status = e;
            }
            manual = true;
        }
    } else if response.clicked() && !response.double_clicked() && !ctx.input(|s| s.modifiers.alt) {
        if let (Some(pos), Some(req)) = (response.interact_pointer_pos(), state.last.as_ref()) {
            let x =
                (((pos.x - rect.left()) / rect.width()) as f64 * req.size[0] as f64).floor() + 0.5;
            let y =
                (((pos.y - rect.top()) / rect.height()) as f64 * req.size[1] as f64).floor() + 0.5;
            state.inspection = inspect_point(req, x, y).ok();
        }
    }
    if response.double_clicked() || response.clicked() && ctx.input(|s| s.modifiers.alt) {
        if let Some(pos) = response.interact_pointer_pos() {
            let req = request(
                c,
                [
                    rect.width().max(1.) as usize,
                    rect.height().max(1.) as usize,
                ],
                view.settings.source,
                view.settings.c,
                1,
            );
            if let Ok(p) = req.coordinate((pos.x - rect.min.x) as f64, (pos.y - rect.min.y) as f64)
            {
                if ctx.input(|s| s.modifiers.alt) {
                    c.target = p.map(Dd::decimal);
                } else {
                    c.center = p.map(Dd::decimal);
                    let _ = c.zoom(0.5, [0.; 2]);
                }
                manual = true;
            }
        }
    }
    }
    if manual {
        state.pilot_running = false;
    }
    if let Some(rx) = &state.batch_rx {
        while let Ok(message) = rx.try_recv() {
            if let Some(done) = message.strip_prefix("DONE ") {
                state.status = done.into();
                state.batch_busy = false;
            } else {
                state.status = message;
            }
        }
    }
    if state.batch_busy {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    let native = (rect.width() * ctx.pixels_per_point()).round().clamp(160., 4096.) as usize;
    let width = if view.visual.sphere.enabled { c.preview_width.max(native.min(2048)) } else if c.preview_width == 0 { native } else { c.preview_width };
    let height = preview_height(c, width, [rect.width() as f64, rect.height() as f64]);
    let mut desired = crate::sphere::request(
        c,
        [width, height],
        view.settings.source,
        view.settings.c,
        c.supersample,
        &view.visual.sphere,
    );
    if let Some(rx) = &state.rx {
        match rx.try_recv() {
            Ok(result) => {
                state.rx = None;
                let attempted = state.pending.take();
                match result {
                    Ok(frame) => {
                        if frame.request == desired {
                            state.rendered_image = Some(frame.image.clone());
                            state.field = frame.field.clone();
                            state.last_elapsed = frame.elapsed;
                            crate::perf::record_frame((frame.request.size[0] * frame.request.size[1] * frame.request.samples * frame.request.samples) as u64, frame.elapsed);
                            if c.auto_iterations {
                                if let Some(cap) = detail::auto_cap(&frame) {
                                    c.iterations = cap;
                                    state.force = true;
                                }
                            }
                            state.coarse_rx = None;
                            let note = format!(
                                "{}×{} | {}×{} AA | {}{} | {:.2}s{}",
                                frame.image.size[0],
                                frame.image.size[1],
                                frame.request.samples,
                                frame.request.samples,
                                frame.ifs_backend.map(str::to_string).unwrap_or_else(|| format!("{:?}", frame.request.precision())),
                                if frame.skipped > 0 { format!(" (series skipped {})", frame.skipped) } else { String::new() },
                                frame.elapsed,
                                if detail::fits_single(frame.request.size) { format!(" | {} unresolved samples", frame.unresolved) } else { " | tiled".into() }
                            );
                            if let Some(texture) = &mut state.texture {
                                texture.set(frame.image, crate::sphere::texture_options());
                            } else {
                                state.texture = Some(ctx.load_texture(
                                    "detail-image",
                                    frame.image,
                                    crate::sphere::texture_options(),
                                ));
                            }
                            state.last = Some(frame.request);
                            state.status = note;
                            if state.pilot_running {
                                if let Some(plan) = &state.plan {
                                    state.pilot_frame += 1;
                                    if state.pilot_frame >= plan.frames {
                                        state.pilot_running = false;
                                    } else if let Ok(next) = plan.sample(state.pilot_frame) {
                                        *c = next;
                                        state.force = true;
                                        desired = crate::sphere::request(
                                            c,
                                            [width, height],
                                            view.settings.source,
                                            view.settings.c,
                                            c.supersample,
                                            &view.visual.sphere,
                                        );
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        if e != "Cancelled" {
                            state.status = e;
                            state.failed = attempted;
                        }
                    }
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                state.rx = None;
                state.pending = None;
                state.status = "Detail worker disconnected".into();
            }
            _ => {}
        }
    }
    if let Some(rx) = &state.coarse_rx {
        if let Ok(frame) = rx.try_recv() {
            state.coarse_rx = None;
            if state.pending.as_ref().is_some_and(|p| detail::coarse(p) == frame.request) {
                if let Some(texture) = &mut state.texture {
                    texture.set(frame.image, crate::sphere::texture_options());
                }
            }
        }
    }
    // Colour-only edits (palette, banding, lighting…) recolour the retained field instantly.
    // Large fields recolour on a worker thread so dragging a colour control never stalls the UI.
    if let Some(rx) = &state.recolour_rx {
        if let Ok((req, image)) = rx.try_recv() {
            state.recolour_rx = None;
            state.rendered_image = Some(image.clone());
            if let Some(texture) = &mut state.texture {
                texture.set(image, crate::sphere::texture_options());
            }
            state.last = Some(req);
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
    if state.rx.is_none() && !state.force && state.recolour_rx.is_none() {
        if let (Some(last), Some(field)) = (&state.last, &state.field) {
            if *last != desired && detail::colour_only_change(last, &desired) && field.size == desired.size && field.samples == desired.samples {
                if field.data.len() <= 250_000 {
                    let image = detail::colour_field(field, &desired.config);
                    state.rendered_image = Some(image.clone());
                    if let Some(texture) = &mut state.texture {
                        texture.set(image, crate::sphere::texture_options());
                    }
                    state.last = Some(desired.clone());
                } else {
                    let (tx, rx) = mpsc::channel();
                    let (field, req) = (field.clone(), desired.clone());
                    std::thread::spawn(move || {
                        let image = detail::colour_field(&field, &req.config);
                        let _ = tx.send((req, image));
                    });
                    state.recolour_rx = Some(rx);
                }
            }
        }
    }
    // Debounce resizing: while the panel is being resized, keep showing the current image (at
    // its own aspect) and only render once the size has been stable for a moment.
    let now = ctx.input(|s| s.time);
    let size = [rect.width().round(), rect.height().round()];
    if size != state.resize_seen {
        if state.resize_seen != [0.; 2] {
            state.resized_at = now;
        }
        state.resize_seen = size;
    }
    let settling = now - state.resized_at < 0.3;
    if settling {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    if !settling && state.rx.is_some() && state.pending.as_ref() != Some(&desired) {
        state.cancel.store(true, Ordering::Relaxed);
    }
    if !settling && state.rx.is_none()
        && (state.force
            || (c.realtime
                && state.last.as_ref() != Some(&desired)
                && state.failed.as_ref() != Some(&desired)))
    {
        state.force = false;
        state.failed = None;
        match c.validate() {
            Err(e) => state.status = e,
            Ok(()) => {
                let (tx, rx) = mpsc::channel();
                state.rx = Some(rx);
                state.pending = Some(desired.clone());
                state.cancel = Arc::new(AtomicBool::new(false));
                state.progress = Arc::new(AtomicUsize::new(0));
                let cancel = state.cancel.clone();
                let progress = state.progress.clone();
                // Progressive: slow frames show a quarter-resolution preview first.
                let preview = (state.last_elapsed > 0.25 && desired.sphere.is_none() && desired.sieve.is_none() && desired.size[0] >= 64)
                    .then(|| {
                        let (ctx_tx, ctx_rx) = mpsc::channel();
                        state.coarse_rx = Some(ctx_rx);
                        ctx_tx
                    });
                let dive_cache = state.dive_cache.clone();
                std::thread::spawn(move || {
                    let render_frame = |req: detail::Request, progress: &AtomicUsize| {
                        if let Some(cache) = &dive_cache {
                            let mut cache = cache.lock().map_err(|_| "Dive reference cache unavailable".to_string())?;
                            detail::render_reusing(req,&cancel,progress,&mut cache)
                        } else { render(req,&cancel,progress) }
                    };
                    if let Some(ptx) = preview {
                        if let Ok(frame) = render_frame(detail::coarse(&desired), &AtomicUsize::new(0)) {
                            let _ = ptx.send(frame);
                        }
                    }
                    let result = if detail::fits_single(desired.size) {
                        render_frame(desired, &progress)
                    } else {
                        detail::render_large_preview(desired, &cancel, &progress)
                    };
                    let _ = tx.send(result);
                });
            }
        }
    }
    painter.rect_filled(rect, 0., Color32::from_rgb(7, 8, 19));
    if let Some(texture) = &state.texture {
        painter.image(
            texture.id(),
            fit_width(rect, texture.size()),
            egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.)),
            Color32::WHITE,
        );
    }
    let mut label = format!("span {} · {}", c.span_label(), state.status);
    if state.rx.is_some() || state.recolour_rx.is_some() {
        let done = state.progress.load(Ordering::Relaxed).min(height);
        label = if state.rx.is_some() {
            format!("span {} · rendering {}/{} rows ({}%)", c.span_label(), done, height, done * 100 / height.max(1))
        } else {
            format!("span {} · recolouring", c.span_label())
        };
        // Busy indicator over the image: a spinning arc plus a thin progress bar, so a long
        // render looks busy rather than frozen.
        let t = ctx.input(|s| s.time) as f32;
        // Leave room for the panel action buttons above the busy indicator.
        let centre = rect.right_top() + Vec2::new(-22., 62.);
        painter.circle_filled(centre, 14., Color32::from_rgba_unmultiplied(10, 12, 18, 200));
        let arc: Vec<Pos2> = (0..24).map(|k| {
            let a = t * 5. + k as f32 / 24. * 4.4;
            centre + Vec2::new(a.cos(), a.sin()) * 9.
        }).collect();
        painter.add(egui::Shape::line(arc, egui::Stroke::new(2.5, theme::ACCENT)));
        if state.rx.is_some() {
            let bar = egui::Rect::from_min_size(rect.left_bottom() - Vec2::new(0., 3.), Vec2::new(rect.width() * done as f32 / height.max(1) as f32, 3.));
            painter.rect_filled(bar, 0., theme::ACCENT);
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(33));
    } else if state.last.as_ref()
        != Some(&crate::sphere::request(
            c,
            [width, height],
            view.settings.source,
            view.settings.c,
            c.supersample,
            &view.visual.sphere,
        ))
    {
        label += " · view changed — press F5 to render";
    }
    state.overlay = label;
}

#[cfg(test)]
mod tests {
    #[test]
    fn preview_height_custom_and_auto() {
        let mut c = crate::detail::Config::default();
        c.preview_width = 1920;
        assert_eq!(super::preview_height(&c, 1920, [800., 400.]), 960, "auto follows panel");
        c.preview_height = 1080;
        assert_eq!(super::preview_height(&c, 1920, [800., 400.]), 1080, "custom height is exact");
        assert!(c.validate().is_ok(), "1920x1080 preview is a valid config");
        (c.preview_width, c.preview_height) = (7680, 4320);
        assert_eq!(super::preview_height(&c, 7680, [800., 400.]), 4320);
        assert!(c.validate().is_ok(), "8K preview is a valid config");
        c.preview_height = 7680;
        assert!(c.validate().is_err(), "more pixels than 8K is rejected");
        c.preview_width = 0;
        assert_eq!(super::preview_height(&c, 1000, [800., 400.]), 500, "native ignores custom height");
    }
    /// Where each piece of text was painted in one frame of the real quality section.
    fn quality_frame(ctx: &egui::Context, app: &mut App, events: Vec<Event>) -> Vec<(String, Pos2)> {
        let raw = RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(900., 600.))), events, ..Default::default() };
        let out = ctx.run_ui(raw, |ui| super::preview_quality(app, ui, 0));
        out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.pos + t.galley.size() / 2.)),
            _ => None,
        }).collect()
    }
    #[test]
    fn custom_shows_size_fields_from_every_preset() {
        for size in [(280, 0), (1920, 1080), (3840, 2160), (7680, 4320), (0, 0)] {
            let ctx = egui::Context::default();
            let mut app = App::default();
            (app.experiment.views[0].detail.preview_width, app.experiment.views[0].detail.preview_height) = size;
            quality_frame(&ctx, &mut app, vec![]);
            let mut click = |label: &str| {
                let text = quality_frame(&ctx, &mut app, vec![]);
                let at = text.iter().find(|t| t.0 == label).unwrap_or_else(|| panic!("no {label} button")).1;
                let press = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
                quality_frame(&ctx, &mut app, vec![Event::PointerMoved(at)]);
                quality_frame(&ctx, &mut app, vec![press(true)]);
                quality_frame(&ctx, &mut app, vec![press(false)]);
                quality_frame(&ctx, &mut app, vec![]).iter().any(|t| t.0 == "Resolution")
            };
            assert!(click("Custom"), "fields missing after Custom from {size:?}");
            assert!(!click("8K"), "a preset hides the fields");
            assert_eq!((app.experiment.views[0].detail.preview_width, app.experiment.views[0].detail.preview_height), (7680, 4320));
        }
    }
    #[test]
    fn large_preview_matches_requested_size() {
        let mut c = crate::detail::Config::default();
        (c.iterations, c.gpu) = (20, false);
        let request = crate::sphere::request(&c, [7680, 1200], crate::Source::Mandelbrot, [0.; 2], 1, &Default::default());
        assert!(!crate::detail::fits_single(request.size));
        let frame = crate::detail::render_large_preview(request.clone(), &Default::default(), &Default::default()).unwrap();
        assert_eq!(frame.image.size, [7680, 1200]);
        assert!(frame.request == request);
    }
    use super::*;
    use eframe::egui::{Event, Modifiers, MouseWheelUnit, PointerButton, RawInput, TouchPhase};

    /// Run one frame of the real dense-view input code with synthetic input.
    fn frame(ctx: &egui::Context, view: &mut View, state: &mut State, modifiers: Modifiers, events: Vec<Event>) {
        let mut all = vec![Event::ModifiersChanged(modifiers)];
        all.extend(events);
        let raw = RawInput { events: all, screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 300.))), ..Default::default() };
        let _ = ctx.run_ui(raw, |ui| {
            let rect = egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 300.));
            let response = ui.interact(rect, egui::Id::new("dense-test"), egui::Sense::click_and_drag());
            let painter = ui.painter_at(rect);
            draw(ui.ctx(), &painter, rect, &response, view, state);
        });
    }
    fn dense_view() -> View {
        let mut v = View::default();
        v.settings.source = Source::Mandelbrot;
        v.detail.enabled = true;
        v.detail.realtime = false;
        v.detail.center = ["-0.75".into(), "0.1".into()];
        v.detail.span = 0.4;
        v
    }
    #[test]
    fn ctrl_wheel_zooms_about_the_centre_and_plain_wheel_about_the_pointer() {
        let ctx = egui::Context::default();
        let (mut v, mut s) = (dense_view(), State::default());
        let at = Pos2::new(330., 70.);
        // Hover first, then wheel with Ctrl held.
        frame(&ctx, &mut v, &mut s, Modifiers::NONE, vec![Event::PointerMoved(at)]);
        let wheel = |m: Modifiers| vec![Event::PointerMoved(at), Event::MouseWheel { unit: MouseWheelUnit::Line, delta: Vec2::new(0., 3.), phase: TouchPhase::Move, modifiers: m }];
        frame(&ctx, &mut v, &mut s, Modifiers::COMMAND, wheel(Modifiers::COMMAND));
        for _ in 0..5 {
            frame(&ctx, &mut v, &mut s, Modifiers::COMMAND, vec![Event::PointerMoved(at)]);
        }
        assert!(v.detail.span < 0.4, "Ctrl+wheel should zoom in (span {})", v.detail.span);
        assert_eq!(v.detail.center, ["-0.75".to_string(), "0.1".to_string()], "Ctrl+wheel must keep the centre");
        // Plain wheel zooms toward the pointer: the centre moves.
        let span = v.detail.span;
        frame(&ctx, &mut v, &mut s, Modifiers::NONE, wheel(Modifiers::NONE));
        for _ in 0..5 {
            frame(&ctx, &mut v, &mut s, Modifiers::NONE, vec![Event::PointerMoved(at)]);
        }
        assert!(v.detail.span < span);
        assert_ne!(v.detail.center, ["-0.75".to_string(), "0.1".to_string()], "plain wheel zooms at the pointer");
    }
    #[test]
    fn ctrl_click_recentres_on_the_clicked_point() {
        let ctx = egui::Context::default();
        let (mut v, mut s) = (dense_view(), State::default());
        let at = Pos2::new(300., 100.);
        let press = |pressed: bool| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::COMMAND };
        frame(&ctx, &mut v, &mut s, Modifiers::COMMAND, vec![Event::PointerMoved(at)]);
        frame(&ctx, &mut v, &mut s, Modifiers::COMMAND, vec![press(true)]);
        frame(&ctx, &mut v, &mut s, Modifiers::COMMAND, vec![press(false)]);
        // Expected: centre + ((300−200)/400, (150−100)/400) × span.
        let (x, y): (f64, f64) = (v.detail.center[0].parse().unwrap(), v.detail.center[1].parse().unwrap());
        assert!((x - (-0.75 + 0.25 * 0.4)).abs() < 1e-12, "re {x}");
        assert!((y - (0.1 + 0.125 * 0.4)).abs() < 1e-12, "im {y}");
        assert_eq!(v.detail.span, 0.4, "Ctrl+click must not zoom");
    }
}

/// Pixel-image preview quality (Quality section and the panel's quality menu).
pub fn preview_quality(app: &mut App, ui: &mut egui::Ui, i: usize) {
    let v = &mut app.experiment.views[i];
    const PRESETS: [(&str, usize, usize, &str); 8] = [
        ("Fast", 280, 0, "280 px wide, height follows the panel: quickest feedback"),
        ("Balanced", 560, 0, "560 px wide, height follows the panel"),
        ("Fine", 1120, 0, "1120 px wide, height follows the panel: slow at high iteration caps"),
        ("Ultra", 1600, 0, "1600 px wide, height follows the panel"),
        ("1080p", 1920, 1080, "Exactly 1920 × 1080. The image fills the panel width; a panel of another shape shows bars above and below or crops the top and bottom"),
        ("4K", 3840, 2160, "Exactly 3840 × 2160 (16× the pixels of 960 × 540; slow at high iteration caps)"),
        ("8K", 7680, 4320, "Exactly 7680 × 4320 (4× the pixels of 4K). Rendered in tiles: slow and memory-hungry, colour changes re-render, and 3D camera, sphere, histogram and relative colouring are not supported"),
        ("Native", 0, 0, "The panel's real pixel resolution (no upscaling): sharpest, slowest"),
    ];
    let d = &mut v.detail;
    // Custom stays chosen even while the typed size happens to equal a preset.
    let id = egui::Id::new(("preview-custom-size", i));
    let mut custom = ui.data(|m| m.get_temp(id).unwrap_or(false))
        || !PRESETS.iter().any(|p| (p.1, p.2) == (d.preview_width, d.preview_height));
    ui.horizontal_wrapped(|ui| {
        for (label, w, h, hint) in PRESETS {
            if ui.selectable_label(!custom && (d.preview_width, d.preview_height) == (w, h), label)
                .on_hover_text(hint).clicked()
            {
                (d.preview_width, d.preview_height) = (w, h);
                custom = false;
            }
        }
        if ui.selectable_label(custom, "Custom")
            .on_hover_text("Type any width and height (height 0 = follow the panel's shape)").clicked()
        {
            custom = true;
            // Native has no size of its own to start from.
            if d.preview_width == 0 { (d.preview_width, d.preview_height) = (1920, 1080); }
        }
        ui.checkbox(&mut d.realtime, "Live")
            .on_hover_text("Recompute automatically after each move. Off: press F5 to render.");
    });
    ui.data_mut(|m| m.insert_temp(id, custom));
    if custom {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Resolution").color(theme::MUTED));
            ui.add(egui::DragValue::new(&mut d.preview_width).range(160..=detail::MAX_PREVIEW_SIDE).suffix(" px"))
                .on_hover_text("Preview width in pixels (160–7680). Click to type, or drag");
            ui.label("×");
            let mut h = d.preview_height;
            if ui.add(egui::DragValue::new(&mut h).range(0..=detail::MAX_PREVIEW_SIDE).suffix(" px")
                .custom_formatter(|n, _| if n == 0. { "auto".into() } else { format!("{n:.0}") }))
                .on_hover_text("Preview height in pixels (90–7680), or 0 = follow the panel's shape. Click to type, or drag. The total is limited to 8K's pixel count").changed()
            {
                d.preview_height = if h == 0 { 0 } else { h.max(90) };
            }
            d.preview_height = d.preview_height.min(detail::MAX_PREVIEW_PIXELS / d.preview_width.max(1));
        });
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Antialiasing").color(theme::MUTED));
        for (n, label) in [(1, "Off"), (2, "2×2"), (3, "3×3"), (4, "4×4"), (6, "6×6"), (8, "8×8")] {
            ui.selectable_value(&mut v.detail.supersample, n, label)
                .on_hover_text("Used by live previews, cached frames, and as the default for final renders (n² samples per pixel).");
        }
        ui.checkbox(&mut v.detail.adaptive_aa, "Adaptive").on_hover_text("3×3 and finer: compute each pixel's four corner samples first and the full grid only where they differ. Measured 4–6× faster at 6×6/8×8 on detailed views with a mean colour difference under 0.2 levels. Flat areas reuse corner samples, so recolouring a very different palette may show slightly coarser edges until the next render.");
    });
    theme::note(
        ui,
        "Live and cached previews use this resolution and antialiasing. Final render dimensions are set in Render & export.",
    );
}
