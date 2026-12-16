//! Undo / redo for the experiment (both views, timeline keys, link/overlay switches).
//!
//! Changes are detected by comparing a serialized snapshot when the user is not in the middle of
//! a gesture, so a whole drag, flight or slider movement becomes one undo step. Timeline scrubbing
//! and playback rebase the snapshot without recording a step.
use crate::Experiment;

const LIMIT: usize = 120;

pub struct History {
    past: Vec<(Experiment, String)>,
    future: Vec<(Experiment, String)>,
    baseline: Option<(Experiment, String)>,
    last_check: f64,
    /// Set by code that changes views without user intent (timeline sampling, playback).
    pub rebase: bool,
}
impl Default for History {
    fn default() -> Self {
        Self {
            past: vec![],
            future: vec![],
            baseline: None,
            last_check: f64::NEG_INFINITY,
            rebase: false,
        }
    }
}
fn signature(e: &Experiment) -> String {
    let mut copy = e.clone();
    copy.timeline.frame = 0;
    serde_json::to_string(&copy).unwrap_or_default()
}
impl History {
    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }
    pub fn depth(&self) -> (usize, usize) {
        (self.past.len(), self.future.len())
    }
    pub fn undo_label(&self) -> Option<&str> {
        self.past.last().map(|p| p.1.as_str())
    }
    /// Observe the current experiment. `idle` is false during gestures. `now` is in seconds.
    /// `label` names what changed when a step is recorded.
    pub fn observe(&mut self, e: &Experiment, idle: bool, now: f64, label: &str) -> bool {
        if !idle || now - self.last_check < 0.2 {
            return false;
        }
        self.last_check = now;
        let sig = signature(e);
        match &self.baseline {
            None => {
                self.baseline = Some((e.clone(), sig));
                false
            }
            Some((_, old)) if *old == sig => {
                self.rebase = false;
                false
            }
            Some(_) => {
                let previous = self.baseline.replace((e.clone(), sig)).unwrap();
                if std::mem::take(&mut self.rebase) {
                    return false;
                }
                self.past.push((previous.0, label.to_string()));
                if self.past.len() > LIMIT {
                    self.past.remove(0);
                }
                self.future.clear();
                true
            }
        }
    }
    /// Force the current state to be the baseline (after loading a file, for example).
    pub fn reset_to(&mut self, e: &Experiment) {
        self.baseline = Some((e.clone(), signature(e)));
        self.rebase = false;
    }
    pub fn clear(&mut self, e: &Experiment) {
        self.past.clear();
        self.future.clear();
        self.reset_to(e);
    }
    pub fn undo(&mut self, current: &Experiment) -> Option<Experiment> {
        let (previous, label) = self.past.pop()?;
        self.future.push((current.clone(), label));
        self.reset_to(&previous);
        Some(previous)
    }
    pub fn redo(&mut self, current: &Experiment) -> Option<Experiment> {
        let (next, label) = self.future.pop()?;
        self.past.push((current.clone(), label));
        self.reset_to(&next);
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gestures_become_single_steps_and_scrubbing_is_not_recorded() {
        let mut h = History::default();
        let mut e = Experiment::default();
        assert!(!h.observe(&e, true, 0., ""));
        // A drag in progress: many intermediate states, none recorded.
        for k in 0..10 {
            e.views[0].yaw += 0.1;
            assert!(!h.observe(&e, false, 1. + k as f64, "camera"));
        }
        assert!(h.observe(&e, true, 20., "camera"));
        assert_eq!(h.depth(), (1, 0));
        // Timeline sampling rebases.
        e.views[0].zoom = 3.;
        h.rebase = true;
        assert!(!h.observe(&e, true, 21., "timeline"));
        assert_eq!(h.depth(), (1, 0));
        let restored = h.undo(&e).unwrap();
        assert!((restored.views[0].yaw - Experiment::default().views[0].yaw).abs() < 1e-12);
        let again = h.redo(&restored).unwrap();
        assert_eq!(again.views[0].zoom, 3.);
        // Throttle: a check within 200 ms is skipped.
        e.views[0].pitch = 1.;
        assert!(!h.observe(&e, true, 21.05, ""));
    }
}
