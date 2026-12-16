use super::*;
/// Data-embedding selector. The camera stays independent of this choice, except that leaving
/// 1-D/2-D with a flat camera switches to a 3-D camera so the new depth is visible (returns true).
pub fn dimensions(ui: &mut egui::Ui, v: &mut View, data: &Dataset) -> bool {
    let mut switched = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.;
        for n in 1..=9 {
            let hint = match n {
                1 => "1D: X only",
                2 => "2D: X and Y",
                3 => "3D: X, Y and Z from the field mapping",
                4 if matches!(v.settings.source, crate::math::Source::Mandelbrot | crate::math::Source::Julia) && !v.detail.enabled => "4D: the Mandelbrot–Julia hypercube (c.re, c.im, z0.re, z0.im) — a true extra dimension: the Mandelbrot set is the z0 = 0 slice, Julia sets are fixed-c slices. Rotate to see one morph into the other.",
                5 if matches!(v.settings.source, crate::math::Source::Mandelbrot | crate::math::Source::Julia) && !v.detail.enabled => "5D: also the exponent d of z^d + c (2…4)",
                _ => "Add extra fields and project them into XYZ (lossy embedding)",
            };
            if ui
                .add(
                    egui::Button::selectable(v.visual.dimensions == n, format!("{n}D"))
                        .min_size(egui::vec2(30., 24.)),
                )
                .on_hover_text(hint)
                .clicked()
                && v.visual.dimensions != n
            {
                switched |= set_dimensions(v, n, data);
            }
        }
    });
    switched
}
pub fn set_dimensions(v: &mut View, n: usize, data: &Dataset) -> bool {
    let previous = v.visual.dimensions;
    let mut switched = false;
    // Mandelbrot/Julia point views have genuine extra dimensions: the starting point z0 (4D)
    // and the exponent (5D). Switch the sampler and map them to the axes.
    if matches!(v.settings.source, crate::math::Source::Mandelbrot | crate::math::Source::Julia) && !v.detail.enabled {
        let hyper = if n >= 4 { n.min(5) } else { 0 };
        if hyper != v.settings.hyper {
            v.settings.hyper = hyper;
            if hyper >= 4 {
                v.transform.axes = [0, 1, 2]; // c.re, c.im, z0.re
                v.visual.extra_fields[0] = 3; // z0.im
                v.visual.extra_fields[1] = 9; // exponent
                v.visual.projection.initialized = true;
                v.visual.dimensions = n.clamp(1, 9);
                v.three_d = true;
                return true;
            }
        }
    }
    {
        {
            {
                let initialize = n > 3 && !v.visual.projection.initialized;
                v.visual.set_dimensions(n, &v.transform);
                if initialize && !data.rows.is_empty() {
                    let mut choices: Vec<_> = (0..FIELDS.len())
                        .filter(|i| !v.transform.axes.contains(i))
                        .collect();
                    choices.sort_by_key(|&field| {
                        let mut min = f64::INFINITY;
                        let mut max = f64::NEG_INFINITY;
                        for row in &data.rows {
                            let x = row.fields[field];
                            if x.is_finite() {
                                min = min.min(x);
                                max = max.max(x);
                            }
                        }
                        if min.is_finite() && max - min > 1e-12 {
                            0
                        } else {
                            1
                        }
                    });
                    for k in 0..6 {
                        v.visual.extra_fields[k] = choices[k % choices.len()];
                    }
                }
                if previous < 3 && n >= 3 && !v.three_d {
                    v.three_d = true;
                    switched = true;
                }
            }
        }
    }
    switched
}
pub fn controls(ui: &mut egui::Ui, v: &mut View, data: &Dataset) {
    dimensions(ui, v, data);
    if v.visual.dimensions <= 3 {
        ui.label("Select 4D or higher to project additional scalar fields into XYZ.");
        return;
    }
    ui.label("An embedding of named fields, not a new intrinsic dimension of the system.");
    ui.label(
        "XYZ start from the existing workbench. Extra fields enter through the projection below.",
    );
    controls_body(ui, v, data);
}
pub fn controls_body(ui: &mut egui::Ui, v: &mut View, data: &Dataset) {
    crate::theme::subheading(ui, "Projection method");
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(
            &mut v.visual.projection.mode,
            nd::Mode::Oblique,
            "Weighted N-D to 3D",
        )
        .on_hover_text("XYZ' = XYZ + influence × Σ weight[k] × hidden[k]. Influence 0 returns the original XYZ.");
        ui.selectable_value(
            &mut v.visual.projection.mode,
            nd::Mode::Perspective,
            "N-D perspective",
        )
        .on_hover_text("Repeated D-to-(D−1) perspective division until XYZ remains; samples at or behind the higher-dimensional camera are clipped.");
        ui.selectable_value(
            &mut v.visual.projection.mode,
            nd::Mode::Orthographic,
            "Rotate then retain XYZ",
        )
        .on_hover_text("Drop the extra coordinates after the N-D rotation. At angle 0 the extra fields are invisible.");
    });
    ui.checkbox(
        &mut v.visual.projection.standardize,
        "Standardize extra fields (mean 0, standard deviation 1)",
    )
    .on_hover_text("Puts iterations, phase and magnitudes on comparable scales. Constant fields contribute nothing.");
    match v.visual.projection.mode {
        nd::Mode::Oblique => {
            ui.add(
                egui::Slider::new(&mut v.visual.projection.strength, 0. ..=3.)
                    .text("Extra-dimension influence"),
            );
            crate::theme::note(ui, "XYZ' = XYZ + influence × sum(weight[k] × hidden[k])");
        }
        nd::Mode::Perspective => {
            ui.add(
                egui::Slider::new(&mut v.visual.projection.distance, 1. ..=20.)
                    .text("Higher-dimensional camera distance"),
            );
            ui.label("Project D-to-(D−1) repeatedly until 3D; samples at/behind the higher-dimensional camera are clipped.");
        }
        nd::Mode::Orthographic => {
            ui.colored_label(
                Color32::YELLOW,
                "At zero N-D rotation, extra fields are deliberately invisible in this mode.",
            );
        }
    }
    crate::theme::subheading(ui, "Extra fields");
    for k in 0..v.visual.dimensions - 3 {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("D{}", k + 4)).color(crate::theme::MUTED));
            crate::inspector::field_picker(ui, ("nd-field", k), &mut v.visual.extra_fields[k]);
        });
        let field = v.visual.extra_fields[k];
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for row in &data.rows {
            let x = row.fields[field];
            if x.is_finite() {
                min = min.min(x);
                max = max.max(x);
            }
        }
        if !min.is_finite() {
            ui.colored_label(
                Color32::YELLOW,
                "No finite values available for this field.",
            );
        } else if (max - min).abs() < 1e-12 {
            ui.colored_label(Color32::YELLOW,"This field is constant in this dataset; it adds no shape variation after standardization.");
        } else {
            ui.small(format!("Raw range {min:.5} … {max:.5}"));
        }
        if v.visual.projection.mode == nd::Mode::Oblique {
            ui.horizontal(|ui| {
                for (axis, label) in ["into X", "into Y", "into Z"].iter().enumerate() {
                    ui.add(
                        egui::DragValue::new(&mut v.visual.projection.weights[k][axis])
                            .speed(0.02)
                            .range(-3. ..=3.)
                            .prefix(format!("{label} ")),
                    );
                }
            });
        }
        ui.separator();
    }
    ui.label("N-dimensional rotation before projection");
    ui.horizontal(|ui| {
        ui.label("Dimension indices, starting at 1");
        for axis in &mut v.visual.rotation_plane {
            let mut display = *axis + 1;
            if ui
                .add(egui::DragValue::new(&mut display).range(1..=v.visual.dimensions))
                .changed()
            {
                *axis = display - 1;
            }
        }
    });
    ui.add(
        egui::Slider::new(
            &mut v.visual.nd_angle,
            -std::f64::consts::PI..=std::f64::consts::PI,
        )
        .text("N-D rotation angle"),
    );
    if ui.button("Fit projected geometry").clicked() {
        visual::fit(v, data);
    }
    ui.collapsing("Saved projection equation", |ui| {
        ui.monospace(v.visual.equation(&v.transform));
    });
    ui.label(
        "All methods lose information. Projection changes geometry, not the original samples.",
    );
}
