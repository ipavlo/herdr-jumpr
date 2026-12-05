use std::collections::BTreeSet;

use crate::config::Config;
use crate::herdr::HerdrClient;
use crate::targets::{JumpTarget, TargetKind};

const BADGE_SOURCE: &str = "herdr-jumper";

/// Manages in-place `$jump` sidebar badges via Herdr's workspace & pane metadata API.
/// Automatically clears all injected badges on `Drop` (and also uses `ttl_ms` as a crash safety net).
pub struct SidebarBadges<'a> {
    client: &'a HerdrClient,
    enabled: bool,
    token_key: String,
    badge_format: String,
    ttl_ms: u64,
    active_workspaces: BTreeSet<String>,
    active_panes: BTreeSet<String>,
}

impl<'a> SidebarBadges<'a> {
    pub fn new(client: &'a HerdrClient, cfg: &Config) -> Self {
        Self {
            client,
            enabled: cfg.sidebar_badges,
            token_key: cfg.badge_token.clone(),
            badge_format: cfg.badge_format.clone(),
            ttl_ms: cfg.badge_ttl_ms,
            active_workspaces: BTreeSet::new(),
            active_panes: BTreeSet::new(),
        }
    }

    /// Publishes or updates `$jump` badges for all targets matching `prefix`.
    /// Non-matching targets have their badges cleared immediately.
    pub fn sync(&mut self, targets: &[JumpTarget], prefix: &str) {
        if !self.enabled {
            return;
        }

        let mut next_ws: BTreeSet<String> = BTreeSet::new();
        let mut next_panes: BTreeSet<String> = BTreeSet::new();

        for target in targets {
            let Some(remaining) = target.hint.strip_prefix(prefix) else {
                continue;
            };
            let display_key = if remaining.is_empty() {
                target.hint.as_str()
            } else {
                remaining
            };
            let badge = self.badge_format.replace("{key}", display_key);

            match target.kind {
                TargetKind::Workspace | TargetKind::RemoteWorkspace => {
                    if let Some(ws_id) = &target.workspace_id {
                        let _ = self.client.report_workspace_metadata(
                            ws_id,
                            BADGE_SOURCE,
                            &self.token_key,
                            Some(&badge),
                            Some(self.ttl_ms),
                        );
                        next_ws.insert(ws_id.clone());
                    }
                }
                TargetKind::Agent => {
                    if let Some(pane_id) = &target.pane_id {
                        let _ = self.client.report_pane_metadata(
                            pane_id,
                            BADGE_SOURCE,
                            &self.token_key,
                            Some(&badge),
                            Some(self.ttl_ms),
                        );
                        next_panes.insert(pane_id.clone());
                    }
                }
                _ => {}
            }
        }

        // Clear any previously set badges that no longer match the typed prefix.
        for old_ws in self.active_workspaces.difference(&next_ws) {
            let _ = self.client.report_workspace_metadata(
                old_ws,
                BADGE_SOURCE,
                &self.token_key,
                None,
                None,
            );
        }
        for old_pane in self.active_panes.difference(&next_panes) {
            let _ = self.client.report_pane_metadata(
                old_pane,
                BADGE_SOURCE,
                &self.token_key,
                None,
                None,
            );
        }

        self.active_workspaces = next_ws;
        self.active_panes = next_panes;
    }

    pub fn clear(&mut self) {
        if !self.enabled {
            return;
        }
        for ws_id in std::mem::take(&mut self.active_workspaces) {
            let _ = self.client.report_workspace_metadata(
                &ws_id,
                BADGE_SOURCE,
                &self.token_key,
                None,
                None,
            );
        }
        for pane_id in std::mem::take(&mut self.active_panes) {
            let _ = self.client.report_pane_metadata(
                &pane_id,
                BADGE_SOURCE,
                &self.token_key,
                None,
                None,
            );
        }
    }
}

impl Drop for SidebarBadges<'_> {
    fn drop(&mut self) {
        self.clear();
    }
}
