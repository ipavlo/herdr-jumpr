use std::env;
use std::fs;
use std::path::PathBuf;

use crate::json::JsonValue;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopupDim {
    Percent(String),
    Cells(u16),
}

impl PopupDim {
    pub fn to_json(&self) -> JsonValue {
        match self {
            PopupDim::Percent(s) => JsonValue::String(s.clone()),
            PopupDim::Cells(n) => JsonValue::Int(*n as i64),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    /// Ordered hint characters used by the hint tree (default: a..z).
    pub keys: Vec<char>,
    /// Whether to inject `$<badge_token>` badges into Herdr's sidebar while jump mode is open.
    pub sidebar_badges: bool,
    /// Metadata token name for `[ui.sidebar.spaces]` / `[ui.sidebar.agents]`.
    pub badge_token: String,
    /// Format string for sidebar badge (`{key}` is replaced with the hint key).
    pub badge_format: String,
    /// Safety TTL (milliseconds) for sidebar badges in case the process is killed abruptly.
    pub badge_ttl_ms: u64,
    /// Popup outer width (percentage like "84%" or terminal cells).
    pub popup_width: PopupDim,
    /// Popup outer height (percentage like "80%" or terminal cells).
    pub popup_height: PopupDim,
    /// Include workspaces in jump targets.
    pub show_workspaces: bool,
    /// Include visible tabs in jump targets.
    pub show_tabs: bool,
    /// Include tabs from ALL workspaces rather than only the active workspace.
    pub show_all_tabs: bool,
    /// Include visible split panes in the active tab.
    pub show_panes: bool,
    /// Include active agents in jump targets.
    pub show_agents: bool,
    /// Include remote machines and mirrored remote workspaces.
    pub show_remote: bool,
    /// Include saved marks at the top of the jump list under `mark_key`.
    pub show_marks: bool,
    /// Reserved prefix key for marked `(workspace, tab)` positions (default: `'m'`).
    pub mark_key: char,
    /// Show an in-app Herdr toast notification when toggling or clearing marks.
    pub mark_toast: bool,
    /// Maximum number of entries kept in the navigation jump stack.
    pub history_max_entries: usize,
    /// Show a toast notification on `back` / `forward` navigation.
    pub history_toast: bool,
    /// Include the currently focused item in hint assignment.
    pub include_current: bool,
    /// Optional workspace label prefixes treated as remote workspaces (e.g. `["prod:", "devbox:"]`).
    pub remote_prefixes: Vec<String>,
    /// Timeout (ms) when probing `herdr machine status --json` for remote machines.
    pub remote_probe_timeout_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            keys: "abcdefghijklmnopqrstuvwxyz".chars().collect(),
            sidebar_badges: true,
            badge_token: "jump".to_string(),
            badge_format: "[{key}]".to_string(),
            badge_ttl_ms: 15_000,
            popup_width: PopupDim::Percent("84%".to_string()),
            popup_height: PopupDim::Percent("80%".to_string()),
            show_workspaces: true,
            show_tabs: true,
            show_all_tabs: false,
            show_panes: true,
            show_agents: true,
            show_remote: true,
            show_marks: true,
            mark_key: 'm',
            mark_toast: true,
            history_max_entries: 50,
            history_toast: false,
            include_current: true,
            remote_prefixes: Vec::new(),
            remote_probe_timeout_ms: 180,
        }
    }
}

impl Config {
    pub fn load() -> Self {
        let mut cfg = Self::default();
        if let Some(path) = config_file_path() {
            if let Ok(content) = fs::read_to_string(path) {
                cfg.apply_toml(&content);
            }
        }
        // Env overrides for quick experimentation or scoped invocations
        if let Ok(keys) = env::var("HERDR_JUMPR_KEYS") {
            let parsed = sanitize_keys(&keys);
            if parsed.len() >= 2 {
                cfg.keys = parsed;
            }
        }
        if let Ok(val) = env::var("HERDR_JUMPR_SIDEBAR_BADGES") {
            if let Some(b) = parse_bool(&val) {
                cfg.sidebar_badges = b;
            }
        }
        cfg
    }

    #[cfg(test)]
    pub fn format_badge(&self, hint: &str) -> String {
        self.badge_format.replace("{key}", hint)
    }

    pub fn apply_toml(&mut self, content: &str) {
        for raw_line in content.lines() {
            let line = strip_toml_comment(raw_line).trim();
            if line.is_empty() || line.starts_with('[') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            match key {
                "keys" => {
                    if let Some(s) = parse_toml_string(val) {
                        let chars = sanitize_keys(&s);
                        if chars.len() >= 2 {
                            self.keys = chars;
                        }
                    }
                }
                "sidebar_badges" => {
                    if let Some(b) = parse_bool(val) {
                        self.sidebar_badges = b;
                    }
                }
                "badge_token" => {
                    if let Some(s) = parse_toml_string(val) {
                        if !s.is_empty()
                            && s.len() <= 32
                            && s.chars()
                                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                        {
                            self.badge_token = s;
                        }
                    }
                }
                "badge_format" => {
                    if let Some(s) = parse_toml_string(val) {
                        self.badge_format = s;
                    }
                }
                "badge_ttl_ms" => {
                    if let Ok(n) = val.parse::<u64>() {
                        self.badge_ttl_ms = n.clamp(1_000, 300_000);
                    }
                }
                "popup_width" => {
                    if let Some(dim) = parse_popup_dim(val) {
                        self.popup_width = dim;
                    }
                }
                "popup_height" => {
                    if let Some(dim) = parse_popup_dim(val) {
                        self.popup_height = dim;
                    }
                }
                "show_workspaces" => {
                    if let Some(b) = parse_bool(val) {
                        self.show_workspaces = b;
                    }
                }
                "show_tabs" => {
                    if let Some(b) = parse_bool(val) {
                        self.show_tabs = b;
                    }
                }
                "show_all_tabs" => {
                    if let Some(b) = parse_bool(val) {
                        self.show_all_tabs = b;
                    }
                }
                "show_panes" => {
                    if let Some(b) = parse_bool(val) {
                        self.show_panes = b;
                    }
                }
                "show_agents" => {
                    if let Some(b) = parse_bool(val) {
                        self.show_agents = b;
                    }
                }
                "show_remote" => {
                    if let Some(b) = parse_bool(val) {
                        self.show_remote = b;
                    }
                }
                "show_marks" => {
                    if let Some(b) = parse_bool(val) {
                        self.show_marks = b;
                    }
                }
                "mark_key" => {
                    if let Some(s) = parse_toml_string(val) {
                        if let Some(ch) = s.chars().find(|c| c.is_ascii_graphic()) {
                            self.mark_key = ch;
                        }
                    }
                }
                "mark_toast" => {
                    if let Some(b) = parse_bool(val) {
                        self.mark_toast = b;
                    }
                }
                "history_max_entries" => {
                    if let Ok(n) = val.parse::<usize>() {
                        self.history_max_entries = n.clamp(2, 500);
                    }
                }
                "history_toast" => {
                    if let Some(b) = parse_bool(val) {
                        self.history_toast = b;
                    }
                }
                "include_current" => {
                    if let Some(b) = parse_bool(val) {
                        self.include_current = b;
                    }
                }
                "remote_prefixes" => {
                    if let Some(arr) = parse_toml_string_array(val) {
                        self.remote_prefixes = arr;
                    }
                }
                "remote_probe_timeout_ms" => {
                    if let Ok(n) = val.parse::<u64>() {
                        self.remote_probe_timeout_ms = n.clamp(0, 5_000);
                    }
                }
                _ => {}
            }
        }
    }
}

fn config_file_path() -> Option<PathBuf> {
    if let Ok(dir) = env::var("HERDR_PLUGIN_CONFIG_DIR") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir).join("config.toml"));
        }
    }
    if let Ok(appdata) = env::var("APPDATA") {
        if !appdata.is_empty() {
            return Some(
                PathBuf::from(appdata)
                    .join("herdr")
                    .join("plugins")
                    .join("config")
                    .join("herdr-jumpr")
                    .join("config.toml"),
            );
        }
    }
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Some(
                PathBuf::from(xdg)
                    .join("herdr")
                    .join("plugins")
                    .join("config")
                    .join("herdr-jumpr")
                    .join("config.toml"),
            );
        }
    }
    if let Ok(home) = env::var("HOME") {
        if !home.is_empty() {
            return Some(
                PathBuf::from(home)
                    .join(".config")
                    .join("herdr")
                    .join("plugins")
                    .join("config")
                    .join("herdr-jumpr")
                    .join("config.toml"),
            );
        }
    }
    None
}

pub fn sanitize_keys(s: &str) -> Vec<char> {
    let mut seen = Vec::new();
    for ch in s.chars() {
        if ch.is_ascii_graphic() && !seen.contains(&ch) {
            seen.push(ch);
        }
    }
    seen
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_double && !in_single => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn parse_bool(val: &str) -> Option<bool> {
    match val.trim() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

fn parse_toml_string(val: &str) -> Option<String> {
    let v = val.trim();
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        let inner = &v[1..v.len() - 1];
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => out.push(other),
                    None => break,
                }
            } else {
                out.push(c);
            }
        }
        return Some(out);
    }
    if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        return Some(v[1..v.len() - 1].to_string());
    }
    None
}

fn parse_toml_string_array(val: &str) -> Option<Vec<String>> {
    let v = val.trim();
    if !(v.starts_with('[') && v.ends_with(']')) {
        return None;
    }
    let inner = v[1..v.len() - 1].trim();
    if inner.is_empty() {
        return Some(Vec::new());
    }
    let mut items = Vec::new();
    for part in inner.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if let Some(s) = parse_toml_string(p) {
            items.push(s);
        }
    }
    Some(items)
}

fn parse_popup_dim(val: &str) -> Option<PopupDim> {
    if let Some(s) = parse_toml_string(val) {
        let trimmed = s.trim();
        if let Some(num) = trimmed.strip_suffix('%') {
            if let Ok(pct) = num.parse::<u16>() {
                if (1..=100).contains(&pct) {
                    return Some(PopupDim::Percent(format!("{pct}%")));
                }
            }
        }
        return None;
    }
    if let Ok(cells) = val.trim().parse::<u16>() {
        if cells > 0 {
            return Some(PopupDim::Cells(cells));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_custom_toml() {
        let mut cfg = Config::default();
        cfg.apply_toml(
            r#"
            # Home-row hint alphabet
            keys = "asdfghjkl"
            sidebar_badges = false
            badge_token = "hint"
            badge_format = "({key})"
            popup_width = "90%"
            popup_height = 28
            show_all_tabs = true
            remote_prefixes = ["prod:", "staging:"]
            "#,
        );
        assert_eq!(cfg.keys, vec!['a', 's', 'd', 'f', 'g', 'h', 'j', 'k', 'l']);
        assert!(!cfg.sidebar_badges);
        assert_eq!(cfg.badge_token, "hint");
        assert_eq!(cfg.format_badge("a"), "(a)");
        assert_eq!(cfg.popup_width, PopupDim::Percent("90%".to_string()));
        assert_eq!(cfg.popup_height, PopupDim::Cells(28));
        assert!(cfg.show_all_tabs);
        assert_eq!(cfg.remote_prefixes, vec!["prod:", "staging:"]);
    }
}
