use std::collections::HashMap;
use std::path::Path;

use crate::config::Config;
use crate::herdr::{
    AgentStatus, HerdrClient, PaneLayoutRect, PaneLayoutSnapshot, RemoteMachineInfo,
    SessionSnapshot, TabInfo, WorkspaceInfo,
};
use crate::hints;
use crate::marks::MarkEntry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Marks,
    Workspaces,
    Remote,
    Tabs,
    Panes,
    Agents,
}

impl Scope {
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "all" => Some(Self::All),
            "mark" | "marks" => Some(Self::Marks),
            "workspace" | "workspaces" | "space" | "spaces" => Some(Self::Workspaces),
            "remote" | "remotes" | "machine" | "machines" => Some(Self::Remote),
            "tab" | "tabs" => Some(Self::Tabs),
            "pane" | "panes" => Some(Self::Panes),
            "agent" | "agents" => Some(Self::Agents),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Marks => "Marks",
            Self::Workspaces => "Spaces",
            Self::Remote => "Remote",
            Self::Tabs => "Tabs",
            Self::Panes => "Panes",
            Self::Agents => "Agents",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            Self::All => Self::Marks,
            Self::Marks => Self::Workspaces,
            Self::Workspaces => Self::Tabs,
            Self::Tabs => Self::Panes,
            Self::Panes => Self::Agents,
            Self::Agents => Self::Remote,
            Self::Remote => Self::All,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    Mark,
    Workspace,
    RemoteWorkspace,
    RemoteMachine,
    Tab,
    Pane,
    Agent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JumpAction {
    FocusWorkspace(String),
    FocusWorkspaceTab { workspace_id: String, tab_id: String },
    FocusPane(String),
    FocusAgent(String),
    FocusRemoteMachine(String),
}

#[derive(Debug, Clone)]
pub struct JumpTarget {
    pub kind: TargetKind,
    pub hint: String,
    pub title: String,
    pub subtitle: String,
    pub status: AgentStatus,
    pub focused: bool,
    pub action: JumpAction,
    /// Used for sidebar `$jump` metadata injection.
    pub workspace_id: Option<String>,
    /// Parent workspace ID when this target is a tab nested under a multi-tab workspace.
    pub parent_workspace_id: Option<String>,
    /// True if this tab is rendered as an indented subitem of its parent workspace.
    pub is_subitem: bool,
    /// Used for sidebar `$jump` metadata injection (agents/panes).
    pub pane_id: Option<String>,
    /// Exact layout geometry for visible panes in the active tab.
    pub rect: Option<PaneLayoutRect>,
}

#[derive(Debug, Clone)]
pub struct JumpModel {
    pub targets: Vec<JumpTarget>,
    pub active_layout: Option<PaneLayoutSnapshot>,
    pub active_workspace_id: Option<String>,
    pub active_workspace_label: String,
    pub active_tab_label: String,
}

/// Intermediate top-level entry before prefix-free hint expansion.
struct TopLevelGroup {
    primary: JumpTarget,
    /// Nested tab subitems (non-empty only when the workspace has 2+ tabs and tabs are enabled).
    subitems: Vec<JumpTarget>,
}

impl JumpModel {
    pub fn build(
        snapshot: &SessionSnapshot,
        remote_machines: &[RemoteMachineInfo],
        marks: &[MarkEntry],
        cfg: &Config,
        scope: Scope,
    ) -> Self {
        let ws_by_id: HashMap<&str, &WorkspaceInfo> = snapshot
            .workspaces
            .iter()
            .map(|w| (w.workspace_id.as_str(), w))
            .collect();
        let tab_by_id: HashMap<&str, &TabInfo> = snapshot
            .tabs
            .iter()
            .map(|t| (t.tab_id.as_str(), t))
            .collect();
        let tab_label_by_id: HashMap<&str, &str> = snapshot
            .tabs
            .iter()
            .map(|t| (t.tab_id.as_str(), t.label.as_str()))
            .collect();

        let mut tabs_by_ws: HashMap<&str, Vec<&TabInfo>> = HashMap::new();
        for tab in &snapshot.tabs {
            tabs_by_ws
                .entry(tab.workspace_id.as_str())
                .or_default()
                .push(tab);
        }
        for list in tabs_by_ws.values_mut() {
            list.sort_by_key(|t| t.number);
        }

        let focused_ws_id = snapshot.focused_workspace_id.as_deref().or_else(|| {
            snapshot
                .workspaces
                .iter()
                .find(|w| w.focused)
                .map(|w| w.workspace_id.as_str())
        });
        let focused_tab_id = snapshot.focused_tab_id.as_deref().or_else(|| {
            snapshot
                .tabs
                .iter()
                .find(|t| t.focused)
                .map(|t| t.tab_id.as_str())
        });

        let active_workspace_label = focused_ws_id
            .and_then(|id| ws_by_id.get(id))
            .map(|w| w.label.clone())
            .unwrap_or_else(|| "Workspace".to_string());
        let active_tab_label = focused_tab_id
            .and_then(|id| tab_label_by_id.get(id))
            .map(|s| (*s).to_string())
            .unwrap_or_else(|| "Tab".to_string());

        let active_layout = focused_tab_id.and_then(|tid| {
            snapshot
                .layouts
                .iter()
                .find(|l| l.tab_id == tid)
                .cloned()
        });

        // Partition workspaces into local vs mirrored remote workspaces.
        let mut sorted_ws: Vec<&WorkspaceInfo> = snapshot.workspaces.iter().collect();
        sorted_ws.sort_by_key(|w| w.number);

        let mut local_ws = Vec::new();
        let mut remote_ws = Vec::new();
        for ws in sorted_ws {
            if is_remote_workspace(ws, cfg) {
                remote_ws.push(ws);
            } else {
                local_ws.push(ws);
            }
        }

        let mut groups: Vec<TopLevelGroup> = Vec::new();

        // 1. Local Workspaces (with nested tab subitems whenever a workspace has 2+ tabs)
        if cfg.show_workspaces && matches!(scope, Scope::All | Scope::Workspaces) {
            for ws in local_ws {
                if !cfg.include_current && ws.focused {
                    continue;
                }
                let mut sub_parts = Vec::new();
                if let Some(wt) = &ws.worktree {
                    if !wt.repo_name.is_empty() {
                        sub_parts.push(wt.repo_name.clone());
                    }
                }
                sub_parts.push(format!("{}t/{}p", ws.tab_count, ws.pane_count));

                let primary = JumpTarget {
                    kind: TargetKind::Workspace,
                    hint: String::new(),
                    title: format!("{} {}", ws.number, ws.label),
                    subtitle: sub_parts.join(" · "),
                    status: ws.agent_status.clone(),
                    focused: ws.focused,
                    action: JumpAction::FocusWorkspace(ws.workspace_id.clone()),
                    workspace_id: Some(ws.workspace_id.clone()),
                    parent_workspace_id: None,
                    is_subitem: false,
                    pane_id: None,
                    rect: None,
                };

                let subitems = build_workspace_tab_subitems(ws, &tabs_by_ws, cfg);
                groups.push(TopLevelGroup { primary, subitems });
            }
        }

        // 2. Remote Workspaces (mirrored, also supporting nested tab subitems) + Remote Machines
        if cfg.show_remote && matches!(scope, Scope::All | Scope::Remote) {
            for ws in remote_ws {
                if !cfg.include_current && ws.focused {
                    continue;
                }
                let host_hint = ws
                    .tokens
                    .get("machine")
                    .or_else(|| ws.tokens.get("host"))
                    .or_else(|| ws.tokens.get("remote"))
                    .cloned()
                    .unwrap_or_else(|| "remote".to_string());

                let primary = JumpTarget {
                    kind: TargetKind::RemoteWorkspace,
                    hint: String::new(),
                    title: ws.label.clone(),
                    subtitle: format!("{} · {}t/{}p", host_hint, ws.tab_count, ws.pane_count),
                    status: ws.agent_status.clone(),
                    focused: ws.focused,
                    action: JumpAction::FocusWorkspace(ws.workspace_id.clone()),
                    workspace_id: Some(ws.workspace_id.clone()),
                    parent_workspace_id: None,
                    is_subitem: false,
                    pane_id: None,
                    rect: None,
                };

                let subitems = build_workspace_tab_subitems(ws, &tabs_by_ws, cfg);
                groups.push(TopLevelGroup { primary, subitems });
            }

            for m in remote_machines {
                let mut sub = m.status.clone();
                if let Some(h) = &m.host {
                    if !h.is_empty() && h != &m.label {
                        sub = format!("{} · {}", h, sub);
                    }
                }
                groups.push(TopLevelGroup {
                    primary: JumpTarget {
                        kind: TargetKind::RemoteMachine,
                        hint: String::new(),
                        title: m.label.clone(),
                        subtitle: sub,
                        status: if m.connected {
                            AgentStatus::Done
                        } else {
                            AgentStatus::Idle
                        },
                        focused: false,
                        action: JumpAction::FocusRemoteMachine(m.id.clone()),
                        workspace_id: None,
                        parent_workspace_id: None,
                        is_subitem: false,
                        pane_id: None,
                        rect: None,
                    },
                    subitems: Vec::new(),
                });
            }
        }

        // 3. Standalone Tabs section:
        //    - In `Scope::Tabs`, tabs get direct 1-key top-level hints.
        //    - In `Scope::All`, tabs of multi-tab workspaces are already subitems of their workspace,
        //      so only add standalone tabs if workspaces are disabled (`!cfg.show_workspaces`).
        let include_standalone_tabs =
            cfg.show_tabs && (scope == Scope::Tabs || (scope == Scope::All && !cfg.show_workspaces));
        if include_standalone_tabs {
            let mut visible_tabs: Vec<_> = snapshot
                .tabs
                .iter()
                .filter(|t| {
                    cfg.show_all_tabs || focused_ws_id.map_or(true, |wid| t.workspace_id == wid)
                })
                .collect();
            visible_tabs.sort_by_key(|t| {
                let ws_num = ws_by_id
                    .get(t.workspace_id.as_str())
                    .map(|w| w.number)
                    .unwrap_or(0);
                (ws_num, t.number)
            });

            for tab in visible_tabs {
                if !cfg.include_current && tab.focused {
                    continue;
                }
                let subtitle = if cfg.show_all_tabs {
                    let ws_name = ws_by_id
                        .get(tab.workspace_id.as_str())
                        .map(|w| w.label.as_str())
                        .unwrap_or("");
                    format!("{} · {}p", ws_name, tab.pane_count)
                } else {
                    format!(
                        "{} pane{}",
                        tab.pane_count,
                        if tab.pane_count == 1 { "" } else { "s" }
                    )
                };
                groups.push(TopLevelGroup {
                    primary: JumpTarget {
                        kind: TargetKind::Tab,
                        hint: String::new(),
                        title: format!("{}: {}", tab.number, tab.label),
                        subtitle,
                        status: tab.agent_status.clone(),
                        focused: tab.focused,
                        action: JumpAction::FocusWorkspaceTab {
                            workspace_id: tab.workspace_id.clone(),
                            tab_id: tab.tab_id.clone(),
                        },
                        workspace_id: None,
                        parent_workspace_id: Some(tab.workspace_id.clone()),
                        is_subitem: false,
                        pane_id: None,
                        rect: None,
                    },
                    subitems: Vec::new(),
                });
            }
        }

        // 4. Visible Panes (in the active tab, ordered spatially top-to-bottom, left-to-right)
        if cfg.show_panes && matches!(scope, Scope::All | Scope::Panes) {
            let mut rect_by_pane: HashMap<&str, PaneLayoutRect> = HashMap::new();
            if let Some(layout) = &active_layout {
                for lp in &layout.panes {
                    rect_by_pane.insert(lp.pane_id.as_str(), lp.rect);
                }
            }

            let mut visible_panes: Vec<_> = snapshot
                .panes
                .iter()
                .filter(|p| focused_tab_id.map_or(true, |tid| p.tab_id == tid))
                .collect();

            visible_panes.sort_by_key(|p| {
                rect_by_pane
                    .get(p.pane_id.as_str())
                    .map(|r| (r.y, r.x))
                    .unwrap_or((u16::MAX, u16::MAX))
            });

            for (idx, pane) in visible_panes.into_iter().enumerate() {
                if !cfg.include_current && pane.focused {
                    continue;
                }
                let title = pane
                    .label
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| pane.display_agent.as_deref().filter(|s| !s.is_empty()))
                    .or_else(|| pane.agent.as_deref().filter(|s| !s.is_empty()))
                    .or_else(|| pane.terminal_title_stripped.as_deref().filter(|s| !s.is_empty()))
                    .or_else(|| pane.title.as_deref().filter(|s| !s.is_empty()))
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("pane {}", idx + 1));

                let subtitle = pane
                    .foreground_cwd
                    .as_deref()
                    .or(pane.cwd.as_deref())
                    .map(short_path)
                    .unwrap_or_else(|| pane.pane_id.clone());

                groups.push(TopLevelGroup {
                    primary: JumpTarget {
                        kind: TargetKind::Pane,
                        hint: String::new(),
                        title,
                        subtitle,
                        status: pane.agent_status.clone(),
                        focused: pane.focused,
                        action: JumpAction::FocusPane(pane.pane_id.clone()),
                        workspace_id: None,
                        parent_workspace_id: None,
                        is_subitem: false,
                        pane_id: Some(pane.pane_id.clone()),
                        rect: rect_by_pane.get(pane.pane_id.as_str()).copied(),
                    },
                    subitems: Vec::new(),
                });
            }
        }

        // 5. Agents (all active agents across workspaces, matching Herdr sidebar)
        if cfg.show_agents && matches!(scope, Scope::All | Scope::Agents) {
            for ag in &snapshot.agents {
                if !cfg.include_current && ag.focused {
                    continue;
                }
                let agent_name = ag
                    .display_agent
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| ag.agent.as_deref().filter(|s| !s.is_empty()))
                    .or_else(|| ag.name.as_deref().filter(|s| !s.is_empty()))
                    .unwrap_or("agent");

                let ws_name = ws_by_id
                    .get(ag.workspace_id.as_str())
                    .map(|w| w.label.as_str())
                    .unwrap_or("");
                let tab_name = tab_label_by_id
                    .get(ag.tab_id.as_str())
                    .copied()
                    .unwrap_or("");

                let title_extra = ag
                    .terminal_title_stripped
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or_else(|| ag.title.as_deref().filter(|s| !s.is_empty()));

                let title = match title_extra {
                    Some(t) if t != agent_name => format!("{} — {}", agent_name, t),
                    _ => agent_name.to_string(),
                };

                let subtitle = match (ws_name.is_empty(), tab_name.is_empty()) {
                    (false, false) => {
                        format!("{}/{} · {}", ws_name, tab_name, ag.agent_status.label())
                    }
                    (false, true) => format!("{} · {}", ws_name, ag.agent_status.label()),
                    _ => ag.agent_status.label().to_string(),
                };

                groups.push(TopLevelGroup {
                    primary: JumpTarget {
                        kind: TargetKind::Agent,
                        hint: String::new(),
                        title,
                        subtitle,
                        status: ag.agent_status.clone(),
                        focused: ag.focused,
                        action: JumpAction::FocusAgent(ag.pane_id.clone()),
                        workspace_id: None,
                        parent_workspace_id: None,
                        is_subitem: false,
                        pane_id: Some(ag.pane_id.clone()),
                        rect: None,
                    },
                    subitems: Vec::new(),
                });
            }
        }

        // 0. Marked (workspace, tab) positions — appear first in the jump list under `cfg.mark_key` (`m`).
        let mut mark_targets: Vec<JumpTarget> = Vec::new();
        if cfg.show_marks && matches!(scope, Scope::All | Scope::Marks) {
            for mark in marks {
                let Some(tab) = tab_by_id.get(mark.tab_id.as_str()) else {
                    continue;
                };
                let ws = ws_by_id.get(mark.workspace_id.as_str()).copied();
                let ws_label = ws
                    .map(|w| w.label.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(mark.workspace_label.as_str());
                let tab_label = if tab.label.is_empty() {
                    mark.tab_label.as_str()
                } else {
                    tab.label.as_str()
                };
                let is_focused = tab.focused && ws.is_some_and(|w| w.focused);
                mark_targets.push(JumpTarget {
                    kind: TargetKind::Mark,
                    hint: String::new(),
                    title: format!("{} / {}", ws_label, tab_label),
                    subtitle: format!("tab {} · {}p", tab.number, tab.pane_count),
                    status: tab.agent_status.clone(),
                    focused: is_focused,
                    action: JumpAction::FocusWorkspaceTab {
                        workspace_id: mark.workspace_id.clone(),
                        tab_id: mark.tab_id.clone(),
                    },
                    workspace_id: None,
                    parent_workspace_id: Some(mark.workspace_id.clone()),
                    is_subitem: false,
                    pane_id: None,
                    rect: None,
                });
            }
        }

        // Assign hints:
        //   - Marks (when present in Scope::All) own the reserved `cfg.mark_key` (default `m`):
        //       * 1 mark  -> `m` (single keypress!)
        //       * 2+ marks -> `ma`, `mb`, `mc`, ... (indented under `m`)
        //     In Scope::Marks, marks get direct single keys `a`, `b`, `c`, ...
        //   - Top-level groups get prefix-free base hints from `cfg.keys` (excluding `cfg.mark_key`
        //     when marks are active in Scope::All so there are zero collisions).
        //   - Multi-tab workspaces expand: `cc` = workspace itself, `ca`/`cb`/`cd` = its tabs.
        let mut targets = Vec::new();

        if !mark_targets.is_empty() {
            if scope == Scope::Marks {
                let direct_hints = hints::assign_hints(mark_targets.len(), &cfg.keys);
                for (mut mt, h) in mark_targets.into_iter().zip(direct_hints) {
                    mt.hint = h;
                    targets.push(mt);
                }
            } else if mark_targets.len() == 1 {
                let mut mt = mark_targets.remove(0);
                mt.hint = cfg.mark_key.to_string();
                targets.push(mt);
            } else {
                let sub_hints = hints::assign_hints(mark_targets.len(), &cfg.keys);
                for (mut mt, sub) in mark_targets.into_iter().zip(sub_hints) {
                    mt.hint = format!("{}{}", cfg.mark_key, sub);
                    mt.is_subitem = true;
                    targets.push(mt);
                }
            }
        }

        let reserve_mark_key = scope == Scope::All && !targets.is_empty();
        let top_alphabet: Vec<char> = if reserve_mark_key {
            let filtered: Vec<char> = cfg
                .keys
                .iter()
                .copied()
                .filter(|&c| c != cfg.mark_key)
                .collect();
            if filtered.len() >= 2 {
                filtered
            } else {
                cfg.keys.clone()
            }
        } else {
            cfg.keys.clone()
        };

        let base_hints = hints::assign_hints(groups.len(), &top_alphabet);

        for (mut group, base_hint) in groups.into_iter().zip(base_hints) {
            if group.subitems.is_empty() {
                group.primary.hint = base_hint;
                targets.push(group.primary);
            } else {
                let self_char = base_hint
                    .chars()
                    .last()
                    .or_else(|| cfg.keys.first().copied())
                    .unwrap_or('a');

                group.primary.hint = format!("{}{}", base_hint, self_char);
                targets.push(group.primary);

                let sub_alphabet: Vec<char> = cfg
                    .keys
                    .iter()
                    .copied()
                    .filter(|&ch| ch != self_char)
                    .collect();
                let sub_hints = hints::assign_hints(group.subitems.len(), &sub_alphabet);

                for (mut tab_target, sub_hint) in group.subitems.into_iter().zip(sub_hints) {
                    tab_target.hint = format!("{}{}", base_hint, sub_hint);
                    targets.push(tab_target);
                }
            }
        }

        Self {
            targets,
            active_layout,
            active_workspace_id: focused_ws_id.map(str::to_string),
            active_workspace_label,
            active_tab_label,
        }
    }

    pub fn hints(&self) -> Vec<String> {
        self.targets.iter().map(|t| t.hint.clone()).collect()
    }
}

fn build_workspace_tab_subitems(
    ws: &WorkspaceInfo,
    tabs_by_ws: &HashMap<&str, Vec<&TabInfo>>,
    cfg: &Config,
) -> Vec<JumpTarget> {
    if !cfg.show_tabs {
        return Vec::new();
    }
    let Some(ws_tabs) = tabs_by_ws.get(ws.workspace_id.as_str()) else {
        return Vec::new();
    };
    // Only expand as subitems when workspace has multiple tabs (2+);
    // 0 or 1 tab keeps the workspace as a single-key jump!
    if ws_tabs.len() <= 1 {
        return Vec::new();
    }

    ws_tabs
        .iter()
        .map(|tab| JumpTarget {
            kind: TargetKind::Tab,
            hint: String::new(),
            title: format!("{}: {}", tab.number, tab.label),
            subtitle: format!("{}p", tab.pane_count),
            status: tab.agent_status.clone(),
            focused: tab.focused && ws.focused,
            action: JumpAction::FocusWorkspaceTab {
                workspace_id: ws.workspace_id.clone(),
                tab_id: tab.tab_id.clone(),
            },
            workspace_id: None,
            parent_workspace_id: Some(ws.workspace_id.clone()),
            is_subitem: true,
            pane_id: None,
            rect: None,
        })
        .collect()
}

pub fn execute_jump(client: &HerdrClient, action: &JumpAction) -> Result<(), String> {
    match action {
        JumpAction::FocusWorkspace(id) => client.focus_workspace(id),
        JumpAction::FocusWorkspaceTab {
            workspace_id,
            tab_id,
        } => client.focus_workspace_tab(workspace_id, tab_id),
        JumpAction::FocusPane(id) => client.focus_pane(id),
        JumpAction::FocusAgent(pane_id) => client.focus_agent(pane_id),
        JumpAction::FocusRemoteMachine(machine_id) => client.focus_remote_machine(machine_id),
    }
}

fn is_remote_workspace(ws: &WorkspaceInfo, cfg: &Config) -> bool {
    if ws.tokens.contains_key("machine")
        || ws.tokens.contains_key("remote")
        || ws.tokens.contains_key("host")
    {
        return true;
    }
    for prefix in &cfg.remote_prefixes {
        if !prefix.is_empty() && ws.label.starts_with(prefix) {
            return true;
        }
    }
    if let Some((host, rest)) = ws.label.split_once(':') {
        if host.len() >= 2
            && !rest.is_empty()
            && !rest.starts_with('/')
            && !rest.starts_with(' ')
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_')
            && host.chars().any(|c| c.is_ascii_alphabetic())
        {
            return true;
        }
    }
    false
}

fn short_path(path: &str) -> String {
    let p = Path::new(path);
    let mut parts: Vec<&str> = p
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(os) => os.to_str(),
            _ => None,
        })
        .collect();
    if parts.len() <= 2 {
        return path.to_string();
    }
    let tail = parts.split_off(parts.len() - 2);
    format!("…/{}", tail.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::herdr::{AgentInfo, PaneInfo, PaneLayoutPane, TabInfo};
    use std::collections::BTreeMap;

    fn sample_snapshot() -> SessionSnapshot {
        let mut remote_tokens = BTreeMap::new();
        remote_tokens.insert("machine".to_string(), "gpu-box".to_string());

        SessionSnapshot {
            focused_workspace_id: Some("ws-1".to_string()),
            focused_tab_id: Some("tab-1".to_string()),
            focused_pane_id: Some("pane-1".to_string()),
            workspaces: vec![
                WorkspaceInfo {
                    workspace_id: "ws-1".to_string(),
                    number: 1,
                    label: "herdr-jumpr".to_string(),
                    focused: true,
                    pane_count: 2,
                    tab_count: 1,
                    active_tab_id: "tab-1".to_string(),
                    agent_status: AgentStatus::Working,
                    tokens: BTreeMap::new(),
                    worktree: None,
                },
                WorkspaceInfo {
                    workspace_id: "ws-2".to_string(),
                    number: 2,
                    label: "garrick".to_string(),
                    focused: false,
                    pane_count: 3,
                    tab_count: 3,
                    active_tab_id: "tab-2a".to_string(),
                    agent_status: AgentStatus::Idle,
                    tokens: BTreeMap::new(),
                    worktree: None,
                },
                WorkspaceInfo {
                    workspace_id: "ws-3".to_string(),
                    number: 3,
                    label: "prod-api".to_string(),
                    focused: false,
                    pane_count: 2,
                    tab_count: 2,
                    active_tab_id: "tab-3a".to_string(),
                    agent_status: AgentStatus::Idle,
                    tokens: remote_tokens,
                    worktree: None,
                },
            ],
            tabs: vec![
                TabInfo {
                    tab_id: "tab-1".to_string(),
                    workspace_id: "ws-1".to_string(),
                    number: 1,
                    label: "agents".to_string(),
                    focused: true,
                    pane_count: 2,
                    agent_status: AgentStatus::Working,
                },
                TabInfo {
                    tab_id: "tab-2a".to_string(),
                    workspace_id: "ws-2".to_string(),
                    number: 1,
                    label: "main".to_string(),
                    focused: true,
                    pane_count: 1,
                    agent_status: AgentStatus::Idle,
                },
                TabInfo {
                    tab_id: "tab-2b".to_string(),
                    workspace_id: "ws-2".to_string(),
                    number: 2,
                    label: "review".to_string(),
                    focused: false,
                    pane_count: 1,
                    agent_status: AgentStatus::Idle,
                },
                TabInfo {
                    tab_id: "tab-2c".to_string(),
                    workspace_id: "ws-2".to_string(),
                    number: 3,
                    label: "logs".to_string(),
                    focused: false,
                    pane_count: 1,
                    agent_status: AgentStatus::Idle,
                },
                TabInfo {
                    tab_id: "tab-3a".to_string(),
                    workspace_id: "ws-3".to_string(),
                    number: 1,
                    label: "api".to_string(),
                    focused: true,
                    pane_count: 1,
                    agent_status: AgentStatus::Idle,
                },
                TabInfo {
                    tab_id: "tab-3b".to_string(),
                    workspace_id: "ws-3".to_string(),
                    number: 2,
                    label: "db".to_string(),
                    focused: false,
                    pane_count: 1,
                    agent_status: AgentStatus::Idle,
                },
            ],
            panes: vec![
                PaneInfo {
                    pane_id: "pane-1".to_string(),
                    terminal_id: "term-1".to_string(),
                    workspace_id: "ws-1".to_string(),
                    tab_id: "tab-1".to_string(),
                    focused: true,
                    agent_status: AgentStatus::Working,
                    label: Some("claude".to_string()),
                    title: None,
                    terminal_title: None,
                    terminal_title_stripped: None,
                    agent: Some("claude".to_string()),
                    display_agent: Some("Claude Code".to_string()),
                    cwd: Some("/home/pavlo/Code/herdr-jumpr".to_string()),
                    foreground_cwd: None,
                    tokens: BTreeMap::new(),
                },
                PaneInfo {
                    pane_id: "pane-2".to_string(),
                    terminal_id: "term-2".to_string(),
                    workspace_id: "ws-1".to_string(),
                    tab_id: "tab-1".to_string(),
                    focused: false,
                    agent_status: AgentStatus::Idle,
                    label: Some("shell".to_string()),
                    title: None,
                    terminal_title: None,
                    terminal_title_stripped: None,
                    agent: None,
                    display_agent: None,
                    cwd: Some("/home/pavlo/Code/herdr-jumpr".to_string()),
                    foreground_cwd: None,
                    tokens: BTreeMap::new(),
                },
            ],
            layouts: vec![PaneLayoutSnapshot {
                workspace_id: "ws-1".to_string(),
                tab_id: "tab-1".to_string(),
                zoomed: false,
                area: PaneLayoutRect {
                    x: 0,
                    y: 0,
                    width: 100,
                    height: 40,
                },
                focused_pane_id: "pane-1".to_string(),
                panes: vec![
                    PaneLayoutPane {
                        pane_id: "pane-2".to_string(),
                        focused: false,
                        rect: PaneLayoutRect {
                            x: 50,
                            y: 0,
                            width: 50,
                            height: 40,
                        },
                    },
                    PaneLayoutPane {
                        pane_id: "pane-1".to_string(),
                        focused: true,
                        rect: PaneLayoutRect {
                            x: 0,
                            y: 0,
                            width: 50,
                            height: 40,
                        },
                    },
                ],
            }],
            agents: vec![AgentInfo {
                terminal_id: "term-1".to_string(),
                pane_id: "pane-1".to_string(),
                workspace_id: "ws-1".to_string(),
                tab_id: "tab-1".to_string(),
                focused: true,
                agent_status: AgentStatus::Working,
                agent: Some("claude".to_string()),
                display_agent: Some("Claude Code".to_string()),
                name: None,
                title: None,
                terminal_title_stripped: Some("Implementing hint tree".to_string()),
                cwd: None,
                foreground_cwd: None,
                tokens: BTreeMap::new(),
            }],
        }
    }

    #[test]
    fn single_tab_workspace_uses_one_key_and_multi_tab_uses_double_plus_subkeys() {
        let snap = sample_snapshot();
        let cfg = Config::default();
        let model = JumpModel::build(&snap, &[], &[], &cfg, Scope::All);

        // Top-level slots:
        //   a = ws-1 (1 tab -> single key `a`)
        //   b = ws-2 (3 tabs -> `bb` workspace, `ba`/`bc`/`bd` tabs; `b` skipped for tabs!)
        //   c = ws-3 remote (2 tabs -> `cc` workspace, `ca`/`cb` tabs)
        //   d = pane-1 (claude, x=0)
        //   e = pane-2 (shell, x=50)
        //   f = agent claude
        let pairs: Vec<(&str, TargetKind)> = model
            .targets
            .iter()
            .map(|t| (t.hint.as_str(), t.kind))
            .collect();

        assert_eq!(
            pairs,
            vec![
                ("a", TargetKind::Workspace),
                ("bb", TargetKind::Workspace),
                ("ba", TargetKind::Tab),
                ("bc", TargetKind::Tab),
                ("bd", TargetKind::Tab),
                ("cc", TargetKind::RemoteWorkspace),
                ("ca", TargetKind::Tab),
                ("cb", TargetKind::Tab),
                ("d", TargetKind::Pane),
                ("e", TargetKind::Pane),
                ("f", TargetKind::Agent),
            ]
        );

        // Verify global prefix-free invariant across all hints!
        let hints = model.hints();
        for (i, h1) in hints.iter().enumerate() {
            for (j, h2) in hints.iter().enumerate() {
                if i != j {
                    assert!(
                        !h2.starts_with(h1.as_str()),
                        "hint '{}' is a prefix of '{}'",
                        h1,
                        h2
                    );
                }
            }
        }
    }

    #[test]
    fn tabs_scope_gives_direct_single_keys() {
        let snap = sample_snapshot();
        let mut cfg = Config::default();
        cfg.show_all_tabs = true;
        let model = JumpModel::build(&snap, &[], &[], &cfg, Scope::Tabs);

        assert_eq!(model.targets.len(), 6);
        assert_eq!(model.targets[0].hint, "a");
        assert_eq!(model.targets[5].hint, "f");
        assert!(model.targets.iter().all(|t| !t.is_subitem));
    }

    #[test]
    fn marks_appear_first_under_m_key_without_collisions() {
        let snap = sample_snapshot();
        let cfg = Config::default();

        // Single mark -> direct `m` key, appears first in list
        let one_mark = vec![MarkEntry {
            workspace_id: "ws-2".into(),
            tab_id: "tab-2b".into(),
            workspace_label: "garrick".into(),
            tab_label: "review".into(),
        }];
        let model1 = JumpModel::build(&snap, &[], &one_mark, &cfg, Scope::All);
        assert_eq!(model1.targets[0].kind, TargetKind::Mark);
        assert_eq!(model1.targets[0].hint, "m");
        assert_eq!(model1.targets[0].title, "garrick / review");
        assert!(!model1.targets[0].is_subitem);

        // Two marks -> `ma`, `mb` at the very top, prefix-free against all other items
        let two_marks = vec![
            MarkEntry {
                workspace_id: "ws-2".into(),
                tab_id: "tab-2b".into(),
                workspace_label: "garrick".into(),
                tab_label: "review".into(),
            },
            MarkEntry {
                workspace_id: "ws-3".into(),
                tab_id: "tab-3b".into(),
                workspace_label: "prod-api".into(),
                tab_label: "db".into(),
            },
        ];
        let model2 = JumpModel::build(&snap, &[], &two_marks, &cfg, Scope::All);
        assert_eq!(model2.targets[0].kind, TargetKind::Mark);
        assert_eq!(model2.targets[0].hint, "ma");
        assert_eq!(model2.targets[1].kind, TargetKind::Mark);
        assert_eq!(model2.targets[1].hint, "mb");
        assert!(model2.targets[2..].iter().all(|t| !t.hint.starts_with('m')));
    }
}
