use std::collections::{HashMap, HashSet};
use std::env;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::herdr::SessionSnapshot;
use crate::json::{self, JsonValue};

/// Window (ms) for coalescing rapid workspace -> tab -> pane focus event bursts into one entry.
const BURST_COALESCE_MS: u64 = 150;
/// Window (ms) for ignoring Herdr focus events caused by our own `back` / `forward` jump.
const SELF_JUMP_SUPPRESS_MS: u64 = 550;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub workspace_id: String,
    pub tab_id: String,
    pub pane_id: Option<String>,
    pub workspace_label: String,
    pub tab_label: String,
}

impl HistoryEntry {
    pub fn same_location(&self, other: &Self) -> bool {
        self.workspace_id == other.workspace_id
            && self.tab_id == other.tab_id
            && match (&self.pane_id, &other.pane_id) {
                (Some(a), Some(b)) => a == b,
                (None, None) => true,
                _ => false,
            }
    }

    pub fn display_label(&self) -> String {
        match (self.workspace_label.is_empty(), self.tab_label.is_empty()) {
            (false, false) => format!("{} / {}", self.workspace_label, self.tab_label),
            (false, true) => self.workspace_label.clone(),
            _ => format!("{} / {}", self.workspace_id, self.tab_id),
        }
    }
}

#[derive(Debug, Clone)]
pub struct HistoryStore {
    path: PathBuf,
    pub entries: Vec<HistoryEntry>,
    pub cursor: usize,
    pub last_push_unix_ms: u64,
    pub suppress_until_unix_ms: u64,
}

/// Simple cross-platform file lock guard using atomic `create_new`.
pub struct FileLock {
    lock_path: PathBuf,
}

impl FileLock {
    pub fn acquire(target_path: &Path) -> Option<Self> {
        if let Some(parent) = target_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut name = target_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "history.json".to_string());
        name.push_str(".lock");
        let lock_path = target_path.with_file_name(name);

        for attempt in 0..25 {
            match OpenOptions::new().write(true).create_new(true).open(&lock_path) {
                Ok(_) => return Some(Self { lock_path }),
                Err(_) => {
                    // Clean up stale lock older than 2 seconds
                    if let Ok(meta) = fs::metadata(&lock_path) {
                        if let Ok(modified) = meta.modified() {
                            if modified.elapsed().unwrap_or_default() > Duration::from_secs(2) {
                                let _ = fs::remove_file(&lock_path);
                                continue;
                            }
                        }
                    }
                    if attempt < 24 {
                        std::thread::sleep(Duration::from_millis(8));
                    }
                }
            }
        }
        None
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl HistoryStore {
    pub fn default_path() -> PathBuf {
        default_history_path()
    }

    pub fn load_from(path: PathBuf) -> Self {
        if let Ok(text) = fs::read_to_string(&path) {
            if let Some(mut store) = parse_history_json(&text, path.clone()) {
                if !store.entries.is_empty() && store.cursor >= store.entries.len() {
                    store.cursor = store.entries.len() - 1;
                }
                return store;
            }
        }
        Self {
            path,
            entries: Vec::new(),
            cursor: 0,
            last_push_unix_ms: 0,
            suppress_until_unix_ms: 0,
        }
    }

    /// Records a focus visit at `now_ms`.
    /// Returns `true` if the store changed and should be saved.
    pub fn record(&mut self, entry: HistoryEntry, max_entries: usize, now_ms: u64) -> bool {
        let cap = max_entries.max(2);

        if now_ms <= self.suppress_until_unix_ms {
            return false;
        }

        if self.entries.is_empty() {
            self.entries.push(entry);
            self.cursor = 0;
            self.last_push_unix_ms = now_ms;
            return true;
        }

        if self.cursor >= self.entries.len() {
            self.cursor = self.entries.len() - 1;
        }

        if self.entries[self.cursor].same_location(&entry) {
            return false;
        }

        // Coalesce burst of workspace -> tab -> pane events for the same tab during a single switch.
        if self.cursor + 1 == self.entries.len()
            && now_ms.saturating_sub(self.last_push_unix_ms) <= BURST_COALESCE_MS
            && self.entries[self.cursor].workspace_id == entry.workspace_id
            && self.entries[self.cursor].tab_id == entry.tab_id
        {
            self.entries[self.cursor] = entry;
            self.last_push_unix_ms = now_ms;
            return true;
        }

        // Standard browser / jump-list semantics: visiting a new place trims any forward tail.
        self.entries.truncate(self.cursor + 1);
        self.entries.push(entry);
        if self.entries.len() > cap {
            let overflow = self.entries.len() - cap;
            self.entries.drain(0..overflow);
        }
        self.cursor = self.entries.len() - 1;
        self.last_push_unix_ms = now_ms;
        true
    }

    /// Prunes entries whose `(workspace_id, tab_id)` no longer exist in `snapshot`,
    /// clears stale `pane_id`s whose pane closed (keeping the tab entry alive),
    /// refreshes labels, and preserves `cursor`.
    pub fn sync_with_snapshot(&mut self, snapshot: &SessionSnapshot) -> bool {
        let ws_labels: HashMap<&str, &str> = snapshot
            .workspaces
            .iter()
            .map(|w| (w.workspace_id.as_str(), w.label.as_str()))
            .collect();
        let tab_labels: HashMap<(&str, &str), &str> = snapshot
            .tabs
            .iter()
            .map(|t| ((t.workspace_id.as_str(), t.tab_id.as_str()), t.label.as_str()))
            .collect();
        let live_panes: HashSet<&str> = snapshot.panes.iter().map(|p| p.pane_id.as_str()).collect();

        let mut new_entries: Vec<HistoryEntry> = Vec::with_capacity(self.entries.len());
        let mut new_cursor: Option<usize> = None;
        let mut changed = false;

        for (idx, mut e) in self.entries.iter().cloned().enumerate() {
            let Some(&tlabel) = tab_labels.get(&(e.workspace_id.as_str(), e.tab_id.as_str())) else {
                changed = true;
                continue;
            };
            if let Some(&wlabel) = ws_labels.get(e.workspace_id.as_str()) {
                if e.workspace_label != wlabel {
                    e.workspace_label = wlabel.to_string();
                    changed = true;
                }
            }
            if e.tab_label != tlabel {
                e.tab_label = tlabel.to_string();
                changed = true;
            }
            if let Some(ref pid) = e.pane_id {
                if !live_panes.contains(pid.as_str()) {
                    e.pane_id = None;
                    changed = true;
                }
            }

            // Collapse adjacent duplicates that may arise after pruning an entry between them.
            if let Some(last) = new_entries.last() {
                if last.same_location(&e) {
                    if idx <= self.cursor {
                        new_cursor = Some(new_entries.len() - 1);
                    }
                    changed = true;
                    continue;
                }
            }

            if idx <= self.cursor {
                new_cursor = Some(new_entries.len());
            }
            new_entries.push(e);
        }

        let resolved_cursor = match new_cursor {
            Some(c) => c,
            None => 0,
        };
        if resolved_cursor != self.cursor || new_entries.len() != self.entries.len() {
            changed = true;
        }
        self.entries = new_entries;
        self.cursor = if self.entries.is_empty() {
            0
        } else {
            resolved_cursor.min(self.entries.len() - 1)
        };
        changed
    }

    /// Ensures the current live focus is at the tip if the user moved without an event recorded yet.
    pub fn ensure_current(&mut self, current: &HistoryEntry, max_entries: usize, now_ms: u64) {
        if self.entries.is_empty() {
            self.entries.push(current.clone());
            self.cursor = 0;
            self.last_push_unix_ms = now_ms;
            return;
        }
        if !self.entries[self.cursor].same_location(current) {
            // Only append if we are at the tail (avoid wiping forward history when already mid-stack).
            if self.cursor + 1 == self.entries.len() {
                let prev_suppress = self.suppress_until_unix_ms;
                self.suppress_until_unix_ms = 0;
                self.record(current.clone(), max_entries, now_ms);
                self.suppress_until_unix_ms = prev_suppress;
            }
        }
    }

    /// Moves one step back in the jump stack and returns the destination entry.
    pub fn step_back(
        &mut self,
        current: Option<&HistoryEntry>,
        now_ms: u64,
    ) -> Option<HistoryEntry> {
        if self.entries.len() < 2 || self.cursor == 0 {
            return None;
        }
        let mut next = self.cursor;
        while next > 0 {
            next -= 1;
            let cand = &self.entries[next];
            if current.is_some_and(|c| c.same_location(cand)) {
                continue;
            }
            self.cursor = next;
            self.suppress_until_unix_ms = now_ms.saturating_add(SELF_JUMP_SUPPRESS_MS);
            return Some(cand.clone());
        }
        None
    }

    /// Moves one step forward in the jump stack and returns the destination entry.
    pub fn step_forward(
        &mut self,
        current: Option<&HistoryEntry>,
        now_ms: u64,
    ) -> Option<HistoryEntry> {
        if self.entries.len() < 2 || self.cursor + 1 >= self.entries.len() {
            return None;
        }
        let mut next = self.cursor;
        while next + 1 < self.entries.len() {
            next += 1;
            let cand = &self.entries[next];
            if current.is_some_and(|c| c.same_location(cand)) {
                continue;
            }
            self.cursor = next;
            self.suppress_until_unix_ms = now_ms.saturating_add(SELF_JUMP_SUPPRESS_MS);
            return Some(cand.clone());
        }
        None
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.cursor = 0;
        self.last_push_unix_ms = 0;
        self.suppress_until_unix_ms = 0;
    }

    pub fn save(&self) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                format!("failed creating history dir {}: {}", parent.display(), e)
            })?;
        }

        let arr: Vec<JsonValue> = self
            .entries
            .iter()
            .map(|e| {
                let mut fields = vec![
                    ("workspace_id", JsonValue::String(e.workspace_id.clone())),
                    ("tab_id", JsonValue::String(e.tab_id.clone())),
                    (
                        "workspace_label",
                        JsonValue::String(e.workspace_label.clone()),
                    ),
                    ("tab_label", JsonValue::String(e.tab_label.clone())),
                ];
                if let Some(ref pid) = e.pane_id {
                    fields.push(("pane_id", JsonValue::String(pid.clone())));
                }
                JsonValue::obj(fields)
            })
            .collect();

        let payload = JsonValue::obj(vec![
            ("version", JsonValue::Int(1)),
            ("cursor", JsonValue::Int(self.cursor as i64)),
            ("last_push_unix_ms", JsonValue::Int(self.last_push_unix_ms as i64)),
            (
                "suppress_until_unix_ms",
                JsonValue::Int(self.suppress_until_unix_ms as i64),
            ),
            ("entries", JsonValue::Array(arr)),
        ])
        .to_json_string();

        let tmp = tmp_path(&self.path);
        fs::write(&tmp, format!("{}\n", payload))
            .map_err(|e| format!("failed writing {}: {}", tmp.display(), e))?;
        fs::rename(&tmp, &self.path).map_err(|e| {
            format!(
                "failed renaming history file {}: {}",
                self.path.display(),
                e
            )
        })
    }
}

pub fn entry_from_snapshot(snapshot: &SessionSnapshot) -> Option<HistoryEntry> {
    let ws = snapshot
        .focused_workspace_id
        .as_deref()
        .and_then(|id| snapshot.workspaces.iter().find(|w| w.workspace_id == id))
        .or_else(|| snapshot.workspaces.iter().find(|w| w.focused))?;

    let tab = snapshot
        .focused_tab_id
        .as_deref()
        .and_then(|id| snapshot.tabs.iter().find(|t| t.tab_id == id))
        .or_else(|| snapshot.tabs.iter().find(|t| t.focused))?;

    let pane_id = snapshot
        .focused_pane_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .or_else(|| {
            snapshot
                .panes
                .iter()
                .find(|p| p.focused && p.tab_id == tab.tab_id)
                .map(|p| p.pane_id.clone())
        });

    Some(HistoryEntry {
        workspace_id: ws.workspace_id.clone(),
        tab_id: tab.tab_id.clone(),
        pane_id,
        workspace_label: ws.label.clone(),
        tab_label: tab.label.clone(),
    })
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "history.json".to_string());
    name.push_str(&format!(".tmp.{}", std::process::id()));
    path.with_file_name(name)
}

fn session_filename() -> String {
    if let Ok(sock) = env::var("HERDR_SOCKET_PATH") {
        if !sock.is_empty() {
            // Stable FNV-1a 64-bit hash so named Herdr sessions keep isolated jump stacks.
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for b in sock.as_bytes() {
                h ^= *b as u64;
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            return format!("history-{:016x}.json", h);
        }
    }
    "history.json".to_string()
}

fn default_history_path() -> PathBuf {
    let fname = session_filename();
    if let Ok(dir) = env::var("HERDR_PLUGIN_STATE_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir).join(fname);
        }
    }
    if let Ok(cfg_dir) = env::var("HERDR_PLUGIN_CONFIG_DIR") {
        if !cfg_dir.is_empty() {
            return PathBuf::from(cfg_dir).join(fname);
        }
    }
    if let Ok(appdata) = env::var("APPDATA") {
        if !appdata.is_empty() {
            return PathBuf::from(appdata)
                .join("herdr")
                .join("plugins")
                .join("state")
                .join("herdr-jumpr")
                .join(fname);
        }
    }
    if let Ok(xdg_state) = env::var("XDG_STATE_HOME") {
        if !xdg_state.is_empty() {
            return PathBuf::from(xdg_state)
                .join("herdr")
                .join("plugins")
                .join("herdr-jumpr")
                .join(fname);
        }
    }
    if let Ok(home) = env::var("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home)
                .join(".local")
                .join("state")
                .join("herdr")
                .join("plugins")
                .join("herdr-jumpr")
                .join(fname);
        }
    }
    env::temp_dir().join(format!("herdr-jumpr-{}", fname))
}

fn parse_history_json(text: &str, path: PathBuf) -> Option<HistoryStore> {
    let parsed = json::parse(text.trim()).ok()?;
    let arr = parsed.get_array("entries")?;
    let mut entries = Vec::new();
    for item in arr {
        let workspace_id = item.get_str("workspace_id")?.to_string();
        let tab_id = item.get_str("tab_id")?.to_string();
        if workspace_id.is_empty() || tab_id.is_empty() {
            continue;
        }
        entries.push(HistoryEntry {
            workspace_id,
            tab_id,
            pane_id: item
                .get_str("pane_id")
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            workspace_label: item
                .get_str("workspace_label")
                .unwrap_or("")
                .to_string(),
            tab_label: item.get_str("tab_label").unwrap_or("").to_string(),
        });
    }
    Some(HistoryStore {
        path,
        entries,
        cursor: parsed.get_u64("cursor").unwrap_or(0) as usize,
        last_push_unix_ms: parsed.get_u64("last_push_unix_ms").unwrap_or(0),
        suppress_until_unix_ms: parsed.get_u64("suppress_until_unix_ms").unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(ws: &str, tab: &str, pane: Option<&str>) -> HistoryEntry {
        HistoryEntry {
            workspace_id: ws.into(),
            tab_id: tab.into(),
            pane_id: pane.map(str::to_string),
            workspace_label: ws.into(),
            tab_label: tab.into(),
        }
    }

    #[test]
    fn back_forward_and_branch_truncation() {
        let path = env::temp_dir().join(format!("herdr-jumpr-hist-test-{}.json", std::process::id()));
        let _ = fs::remove_file(&path);

        let mut store = HistoryStore::load_from(path.clone());
        let a = mk("w1", "t1", Some("p1"));
        let b = mk("w2", "t2", Some("p2"));
        let c = mk("w3", "t3", Some("p3"));
        let d = mk("w4", "t4", Some("p4"));

        assert!(store.record(a.clone(), 50, 1_000));
        assert!(store.record(b.clone(), 50, 2_000));
        assert!(store.record(c.clone(), 50, 3_000));
        assert_eq!(store.cursor, 2);

        // Step back twice: C -> B -> A
        assert_eq!(store.step_back(Some(&c), 4_000), Some(b.clone()));
        assert_eq!(store.cursor, 1);
        // Self-jump focus event within suppression window must NOT corrupt forward stack!
        assert!(!store.record(b.clone(), 50, 4_100));
        assert!(!store.record(mk("w2", "t_transient", None), 50, 4_120));
        assert_eq!(store.entries.len(), 3);

        assert_eq!(store.step_back(Some(&b), 4_200), Some(a.clone()));
        assert_eq!(store.cursor, 0);
        assert_eq!(store.step_back(Some(&a), 4_300), None);

        // Step forward: A -> B
        assert_eq!(store.step_forward(Some(&a), 4_400), Some(b.clone()));
        assert_eq!(store.cursor, 1);

        // Visit D after suppression window -> trims C, stack becomes [A, B, D]
        assert!(store.record(d.clone(), 50, 6_000));
        assert_eq!(store.entries, vec![a, b, d]);
        assert_eq!(store.cursor, 2);

        // Save and reload roundtrip
        store.save().expect("save history");
        let reloaded = HistoryStore::load_from(path.clone());
        assert_eq!(reloaded.entries, store.entries);
        assert_eq!(reloaded.cursor, 2);

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn coalesces_burst_workspace_to_pane_events() {
        let mut store = HistoryStore::load_from(PathBuf::from("/nonexistent"));
        let a = mk("w1", "t1", Some("p1"));
        let b_ws = mk("w2", "t2", None);
        let b_pane = mk("w2", "t2", Some("p9"));

        assert!(store.record(a.clone(), 50, 1_000));
        assert!(store.record(b_ws, 50, 2_000));
        assert!(store.record(b_pane.clone(), 50, 2_040));

        assert_eq!(store.entries, vec![a, b_pane]);
        assert_eq!(store.cursor, 1);
    }
}
