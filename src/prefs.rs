//! Interface preferences remembered between sessions (separate from experiment files, so a
//! shared configuration never changes someone else's window layout).
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SidebarTab {
    #[default]
    Controls,
    Bookmarks,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub discover_detached: bool,
    /// Audio nodes in their own OS window.
    #[serde(default)]
    pub audio_detached: bool,
    /// Networking master switch ("airplane mode" when off): LAN discovery, hosting and joining
    /// network farms. Off by default; remembered between sessions.
    #[serde(default)]
    pub networking: bool,
    /// Network farm: allow this computer to work on more than one render at once (its own
    /// and/or several hosts'). Off by default.
    #[serde(default)]
    pub net_allow_multi: bool,
    /// Projects opened or saved recently (newest first), for the Storage view.
    #[serde(default)]
    pub recent_projects: Vec<String>,
    /// Empty means a project-local render scratch folder.
    pub scratch_location: String,
    pub cache: crate::disk_cache::Settings,
    pub sidebar_open: bool,
    pub sidebar_width: f32,
    pub sidebar_tab: SidebarTab,
    pub timeline_open: bool,
    pub sections: BTreeMap<String, bool>,
    pub nav: crate::nav::Settings,
    pub ui_scale: f32,
    pub reduce_motion: bool,
    pub os_fullscreen_in_focus: bool,
    /// Longest edge of the interactive CPU raster; final renders use their own resolution.
    pub preview_limit: usize,
    pub adaptive_preview: bool,
    pub show_help_overlay: bool,
}
impl Default for Prefs {
    fn default() -> Self {
        Self {
            discover_detached: false,
            audio_detached: false,
            networking: false,
            net_allow_multi: false,
            recent_projects: vec![],
            scratch_location: String::new(),
            cache: Default::default(),
            sidebar_open: true,
            sidebar_width: 330.,
            sidebar_tab: SidebarTab::Controls,
            timeline_open: true,
            sections: BTreeMap::new(),
            nav: Default::default(),
            ui_scale: 1.,
            reduce_motion: false,
            os_fullscreen_in_focus: true,
            preview_limit: 800,
            adaptive_preview: true,
            show_help_overlay: true,
        }
    }
}
impl Prefs {
    pub fn path() -> std::path::PathBuf {
        crate::storage::data_dir().join("ui-preferences.json")
    }
    pub fn load() -> Self {
        let mut p: Prefs = std::fs::read(Self::path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        p.sanitize();
        p
    }
    pub fn sanitize(&mut self) {
        self.cache.sanitize();
        self.nav.sanitize();
        if !self.ui_scale.is_finite() {
            self.ui_scale = 1.;
        }
        self.ui_scale = self.ui_scale.clamp(0.75, 1.75);
        if !self.sidebar_width.is_finite() {
            self.sidebar_width = 330.;
        }
        self.sidebar_width = self.sidebar_width.clamp(260., 640.);
        if self.preview_limit != 0 {
            self.preview_limit = self.preview_limit.clamp(320, 2048);
        }
    }
    pub fn save(&self) -> Result<(), String> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }
    pub fn open(&mut self, key: &str, default: bool) -> &mut bool {
        self.sections.entry(key.to_string()).or_insert(default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preferences_round_trip_and_reject_unreasonable_values() {
        let mut p = Prefs::default();
        p.sidebar_width = 5000.;
        p.ui_scale = 9.;
        p.nav.speed = -3.;
        *p.open("lighting", false) = true;
        let mut q: Prefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        q.sanitize();
        assert_eq!(q.sidebar_width, 640.);
        assert_eq!(q.ui_scale, 1.75);
        assert!(q.nav.speed > 0.);
        assert_eq!(q.sections.get("lighting"), Some(&true));
        // Older or partial files still load.
        let partial: Prefs =
            serde_json::from_str(r#"{"layout":"Split","nav_mode":["Orbit","Fly"]}"#).unwrap();
        assert!(partial.sidebar_open);
        assert!(partial.cache.enabled);
        assert_eq!(partial.cache.on_close, crate::disk_cache::OnClose::Keep);
        assert!(!partial.cache.automatic_temporary);
    }
}
