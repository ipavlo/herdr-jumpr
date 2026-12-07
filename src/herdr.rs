use std::collections::BTreeMap;
use std::env;
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::config::PopupDim;
use crate::json::{self, JsonValue};

static REQ_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentStatus {
    Idle,
    Working,
    Blocked,
    Done,
    Unknown,
}

impl AgentStatus {
    pub fn from_str(s: &str) -> Self {
        match s {
            "idle" => Self::Idle,
            "working" => Self::Working,
            "blocked" => Self::Blocked,
            "done" => Self::Done,
            _ => Self::Unknown,
        }
    }

    pub fn icon(&self) -> &'static str {
        match self {
            Self::Working => "●",
            Self::Blocked => "◆",
            Self::Done => "✓",
            Self::Idle => "○",
            Self::Unknown => "·",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Idle => "idle",
            Self::Unknown => "unknown",
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct WorkspaceWorktreeInfo {
    pub repo_name: String,
    pub checkout_path: String,
    pub is_linked_worktree: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct WorkspaceInfo {
    pub workspace_id: String,
    pub number: u64,
    pub label: String,
    pub focused: bool,
    pub pane_count: u64,
    pub tab_count: u64,
    pub active_tab_id: String,
    pub agent_status: AgentStatus,
    pub tokens: BTreeMap<String, String>,
    pub worktree: Option<WorkspaceWorktreeInfo>,
}

#[derive(Debug, Clone)]
pub struct TabInfo {
    pub tab_id: String,
    pub workspace_id: String,
    pub number: u64,
    pub label: String,
    pub focused: bool,
    pub pane_count: u64,
    pub agent_status: AgentStatus,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct PaneInfo {
    pub pane_id: String,
    pub terminal_id: String,
    pub workspace_id: String,
    pub tab_id: String,
    pub focused: bool,
    pub agent_status: AgentStatus,
    pub label: Option<String>,
    pub title: Option<String>,
    pub terminal_title: Option<String>,
    pub terminal_title_stripped: Option<String>,
    pub agent: Option<String>,
    pub display_agent: Option<String>,
    pub cwd: Option<String>,
    pub foreground_cwd: Option<String>,
    pub tokens: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy)]
pub struct PaneLayoutRect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct PaneLayoutPane {
    pub pane_id: String,
    pub focused: bool,
    pub rect: PaneLayoutRect,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct PaneLayoutSnapshot {
    pub workspace_id: String,
    pub tab_id: String,
    pub zoomed: bool,
    pub area: PaneLayoutRect,
    pub focused_pane_id: String,
    pub panes: Vec<PaneLayoutPane>,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct AgentInfo {
    pub terminal_id: String,
    pub pane_id: String,
    pub workspace_id: String,
    pub tab_id: String,
    pub focused: bool,
    pub agent_status: AgentStatus,
    pub agent: Option<String>,
    pub display_agent: Option<String>,
    pub name: Option<String>,
    pub title: Option<String>,
    pub terminal_title_stripped: Option<String>,
    pub cwd: Option<String>,
    pub foreground_cwd: Option<String>,
    pub tokens: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct RemoteMachineInfo {
    pub id: String,
    pub label: String,
    pub host: Option<String>,
    pub connected: bool,
    pub status: String,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct SessionSnapshot {
    pub focused_workspace_id: Option<String>,
    pub focused_tab_id: Option<String>,
    pub focused_pane_id: Option<String>,
    pub workspaces: Vec<WorkspaceInfo>,
    pub tabs: Vec<TabInfo>,
    pub panes: Vec<PaneInfo>,
    pub layouts: Vec<PaneLayoutSnapshot>,
    pub agents: Vec<AgentInfo>,
}

pub struct HerdrClient {
    socket_path: Option<PathBuf>,
    bin_path: String,
}

impl HerdrClient {
    pub fn from_env() -> Self {
        let bin_path = env::var("HERDR_BIN_PATH")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "herdr".to_string());

        let socket_path = resolve_socket_path();
        Self {
            socket_path,
            bin_path,
        }
    }

    #[cfg(test)]
    pub fn with_socket(socket_path: PathBuf) -> Self {
        Self {
            socket_path: Some(socket_path),
            bin_path: "herdr".to_string(),
        }
    }

    pub fn request(&self, method: &str, params: JsonValue) -> Result<JsonValue, String> {
        let sock = self
            .socket_path
            .as_ref()
            .ok_or_else(|| "HERDR_SOCKET_PATH not set and default socket not found".to_string())?;

        let id = format!("hj-{}", REQ_COUNTER.fetch_add(1, Ordering::Relaxed));
        let payload = JsonValue::obj(vec![
            ("id", JsonValue::String(id.clone())),
            ("method", JsonValue::String(method.to_string())),
            ("params", params),
        ]);
        let mut line = payload.to_json_string();
        line.push('\n');

        let response_line = send_ndjson_request(sock, &id, method, &line)?;
        let parsed = json::parse(response_line.trim())
            .map_err(|e| format!("invalid JSON from Herdr socket: {}", e))?;
        if let Some(err) = parsed.get("error") {
            let code = err.get_str("code").unwrap_or("unknown");
            let msg = err.get_str("message").unwrap_or("request failed");
            return Err(format!("Herdr API error [{}]: {}", code, msg));
        }
        if let Some(result) = parsed.get("result") {
            return Ok(result.clone());
        }
        Ok(parsed)
    }

    pub fn session_snapshot(&self) -> Result<SessionSnapshot, String> {
        let res = match self.request("session.snapshot", JsonValue::obj(vec![])) {
            Ok(v) => v,
            Err(sock_err) => {
                // Fallback to CLI `herdr api snapshot`
                let out = Command::new(&self.bin_path)
                    .args(["api", "snapshot"])
                    .output()
                    .map_err(|e| {
                        format!(
                            "socket failed ({}) and CLI '{}' failed: {}",
                            sock_err, self.bin_path, e
                        )
                    })?;
                if !out.status.success() {
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    return Err(format!(
                        "socket failed ({}) and `herdr api snapshot` failed: {}",
                        sock_err,
                        stderr.trim()
                    ));
                }
                let text = String::from_utf8_lossy(&out.stdout);
                json::parse(text.trim())
                    .map_err(|e| format!("failed parsing `herdr api snapshot`: {}", e))?
            }
        };

        let snap_val = res.get("snapshot").unwrap_or(&res);
        parse_session_snapshot(snap_val)
    }

    pub fn focus_workspace(&self, workspace_id: &str) -> Result<(), String> {
        self.request(
            "workspace.focus",
            JsonValue::obj(vec![(
                "workspace_id",
                JsonValue::String(workspace_id.to_string()),
            )]),
        )
        .map(|_| ())
    }

    pub fn focus_tab(&self, tab_id: &str) -> Result<(), String> {
        self.request(
            "tab.focus",
            JsonValue::obj(vec![("tab_id", JsonValue::String(tab_id.to_string()))]),
        )
        .map(|_| ())
    }

    pub fn focus_workspace_tab(&self, workspace_id: &str, tab_id: &str) -> Result<(), String> {
        let _ = self.focus_workspace(workspace_id);
        self.focus_tab(tab_id)
    }

    pub fn focus_location(
        &self,
        workspace_id: &str,
        tab_id: &str,
        pane_id: Option<&str>,
    ) -> Result<(), String> {
        let _ = self.focus_workspace(workspace_id);
        let tab_res = self.focus_tab(tab_id);
        if let Some(pid) = pane_id {
            if self.focus_pane(pid).is_ok() {
                return Ok(());
            }
        }
        tab_res
    }

    pub fn show_toast(&self, title: &str, body: Option<&str>) -> Result<(), String> {
        let mut fields = vec![
            ("title", JsonValue::String(title.to_string())),
            ("sound", JsonValue::String("none".to_string())),
        ];
        if let Some(b) = body {
            fields.push(("body", JsonValue::String(b.to_string())));
        }
        self.request("notification.show", JsonValue::obj(fields))
            .map(|_| ())
    }

    pub fn focus_pane(&self, pane_id: &str) -> Result<(), String> {
        self.request(
            "pane.focus",
            JsonValue::obj(vec![("pane_id", JsonValue::String(pane_id.to_string()))]),
        )
        .map(|_| ())
    }

    pub fn focus_agent(&self, pane_id: &str) -> Result<(), String> {
        match self.request(
            "agent.focus",
            JsonValue::obj(vec![("target", JsonValue::String(pane_id.to_string()))]),
        ) {
            Ok(_) => Ok(()),
            Err(_) => self.focus_pane(pane_id),
        }
    }

    pub fn focus_remote_machine(&self, machine_id: &str) -> Result<(), String> {
        // Newer/preview Herdr builds support `herdr machine focus` or `reconnect`.
        let status = Command::new(&self.bin_path)
            .args(["machine", "focus", machine_id])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if matches!(status, Ok(s) if s.success()) {
            return Ok(());
        }
        let status = Command::new(&self.bin_path)
            .args(["machine", "reconnect", machine_id])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| format!("failed invoking `herdr machine`: {}", e))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("could not focus remote machine '{}'", machine_id))
        }
    }

    pub fn report_workspace_metadata(
        &self,
        workspace_id: &str,
        source: &str,
        token_key: &str,
        token_val: Option<&str>,
        ttl_ms: Option<u64>,
    ) -> Result<(), String> {
        let mut tokens = BTreeMap::new();
        tokens.insert(
            token_key.to_string(),
            match token_val {
                Some(v) => JsonValue::String(v.to_string()),
                None => JsonValue::Null,
            },
        );
        let mut fields = vec![
            ("workspace_id", JsonValue::String(workspace_id.to_string())),
            ("source", JsonValue::String(source.to_string())),
            ("tokens", JsonValue::Object(tokens)),
        ];
        if let Some(ttl) = ttl_ms {
            fields.push(("ttl_ms", JsonValue::Int(ttl as i64)));
        }
        self.request("workspace.report_metadata", JsonValue::obj(fields))
            .map(|_| ())
    }

    pub fn report_pane_metadata(
        &self,
        pane_id: &str,
        source: &str,
        token_key: &str,
        token_val: Option<&str>,
        ttl_ms: Option<u64>,
    ) -> Result<(), String> {
        let mut tokens = BTreeMap::new();
        tokens.insert(
            token_key.to_string(),
            match token_val {
                Some(v) => JsonValue::String(v.to_string()),
                None => JsonValue::Null,
            },
        );
        let mut fields = vec![
            ("pane_id", JsonValue::String(pane_id.to_string())),
            ("source", JsonValue::String(source.to_string())),
            ("tokens", JsonValue::Object(tokens)),
        ];
        if let Some(ttl) = ttl_ms {
            fields.push(("ttl_ms", JsonValue::Int(ttl as i64)));
        }
        self.request("pane.report_metadata", JsonValue::obj(fields))
            .map(|_| ())
    }

    pub fn open_jump_popup(
        &self,
        plugin_id: &str,
        entrypoint: &str,
        width: &PopupDim,
        height: &PopupDim,
        cwd: Option<&str>,
        extra_env: BTreeMap<String, String>,
    ) -> Result<(), String> {
        let mut env_map = BTreeMap::new();
        for (k, v) in extra_env {
            env_map.insert(k, JsonValue::String(v));
        }
        let mut fields = vec![
            ("plugin_id", JsonValue::String(plugin_id.to_string())),
            ("entrypoint", JsonValue::String(entrypoint.to_string())),
            ("placement", JsonValue::String("popup".to_string())),
            ("focus", JsonValue::Bool(true)),
            ("width", width.to_json()),
            ("height", height.to_json()),
            ("env", JsonValue::Object(env_map)),
        ];
        if let Some(dir) = cwd {
            fields.push(("cwd", JsonValue::String(dir.to_string())));
        }
        self.request("plugin.pane.open", JsonValue::obj(fields))
            .map(|_| ())
    }

    /// Best-effort, time-bounded probe for `herdr machine status --json` (present in newer/preview Herdr builds).
    /// Returns an empty list quickly on Herdr 0.7.x where `herdr machine` is not implemented.
    pub fn probe_remote_machines(&self, timeout_ms: u64) -> Vec<RemoteMachineInfo> {
        if timeout_ms == 0 {
            return Vec::new();
        }
        let Ok(mut child) = Command::new(&self.bin_path)
            .args(["machine", "status", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return Vec::new();
        };

        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        return Vec::new();
                    }
                    let Ok(out) = child.wait_with_output() else {
                        return Vec::new();
                    };
                    let text = String::from_utf8_lossy(&out.stdout);
                    return parse_remote_machines(text.trim());
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Vec::new();
                    }
                    std::thread::sleep(Duration::from_millis(8));
                }
                Err(_) => {
                    let _ = child.kill();
                    return Vec::new();
                }
            }
        }
    }
}

#[cfg(unix)]
fn send_ndjson_request(
    sock: &std::path::Path,
    expected_id: &str,
    method: &str,
    line: &str,
) -> Result<String, String> {
    let mut stream = UnixStream::connect(sock)
        .map_err(|e| format!("failed to connect to Herdr socket {}: {}", sock.display(), e))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));

    stream
        .write_all(line.as_bytes())
        .map_err(|e| format!("failed writing request '{}': {}", method, e))?;
    stream
        .flush()
        .map_err(|e| format!("failed flushing request '{}': {}", method, e))?;

    read_matching_response(BufReader::new(stream), expected_id, method)
}

#[cfg(windows)]
fn send_ndjson_request(
    pipe: &std::path::Path,
    expected_id: &str,
    method: &str,
    line: &str,
) -> Result<String, String> {
    use std::fs::OpenOptions;

    const ERROR_PIPE_BUSY: i32 = 231;
    let mut file = None;
    let mut last_err = None;
    for _ in 0..12 {
        match OpenOptions::new().read(true).write(true).open(pipe) {
            Ok(f) => {
                file = Some(f);
                break;
            }
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                last_err = Some(e);
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                last_err = Some(e);
                break;
            }
        }
    }
    let mut stream = file.ok_or_else(|| {
        format!(
            "failed to connect to Herdr named pipe {}: {}",
            pipe.display(),
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "pipe busy".to_string())
        )
    })?;

    stream
        .write_all(line.as_bytes())
        .map_err(|e| format!("failed writing request '{}': {}", method, e))?;
    stream
        .flush()
        .map_err(|e| format!("failed flushing request '{}': {}", method, e))?;

    read_matching_response(BufReader::new(stream), expected_id, method)
}

fn read_matching_response<R: BufRead>(
    mut reader: R,
    expected_id: &str,
    method: &str,
) -> Result<String, String> {
    let mut resp_line = String::new();
    loop {
        resp_line.clear();
        let n = reader
            .read_line(&mut resp_line)
            .map_err(|e| format!("failed reading response for '{}': {}", method, e))?;
        if n == 0 {
            return Err(format!("EOF from Herdr socket on '{}'", method));
        }
        let trimmed = resp_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(parsed) = json::parse(trimmed) {
            if let Some(resp_id) = parsed.get_str("id") {
                if resp_id != expected_id {
                    continue;
                }
            }
        }
        return Ok(resp_line);
    }
}

fn resolve_socket_path() -> Option<PathBuf> {
    if let Ok(p) = env::var("HERDR_SOCKET_PATH") {
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    #[cfg(unix)]
    {
        if let Ok(cfg) = env::var("HERDR_CONFIG_PATH") {
            if !cfg.is_empty() {
                let p = PathBuf::from(cfg);
                if let Some(dir) = p.parent() {
                    let candidate = dir.join("herdr.sock");
                    if candidate.exists() {
                        return Some(candidate);
                    }
                }
            }
        }
        if let Ok(home) = env::var("HOME") {
            let candidate = PathBuf::from(home)
                .join(".config")
                .join("herdr")
                .join("herdr.sock");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

fn parse_tokens(val: Option<&JsonValue>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    if let Some(obj) = val.and_then(|v| v.as_object()) {
        for (k, v) in obj {
            if let Some(s) = v.as_str() {
                map.insert(k.clone(), s.to_string());
            }
        }
    }
    map
}

fn parse_rect(val: &JsonValue) -> PaneLayoutRect {
    PaneLayoutRect {
        x: val.get_u64("x").unwrap_or(0) as u16,
        y: val.get_u64("y").unwrap_or(0) as u16,
        width: val.get_u64("width").unwrap_or(0) as u16,
        height: val.get_u64("height").unwrap_or(0) as u16,
    }
}

pub fn parse_session_snapshot(val: &JsonValue) -> Result<SessionSnapshot, String> {
    let focused_workspace_id = val.get_str("focused_workspace_id").map(str::to_string);
    let focused_tab_id = val.get_str("focused_tab_id").map(str::to_string);
    let focused_pane_id = val.get_str("focused_pane_id").map(str::to_string);

    let mut workspaces = Vec::new();
    if let Some(arr) = val.get_array("workspaces") {
        for ws in arr {
            let worktree = ws.get("worktree").and_then(|wt| {
                wt.as_object()?;
                Some(WorkspaceWorktreeInfo {
                    repo_name: wt.get_str("repo_name").unwrap_or("").to_string(),
                    checkout_path: wt.get_str("checkout_path").unwrap_or("").to_string(),
                    is_linked_worktree: wt.get_bool("is_linked_worktree").unwrap_or(false),
                })
            });
            workspaces.push(WorkspaceInfo {
                workspace_id: ws.get_str("workspace_id").unwrap_or("").to_string(),
                number: ws.get_u64("number").unwrap_or(0),
                label: ws.get_str("label").unwrap_or("").to_string(),
                focused: ws.get_bool("focused").unwrap_or(false),
                pane_count: ws.get_u64("pane_count").unwrap_or(0),
                tab_count: ws.get_u64("tab_count").unwrap_or(0),
                active_tab_id: ws.get_str("active_tab_id").unwrap_or("").to_string(),
                agent_status: AgentStatus::from_str(ws.get_str("agent_status").unwrap_or("unknown")),
                tokens: parse_tokens(ws.get("tokens")),
                worktree,
            });
        }
    }

    let mut tabs = Vec::new();
    if let Some(arr) = val.get_array("tabs") {
        for t in arr {
            tabs.push(TabInfo {
                tab_id: t.get_str("tab_id").unwrap_or("").to_string(),
                workspace_id: t.get_str("workspace_id").unwrap_or("").to_string(),
                number: t.get_u64("number").unwrap_or(0),
                label: t.get_str("label").unwrap_or("").to_string(),
                focused: t.get_bool("focused").unwrap_or(false),
                pane_count: t.get_u64("pane_count").unwrap_or(0),
                agent_status: AgentStatus::from_str(t.get_str("agent_status").unwrap_or("unknown")),
            });
        }
    }

    let mut panes = Vec::new();
    if let Some(arr) = val.get_array("panes") {
        for p in arr {
            panes.push(PaneInfo {
                pane_id: p.get_str("pane_id").unwrap_or("").to_string(),
                terminal_id: p.get_str("terminal_id").unwrap_or("").to_string(),
                workspace_id: p.get_str("workspace_id").unwrap_or("").to_string(),
                tab_id: p.get_str("tab_id").unwrap_or("").to_string(),
                focused: p.get_bool("focused").unwrap_or(false),
                agent_status: AgentStatus::from_str(p.get_str("agent_status").unwrap_or("unknown")),
                label: p.get_str("label").map(str::to_string),
                title: p.get_str("title").map(str::to_string),
                terminal_title: p.get_str("terminal_title").map(str::to_string),
                terminal_title_stripped: p.get_str("terminal_title_stripped").map(str::to_string),
                agent: p.get_str("agent").map(str::to_string),
                display_agent: p.get_str("display_agent").map(str::to_string),
                cwd: p.get_str("cwd").map(str::to_string),
                foreground_cwd: p.get_str("foreground_cwd").map(str::to_string),
                tokens: parse_tokens(p.get("tokens")),
            });
        }
    }

    let mut layouts = Vec::new();
    if let Some(arr) = val.get_array("layouts") {
        for l in arr {
            let area = l
                .get("area")
                .map(parse_rect)
                .unwrap_or(PaneLayoutRect {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                });
            let mut lpanes = Vec::new();
            if let Some(parr) = l.get_array("panes") {
                for lp in parr {
                    let rect = lp
                        .get("rect")
                        .map(parse_rect)
                        .unwrap_or(PaneLayoutRect {
                            x: 0,
                            y: 0,
                            width: 0,
                            height: 0,
                        });
                    lpanes.push(PaneLayoutPane {
                        pane_id: lp.get_str("pane_id").unwrap_or("").to_string(),
                        focused: lp.get_bool("focused").unwrap_or(false),
                        rect,
                    });
                }
            }
            layouts.push(PaneLayoutSnapshot {
                workspace_id: l.get_str("workspace_id").unwrap_or("").to_string(),
                tab_id: l.get_str("tab_id").unwrap_or("").to_string(),
                zoomed: l.get_bool("zoomed").unwrap_or(false),
                area,
                focused_pane_id: l.get_str("focused_pane_id").unwrap_or("").to_string(),
                panes: lpanes,
            });
        }
    }

    let mut agents = Vec::new();
    if let Some(arr) = val.get_array("agents") {
        for a in arr {
            agents.push(AgentInfo {
                terminal_id: a.get_str("terminal_id").unwrap_or("").to_string(),
                pane_id: a.get_str("pane_id").unwrap_or("").to_string(),
                workspace_id: a.get_str("workspace_id").unwrap_or("").to_string(),
                tab_id: a.get_str("tab_id").unwrap_or("").to_string(),
                focused: a.get_bool("focused").unwrap_or(false),
                agent_status: AgentStatus::from_str(a.get_str("agent_status").unwrap_or("unknown")),
                agent: a.get_str("agent").map(str::to_string),
                display_agent: a.get_str("display_agent").map(str::to_string),
                name: a.get_str("name").map(str::to_string),
                title: a.get_str("title").map(str::to_string),
                terminal_title_stripped: a.get_str("terminal_title_stripped").map(str::to_string),
                cwd: a.get_str("cwd").map(str::to_string),
                foreground_cwd: a.get_str("foreground_cwd").map(str::to_string),
                tokens: parse_tokens(a.get("tokens")),
            });
        }
    }

    Ok(SessionSnapshot {
        focused_workspace_id,
        focused_tab_id,
        focused_pane_id,
        workspaces,
        tabs,
        panes,
        layouts,
        agents,
    })
}

pub fn parse_remote_machines(raw: &str) -> Vec<RemoteMachineInfo> {
    let Ok(val) = json::parse(raw) else {
        return Vec::new();
    };
    let list = if let Some(arr) = val.as_array() {
        arr
    } else if let Some(arr) = val.get_array("machines") {
        arr
    } else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for item in list {
        let id = item
            .get_str("id")
            .or_else(|| item.get_str("machine_id"))
            .or_else(|| item.get_str("label"))
            .unwrap_or("")
            .to_string();
        if id.is_empty() {
            continue;
        }
        let label = item
            .get_str("label")
            .or_else(|| item.get_str("name"))
            .unwrap_or(&id)
            .to_string();
        let host = item
            .get_str("host")
            .or_else(|| item.get_str("target"))
            .map(str::to_string);
        let status = item
            .get_str("status")
            .or_else(|| item.get_str("state"))
            .unwrap_or("unknown")
            .to_string();
        let connected = item
            .get_bool("connected")
            .unwrap_or_else(|| status.eq_ignore_ascii_case("connected") || status == "online");
        out.push(RemoteMachineInfo {
            id,
            label,
            host,
            connected,
            status,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::badges::SidebarBadges;
    use crate::config::Config;
    use crate::targets::{execute_jump, JumpModel, Scope};
    #[cfg(unix)]
    #[test]
    fn socket_roundtrip_snapshot_badges_and_focus() {
        use std::os::unix::net::UnixListener;
        use std::sync::{Arc, Mutex};
        use std::thread;
        let sock_path = env::temp_dir().join(format!(
            "herdr-jumpr-test-{}-{}.sock",
            std::process::id(),
            REQ_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).expect("bind unix socket");
        let received: Arc<Mutex<Vec<(String, JsonValue)>>> = Arc::new(Mutex::new(Vec::new()));
        let rec_clone = Arc::clone(&received);

        let server = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let req = json::parse(line.trim()).unwrap();
                let id = req.get_str("id").unwrap_or("1").to_string();
                let method = req.get_str("method").unwrap_or("").to_string();
                let params = req.get("params").cloned().unwrap_or(JsonValue::Null);
                rec_clone.lock().unwrap().push((method.clone(), params));

                let result = if method == "session.snapshot" {
                    json::parse(
                        r#"{
                          "type": "session_snapshot",
                          "snapshot": {
                            "version": "0.7.5",
                            "protocol": 17,
                            "focused_workspace_id": "ws-1",
                            "focused_tab_id": "tab-1",
                            "focused_pane_id": "pane-1",
                            "workspaces": [
                              {"workspace_id":"ws-1","number":1,"label":"main","focused":true,"pane_count":1,"tab_count":2,"active_tab_id":"tab-1","agent_status":"working","tokens":{}}
                            ],
                            "tabs": [
                              {"tab_id":"tab-1","workspace_id":"ws-1","number":1,"label":"code","focused":true,"pane_count":1,"agent_status":"working"},
                              {"tab_id":"tab-2","workspace_id":"ws-1","number":2,"label":"logs","focused":false,"pane_count":0,"agent_status":"idle"}
                            ],
                            "panes": [
                              {"pane_id":"pane-1","terminal_id":"t1","workspace_id":"ws-1","tab_id":"tab-1","focused":true,"agent_status":"working","label":"claude","revision":1,"tokens":{}}
                            ],
                            "layouts": [
                              {"workspace_id":"ws-1","tab_id":"tab-1","zoomed":false,"area":{"x":0,"y":0,"width":100,"height":40},"focused_pane_id":"pane-1","panes":[{"pane_id":"pane-1","focused":true,"rect":{"x":0,"y":0,"width":100,"height":40}}],"splits":[]}
                            ],
                            "agents": [
                              {"terminal_id":"t1","pane_id":"pane-1","workspace_id":"ws-1","tab_id":"tab-1","focused":true,"agent_status":"working","agent":"claude","revision":1,"tokens":{}}
                            ]
                          }
                        }"#,
                    )
                    .unwrap()
                } else {
                    JsonValue::obj(vec![("type", JsonValue::String("ok".to_string()))])
                };

                let resp = JsonValue::obj(vec![
                    ("id", JsonValue::String(id)),
                    ("result", result),
                ]);
                let mut out = resp.to_json_string();
                out.push('\n');
                let mut writer = stream;
                let _ = writer.write_all(out.as_bytes());
                let _ = writer.flush();

                if method == "done.test" {
                    break;
                }
            }
        });

        let client = HerdrClient::with_socket(sock_path.clone());
        let cfg = Config::default();

        let snap = client.session_snapshot().expect("snapshot");
        let model = JumpModel::build(&snap, &[], &[], &cfg, Scope::All);
        // ws-1 has 2 tabs: aa (ws-1), ab (tab-1), ac (tab-2), b (pane-1), c (agent)
        assert_eq!(model.targets.len(), 5);
        assert_eq!(model.targets[0].hint, "aa");
        assert_eq!(model.targets[1].hint, "ab");
        assert_eq!(model.targets[2].hint, "ac");

        {
            let mut badges = SidebarBadges::new(&client, &cfg);
            badges.sync(&model.targets, "");
            // Drop automatically clears both workspace and agent pane metadata!
        }

        // Execute jump to tab-2 (ac) -> focuses workspace then tab
        execute_jump(&client, &model.targets[2].action).expect("focus workspace tab");

        // Trigger server exit
        let _ = client.request("done.test", JsonValue::obj(vec![]));
        let _ = server.join();
        let _ = std::fs::remove_file(&sock_path);

        let log = received.lock().unwrap();
        let methods: Vec<&str> = log.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(
            methods,
            vec![
                "session.snapshot",
                "workspace.report_metadata", // set [aa]
                "pane.report_metadata",      // set [c]
                "workspace.report_metadata", // clear null
                "pane.report_metadata",      // clear null
                "workspace.focus",           // focus ws-1
                "tab.focus",                 // focus tab-2
                "done.test",
            ]
        );
        // Verify clear sent null for jump token
        let ws_clear = &log[3].1;
        assert_eq!(
            ws_clear.get("tokens").and_then(|t| t.get("jump")),
            Some(&JsonValue::Null)
        );
    }

    #[test]
    fn parses_remote_machine_json_shapes() {
        let arr = r#"[{"id":"m1","label":"gpu-dev","host":"ssh://dev@gpu","status":"connected"}]"#;
        let machines = parse_remote_machines(arr);
        assert_eq!(machines.len(), 1);
        assert_eq!(machines[0].label, "gpu-dev");
        assert!(machines[0].connected);

        let wrapped = r#"{"machines":[{"machine_id":"m2","name":"staging","connected":false,"state":"offline"}]}"#;
        let machines2 = parse_remote_machines(wrapped);
        assert_eq!(machines2.len(), 1);
        assert_eq!(machines2[0].id, "m2");
        assert!(!machines2[0].connected);
    }
}

