//! "JSON ⏷" menus for node setups (audio modulator chains, the visual node pipeline, colour
//! layers): copy, save to exports, and load from a file or pasted text. Loading only ever
//! deserialises into the app's own typed data and runs its validation; nothing in the text
//! is executed or used as a path except the file the user types.
use crate::*;
use serde::{Serialize, de::DeserializeOwned};

/// Largest JSON accepted (pasted or loaded).
const MAX_BYTES: usize = 4 << 20;

#[derive(Clone, Default)]
struct Draft {
    path: String,
    text: String,
    status: String,
}
/// Parse `text` into a `T` and validate it.
pub fn parse<T: DeserializeOwned>(text: &str, validate: &dyn Fn(&T) -> Result<(), String>) -> Result<T, String> {
    if text.len() > MAX_BYTES {
        return Err("JSON is larger than 4 MB".into());
    }
    let v: T = serde_json::from_str(text.trim().trim_start_matches('\u{feff}')).map_err(|e| format!("Not valid JSON for this: {e}"))?;
    validate(&v)?;
    Ok(v)
}
/// A "JSON ⏷" menu for `value`. `name` is the default file name in exports. Returns true
/// when `value` was replaced by an import.
pub fn menu<T: Serialize + DeserializeOwned>(ui: &mut egui::Ui, id: &str, name: &str, value: &mut T, validate: &dyn Fn(&T) -> Result<(), String>) -> bool {
    let key = egui::Id::new(("json-io", id));
    let mut d: Draft = ui.data_mut(|m| m.get_temp(key)).unwrap_or_else(|| Draft { path: crate::root().join(format!("{name}.json")).display().to_string(), ..Default::default() });
    let mut changed = false;
    ui.menu_button("{ } JSON ⏷", |ui| {
        ui.set_min_width(340.);
        let json = serde_json::to_string_pretty(value).unwrap_or_default();
        if ui.button("Copy as JSON").on_hover_text("Copy to the clipboard, to paste into a file, a render task or another panel").clicked() {
            ui.ctx().copy_text(json.clone());
            d.status = "Copied".into();
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut d.path).desired_width(250.).hint_text("file path"));
            if ui.button("Save").clicked() {
                let p = std::path::PathBuf::from(d.path.trim().trim_matches('"'));
                d.status = p.parent().map_or(Ok(()), fs::create_dir_all).and_then(|_| fs::write(&p, &json)).map_or_else(|e| format!("Not saved: {e}"), |_| format!("Saved {}", p.display()));
            }
            if ui.button("Load").clicked() {
                let p = std::path::PathBuf::from(d.path.trim().trim_matches('"'));
                match fs::metadata(&p).map_err(|e| e.to_string()).and_then(|m| if m.len() as usize > MAX_BYTES { Err("file is larger than 4 MB".into()) } else { fs::read_to_string(&p).map_err(|e| e.to_string()) }).and_then(|t| parse::<T>(&t, validate)) {
                    Ok(v) => {
                        *value = v;
                        changed = true;
                        d.status = format!("Loaded {}", p.display());
                    }
                    Err(e) => d.status = e,
                }
            }
        });
        ui.label(egui::RichText::new("Or paste JSON here:").small());
        ui.add(egui::TextEdit::multiline(&mut d.text).desired_rows(4).desired_width(330.).font(egui::TextStyle::Monospace));
        if ui.add_enabled(!d.text.trim().is_empty(), egui::Button::new("Apply pasted JSON")).clicked() {
            match parse::<T>(&d.text, validate) {
                Ok(v) => {
                    *value = v;
                    changed = true;
                    d.status = "Applied (Ctrl+Z undoes)".into();
                    d.text.clear();
                }
                Err(e) => d.status = e,
            }
        }
        if !d.status.is_empty() {
            theme::note(ui, d.status.clone());
        }
    })
    .response
    .on_hover_text("Save, copy or load this setup as JSON");
    ui.data_mut(|m| m.insert_temp(key, d));
    changed
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imports_are_typed_and_validated() {
        let mods = crate::audio::presets().into_iter().next().unwrap().1;
        let text = serde_json::to_string(&mods).unwrap();
        let back: Vec<crate::audio::Modulator> = parse(&text, &|_| Ok(())).unwrap();
        assert_eq!(serde_json::to_string(&back).unwrap(), text);
        assert!(parse::<Vec<crate::audio::Modulator>>("{\"rm -rf\": 1}", &|_| Ok(())).is_err());
        let layers: Result<Vec<detail::Layer>, _> = parse("[]", &|l: &Vec<detail::Layer>| if l.len() > 8 { Err("too many".into()) } else { Ok(()) });
        assert!(layers.is_ok());
        let g = nodes::Graph::default();
        let t = serde_json::to_string(&g).unwrap();
        assert!(parse::<nodes::Graph>(&t, &|g: &nodes::Graph| if g.nodes.is_empty() { Ok(()) } else { g.validate() }).is_ok());
    }
}
