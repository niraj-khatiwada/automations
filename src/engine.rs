//! Keeps the Swift event tap in step with the automations store, and folds the
//! bridge's counters into UI-friendly session stats.

use std::collections::HashMap;

use crate::bridge::{self, EngineConfig, EngineStatus, Permissions};
use crate::model::Automation;

pub struct Engine {
    pub status: EngineStatus,
    pub permissions: Permissions,
    applied: Option<String>,
    session_counts: HashMap<String, u64>,
    counted: HashMap<String, u64>,
    last_fired: HashMap<String, u64>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Refresh {
    pub permissions_changed: bool,
    pub status_changed: bool,
    pub became_trusted: bool,
}

impl Engine {
    pub fn new() -> Self {
        let permissions = bridge::permissions();
        let status = bridge::status();
        Self {
            status,
            permissions,
            applied: None,
            session_counts: HashMap::new(),
            counted: HashMap::new(),
            last_fired: HashMap::new(),
        }
    }

    /// Restarts the tap only when the effective mapping list changes.
    pub fn apply(&mut self, automations: &[Automation], scroll_speed: f64) {
        let config = EngineConfig {
            mappings: automations
                .iter()
                .filter(|automation| automation.enabled)
                .map(Automation::engine_mapping)
                .collect(),
            scroll_speed,
        };
        let json = serde_json::to_string(&config).unwrap_or_default();
        let idle = config.mappings.is_empty() && (config.scroll_speed - 1.0).abs() < 0.0001;

        if self.applied.as_deref() == Some(json.as_str()) && (self.status.running || idle) {
            return;
        }

        if idle {
            if self.status.running {
                self.status = bridge::stop();
            }
            self.counted.clear();
            self.applied = Some(json);
            return;
        }

        self.status = bridge::start(&config);
        // Fresh Swift counters begin at zero; adopt whatever the start call
        // already saw so the UI does not double-count.
        self.counted = self.status.counts.clone();
        self.applied = Some(json);
        self.merge_last_fired();
    }

    pub fn stop(&mut self) {
        self.status = bridge::stop();
        self.counted.clear();
        self.applied = None;
    }

    pub fn refresh(&mut self) -> Refresh {
        let permissions = bridge::permissions();
        let permissions_changed = permissions != self.permissions;
        let became_trusted = permissions.accessibility && !self.permissions.accessibility;
        self.permissions = permissions;

        let previous = self.status.clone();
        self.status = bridge::status();
        self.accumulate();
        self.merge_last_fired();

        // A revoked permission leaves a dead tap behind. Tear it down so the
        // status is honest and a later grant can start a clean one.
        if !self.permissions.can_remap() && self.status.running {
            self.status = bridge::stop();
            self.applied = None;
            self.counted.clear();
        }

        Refresh {
            permissions_changed,
            status_changed: previous != self.status,
            became_trusted,
        }
    }

    fn accumulate(&mut self) {
        for (id, count) in &self.status.counts {
            let previous = self.counted.get(id).copied().unwrap_or(0);
            if *count > previous {
                *self.session_counts.entry(id.clone()).or_default() += count - previous;
            }
            self.counted.insert(id.clone(), *count);
        }
    }

    fn merge_last_fired(&mut self) {
        for (id, timestamp) in &self.status.last_fired_ms {
            self.last_fired
                .entry(id.clone())
                .and_modify(|existing| *existing = (*existing).max(*timestamp))
                .or_insert(*timestamp);
        }
    }

    pub fn fire_count(&self, id: &str) -> u64 {
        self.session_counts.get(id).copied().unwrap_or(0)
    }

    pub fn last_fired(&self, id: &str) -> Option<u64> {
        self.last_fired.get(id).copied()
    }

    pub fn running(&self) -> bool {
        self.status.running && self.status.tap_active
    }

    pub fn error(&self) -> Option<&'static str> {
        self.status.error_description()
    }

    /// A short, honest status for the footer.
    pub fn summary(&self, enabled_count: usize) -> &'static str {
        if self.running() {
            "Listening"
        } else if !self.permissions.accessibility {
            "Accessibility needed"
        } else if !self.permissions.post_events {
            "Key sending blocked"
        } else if enabled_count == 0 {
            "Paused"
        } else if self.status.error.is_some() {
            "Needs attention"
        } else {
            "Starting"
        }
    }
}
