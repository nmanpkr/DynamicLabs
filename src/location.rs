//! Location exchange with other deep-zoom programs: Kalles Fraktaler `.kfr` (`Re:`, `Im:`,
//! `Zoom:`, `Iterations:` lines) and Fraktaler 3 `.toml` (`real`, `imag`, `zoom`, `iterations`).
//! Both define zoom so the view's half-height is 2 / zoom; zoom is kept as log10 so depths past
//! 1e308 round-trip. File → Location import/export.
use crate::{theme, App};
use eframe::egui;

#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    pub re: String,
    pub im: String,
    pub log10_zoom: f64,
    pub iterations: Option<usize>,
}

/// log10 of a decimal number string such as "1.2345E1200" or "0.004", without overflowing.
fn log10_of(s: &str) -> Option<f64> {
    let s = s.trim().trim_matches('"');
    let (m, e) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], s[i + 1..].trim_start_matches('+').parse::<i64>().ok()?),
        None => (s, 0),
    };
    let m: f64 = m.parse().ok()?;
    (m > 0. && m.is_finite()).then(|| m.log10() + e as f64)
}
fn decimal(s: &str) -> Option<String> {
    let s = s.trim().trim_matches('"').trim();
    let ok = !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || "+-.eE".contains(c)) && s.chars().any(|c| c.is_ascii_digit());
    ok.then(|| s.to_string())
}

/// Parse KFR or Fraktaler 3 text.
pub fn parse(text: &str) -> Result<Location, String> {
    let (mut re, mut im, mut zoom, mut iterations) = (None, None, None, None);
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':').or_else(|| line.split_once('=')) else { continue };
        match k.trim().to_ascii_lowercase().as_str() {
            "re" | "real" => re = decimal(v),
            "im" | "imag" => im = decimal(v),
            "zoom" => zoom = log10_of(v),
            "iterations" | "maxiterations" => iterations = v.trim().trim_matches('"').parse::<usize>().ok(),
            _ => {}
        }
    }
    match (re, im, zoom) {
        (Some(re), Some(im), Some(log10_zoom)) => Ok(Location { re, im, log10_zoom, iterations }),
        _ => Err("Not a location: expected Re/Im/Zoom (Kalles Fraktaler .kfr) or real/imag/zoom (Fraktaler 3 .toml)".into()),
    }
}
/// "1.234567E1200" for a log10 value.
fn sci(l: f64) -> String {
    let e = l.floor();
    format!("{:.6}E{}", 10f64.powf(l - e), e as i64)
}
/// KFR text for a view of width `log10_span` (log10) and aspect width/height.
pub fn to_kfr(re: &str, im: &str, log10_span: f64, aspect: f64, iterations: usize) -> String {
    // half-height = 2 / zoom, height = span / aspect → zoom = 4 · aspect / span.
    let log10_zoom = (4. * aspect).log10() - log10_span;
    format!("Re: {re}\r\nIm: {im}\r\nZoom: {}\r\nIterations: {iterations}\r\nIterDiv: 1.000000\r\nSmoothMethod: 0\r\nColorMethod: 0\r\n", sci(log10_zoom))
}
/// log10 of the view width for a location shown at `aspect` (width/height).
pub fn log10_span(loc: &Location, aspect: f64) -> f64 {
    (4. * aspect).log10() - loc.log10_zoom
}

#[derive(Default)]
pub struct LocationUi {
    pub open: bool,
    text: String,
    status: String,
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.location_ui.open {
        return;
    }
    let mut open = true;
    let i = app.active;
    egui::Window::new("Location import / export").open(&mut open).default_width(520.).show(ctx, |ui| {
        theme::note(ui, "Exchange deep-zoom locations with Kalles Fraktaler (.kfr) and Fraktaler 3 (.toml). Paste the file's text or a path to the file, then Apply to the active panel.");
        ui.add(egui::TextEdit::multiline(&mut app.location_ui.text).desired_rows(8).desired_width(f32::INFINITY).font(egui::TextStyle::Monospace).hint_text("Re: -0.75...\nIm: 0.1...\nZoom: 1E50\nIterations: 5000"));
        let v = &mut app.experiment.views[i];
        let aspect = v.detail.output_size[0] as f64 / v.detail.output_size[1].max(1) as f64;
        ui.horizontal(|ui| {
            if ui.button("Apply to active panel").clicked() {
                let raw = app.location_ui.text.trim().to_string();
                let text = if !raw.contains('\n') && std::path::Path::new(raw.trim_matches('"')).is_file() {
                    std::fs::read_to_string(raw.trim_matches('"')).map_err(|e| e.to_string())
                } else {
                    Ok(raw)
                };
                app.location_ui.status = match text.and_then(|t| parse(&t)) {
                    Ok(loc) => {
                        v.detail.center = [loc.re.clone(), loc.im.clone()];
                        v.detail.set_log10_span(log10_span(&loc, aspect));
                        if let Some(n) = loc.iterations {
                            v.detail.iterations = n.clamp(32, crate::detail::MAX_ITERATIONS);
                        }
                        app.panels[i].detail.force = true;
                        format!("Applied: span {}", v.detail.span_label())
                    }
                    Err(e) => e,
                };
            }
            if ui.button("Export current view (KFR)").clicked() {
                app.location_ui.text = to_kfr(&v.detail.center[0], &v.detail.center[1], v.detail.log10_span(), aspect, v.detail.iterations);
                ctx.copy_text(app.location_ui.text.clone());
                app.location_ui.status = "KFR text copied to the clipboard; save it as a .kfr file to open in Kalles Fraktaler.".into();
            }
        });
        if !app.location_ui.status.is_empty() {
            ui.label(&app.location_ui.status);
        }
    });
    app.location_ui.open = open;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kfr_and_fraktaler_round_trip() {
        let kfr = "Re: -1.7490930547896\r\nIm: 0.000000000123\r\nZoom: 2.5E1200\r\nIterations: 120000\r\nColorMethod: 7\r\n";
        let loc = parse(kfr).unwrap();
        assert_eq!(loc.re, "-1.7490930547896");
        assert_eq!(loc.iterations, Some(120000));
        assert!((loc.log10_zoom - (2.5f64.log10() + 1200.)).abs() < 1e-12);
        let out = to_kfr(&loc.re, &loc.im, log10_span(&loc, 16. / 9.), 16. / 9., 120000);
        let back = parse(&out).unwrap();
        assert!((back.log10_zoom - loc.log10_zoom).abs() < 1e-6 && back.im == loc.im);
        let f3 = "[location]\nreal = \"-0.75\"\nimag = \"0.1\"\nzoom = \"1e3\"\n[bailout]\niterations = 1024\n";
        let l3 = parse(f3).unwrap();
        assert_eq!((l3.re.as_str(), l3.iterations), ("-0.75", Some(1024)));
        // Zoom 1 at aspect 1: half-height 2, so the width is 4.
        assert!((log10_span(&Location { log10_zoom: 0., ..l3 }, 1.) - 4f64.log10()).abs() < 1e-12);
        assert!(parse("hello").is_err());
    }
}
