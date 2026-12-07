use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::herdr::SessionSnapshot;
use crate::json::{self, JsonValue};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkEntry {
    pub workspace_id: String,
    pub tab_id: String,
    pub workspace_label: String,
    pub tab_label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToggleOutcome {
    Added,
    Removed,
}

#[derive(Debug, Clone)]
pub struct MarkStore {
    path: PathBuf,
    pub entries: Vec<MarkEntry>,
}

impl MarkStore {
    pub fn load() -> Self {
        let path = default_marks_path();
        Self::load_from(path)
    }

    pub fn load_from(path: PathBuf) -> Self {
        let entries = fs::read_to_string(&path)
            .ok()
            .and_then(|text| parse_marks_json(&text))
            .unwrap_or_default();
        Self { path, entries }
    }

    /// Toggles the mark for `(workspace_id, tab_id)`: removes it if present, otherwise appends it.
    pub fn toggle(&mut self, entry: MarkEntry) -> ToggleOutcome {
        if let Some(pos) = self
            .entries
            .iter()
            .position(|m| m.workspace_id == entry.workspace_id && m.tab_id == entry.tab_id)
        {
            self.entries.remove(pos);
            ToggleOutcome::Removed
        } else {
            self.entries.push(entry);
            ToggleOutcome::Added
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Filters out marks whose workspace or tab no longer exists in `snapshot`,
    /// refreshing labels if the workspace or tab was renamed.
    /// Returns `true` if any entries were pruned or updated.
    pub fn sync_with_snapshot(&mut self, snapshot: &SessionSnapshot) -> bool {
        let live_tabs: HashSet<(&str, &str)> = snapshot
            .tabs
            .iter()
            .map(|t| (t.workspace_id.as_str(), t.tab_id.as_str()))
            .collect();

        let prev_len = self.entries.len();
        self.entries
            .retain(|m| live_tabs.contains(&(m.workspace_id.as_str(), m.tab_id.as_str())));
        let mut changed = self.entries.len() != prev_len;

        for mark in &mut self.entries {
            if let Some(ws) = snapshot
                .workspaces
                .iter()
                .find(|w| w.workspace_id == mark.workspace_id)
            {
                if mark.workspace_label != ws.label {
                    mark.workspace_label = ws.label.clone();
                    changed = true;
                }
            }
            if let Some(tab) = snapshot.tabs.iter().find(|t| t.tab_id == mark.tab_id) {
                if mark.tab_label != tab.label {
                    mark.tab_label = tab.label.clone();
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn save(&self) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                format!("failed creating marks dir {}: {}", parent.display(), e)
            })?;
        }

        let arr: Vec<JsonValue> = self
            .entries
            .iter()
            .map(|m| {
                JsonValue::obj(vec![
                    ("workspace_id", JsonValue::String(m.workspace_id.clone())),
                    ("tab_id", JsonValue::String(m.tab_id.clone())),
                    (
                        "workspace_label",
                        JsonValue::String(m.workspace_label.clone()),
                    ),
                    ("tab_label", JsonValue::String(m.tab_label.clone())),
                ])
            })
            .collect();
        let payload = JsonValue::obj(vec![
            ("version", JsonValue::Int(1)),
            ("marks", JsonValue::Array(arr)),
        ])
        .to_json_string();

        let tmp = tmp_path(&self.path);
        fs::write(&tmp, format!("{}\n", payload))
            .map_err(|e| format!("failed writing {}: {}", tmp.display(), e))?;
        fs::rename(&tmp, &self.path)
            .map_err(|e| format!("failed renaming marks file {}: {}", self.path.display(), e))
    }
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "marks.json".to_string());
    name.push_str(&format!(".tmp.{}", std::process::id()));
    path.with_file_name(name)
}

fn default_marks_path() -> PathBuf {
    if let Ok(dir) = env::var("HERDR_PLUGIN_STATE_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir).join("marks.json");
        }
    }
    if let Ok(cfg_dir) = env::var("HERDR_PLUGIN_CONFIG_DIR") {
        if !cfg_dir.is_empty() {
            return PathBuf::from(cfg_dir).join("marks.json");
        }
    }
    if let Ok(appdata) = env::var("APPDATA") {
        if !appdata.is_empty() {
            return PathBuf::from(appdata)
                .join("herdr")
                .join("plugins")
                .join("state")
                .join("herdr-jumpr")
                .join("marks.json");
        }
    }
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg)
                .join("herdr")
                .join("plugins")
                .join("state")
                .join("herdr-jumpr")
                .join("marks.json");
        }
    }
    if let Ok(home) = env::var("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home)
                .join(".config")
                .join("herdr")
                .join("plugins")
                .join("state")
                .join("herdr-jumpr")
                .join("marks.json");
        }
    }
    env::temp_dir().join("herdr-jumpr-marks.json")
}

fn parse_marks_json(text: &str) -> Option<Vec<MarkEntry>> {
    let parsed = json::parse(text.trim()).ok()?;
    let arr = parsed.get_array("marks").or_else(|| parsed.as_array())?;
    let mut out = Vec::new();
    for item in arr {
        let workspace_id = item.get_str("workspace_id")?.to_string();
        let tab_id = item.get_str("tab_id")?.to_string();
        if workspace_id.is_empty() || tab_id.is_empty() {
            continue;
        }
        let workspace_label = item
            .get_str("workspace_label")
            .unwrap_or("")
            .to_string();
        let tab_label = item.get_str("tab_label").unwrap_or("").to_string();
        out.push(MarkEntry {
            workspace_id,
            tab_id,
            workspace_label,
            tab_label,
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_save_and_reload_marks() {
        let path = env::temp_dir().join(format!("herdr-jumpr-marks-test-{}.json", std::process::id()));
        let _ = fs::remove_file(&path);

        let mut store = MarkStore::load_from(path.clone());
        assert!(store.entries.is_empty());

        let m1 = MarkEntry {
            workspace_id: "w1".into(),
            tab_id: "w1:t2".into(),
            workspace_label: "api".into(),
            tab_label: "review".into(),
        };
        let m2 = MarkEntry {
            workspace_id: "w2".into(),
            tab_id: "w2:t1".into(),
            workspace_label: "web".into(),
            tab_label: "main".into(),
        };

        assert_eq!(store.toggle(m1.clone()), ToggleOutcome::Added);
        assert_eq!(store.toggle(m2.clone()), ToggleOutcome::Added);
        store.save().expect("save marks");

        let mut reloaded = MarkStore::load_from(path.clone());
        assert_eq!(reloaded.entries, vec![m1.clone(), m2.clone()]);

        // Toggle m1 off
        assert_eq!(reloaded.toggle(m1), ToggleOutcome::Removed);
        assert_eq!(reloaded.entries, vec![m2]);

        let _ = fs::remove_file(&path);
    }
}
