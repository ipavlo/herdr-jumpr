mod badges;
mod config;
mod herdr;
mod hints;
mod history;
mod json;
mod marks;
mod targets;
mod tty;
mod ui;

use std::collections::BTreeMap;
use std::env;
use std::process;

use badges::SidebarBadges;
use config::Config;
use herdr::HerdrClient;
use hints::MatchResult;
use history::{FileLock, HistoryStore};
use json::JsonValue;
use marks::{MarkEntry, MarkStore, ToggleOutcome};
use targets::{JumpModel, Scope};
use tty::{KeyEvent, RawTerminal};
use ui::RenderState;

const PLUGIN_ID: &str = "herdr-jumpr";
#[cfg(windows)]
const JUMP_ENTRYPOINT: &str = "jump-win";
#[cfg(not(windows))]
const JUMP_ENTRYPOINT: &str = "jump";

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        None | Some("run") => cmd_run(&args[args.first().map_or(0, |_| 1)..]),
        Some("open") => cmd_open(&args[1..]),
        Some("mark") => cmd_mark(&args[1..]),
        Some("back") => cmd_history_step(false),
        Some("forward") => cmd_history_step(true),
        Some("history") => cmd_history(&args[1..]),
        Some("record-event") => cmd_record_event(),
        Some("list") => cmd_list(&args[1..]),
        Some("--help" | "-h" | "help") => {
            print_help();
            Ok(())
        }
        Some("--version" | "-V") => {
            println!("herdr-jumpr {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(other) => Err(format!("unknown subcommand '{}' (try --help)", other)),
    };

    if let Err(err) = res {
        eprintln!("herdr-jumpr: {}", err);
        process::exit(1);
    }
}

fn print_help() {
    println!(
        "herdr-jumpr {} — Hint-key jumper plugin for Herdr

USAGE:
  herdr-jumpr open [--scope <all|marks|workspaces|remote|tabs|panes|agents>]
      Open the interactive jump popup inside Herdr via the socket API.
      (Used by the `herdr-jumpr.jump` plugin action bound to Ctrl-B f.)

  herdr-jumpr run [--scope <all|marks|workspaces|remote|tabs|panes|agents>] [--no-badges]
      Run the interactive jump TUI directly in the current terminal/popup.

  herdr-jumpr mark [toggle|clear|list]
      Mark/unmark the current (workspace, tab) position, clear all marks, or list marks.
      (Used by the `herdr-jumpr.mark` plugin action bound to Ctrl-B ;.)

  herdr-jumpr back | forward
      Step backward (Ctrl-B ,) or forward (Ctrl-B .) through your focus jump stack.

  herdr-jumpr history [list|clear]
      Inspect or clear the focus jump stack.

  herdr-jumpr record-event
      Record the current focus transition (invoked by Herdr [[events]] hooks).

  herdr-jumpr list [--scope <...>] [--json]
      Print the current jump targets and their assigned hint keys (for scripting/debugging).
",
        env!("CARGO_PKG_VERSION")
    );
}

fn parse_scope_arg(args: &[String]) -> Result<(Scope, bool), String> {
    let mut scope = env::var("HERDR_JUMPR_SCOPE")
        .ok()
        .and_then(|s| Scope::from_str(&s))
        .unwrap_or(Scope::All);
    let mut no_badges = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--scope" | "-s" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "expected value after --scope".to_string())?;
                scope = Scope::from_str(val)
                    .ok_or_else(|| format!("invalid scope '{}'", val))?;
            }
            "--no-badges" => no_badges = true,
            "--json" => {}
            other => return Err(format!("unknown flag '{}'", other)),
        }
        i += 1;
    }
    Ok((scope, no_badges))
}

/// Resolves the plugin root directory from `HERDR_PLUGIN_ROOT` or the running executable path
/// (`<plugin_root>/target/release/herdr-jumpr`).
fn resolve_plugin_root() -> Option<String> {
    if let Ok(root) = env::var("HERDR_PLUGIN_ROOT") {
        if !root.is_empty() {
            return Some(root);
        }
    }
    let exe = env::current_exe().ok()?;
    // <root>/target/release/herdr-jumpr -> <root>
    let root = exe.parent()?.parent()?.parent()?;
    if root.join("herdr-plugin.toml").exists() {
        return Some(root.to_string_lossy().into_owned());
    }
    None
}

/// Invoked by Herdr `[[actions]]` (e.g. `prefix+f`) to open the modal jump popup.
fn cmd_open(args: &[String]) -> Result<(), String> {
    let (scope, no_badges) = parse_scope_arg(args)?;
    let cfg = Config::load();
    let client = HerdrClient::from_env();

    let plugin_root = resolve_plugin_root();
    let mut extra_env = BTreeMap::new();
    extra_env.insert(
        "HERDR_JUMPR_SCOPE".to_string(),
        scope.label().to_ascii_lowercase(),
    );
    if let Some(ref root) = plugin_root {
        extra_env.insert("HERDR_PLUGIN_ROOT".to_string(), root.clone());
    }
    if let Ok(state_dir) = env::var("HERDR_PLUGIN_STATE_DIR") {
        if !state_dir.is_empty() {
            extra_env.insert("HERDR_PLUGIN_STATE_DIR".to_string(), state_dir);
        }
    }
    if let Ok(cfg_dir) = env::var("HERDR_PLUGIN_CONFIG_DIR") {
        if !cfg_dir.is_empty() {
            extra_env.insert("HERDR_PLUGIN_CONFIG_DIR".to_string(), cfg_dir);
        }
    }
    if let Ok(sock) = env::var("HERDR_SOCKET_PATH") {
        if !sock.is_empty() {
            extra_env.insert("HERDR_SOCKET_PATH".to_string(), sock);
        }
    }
    if no_badges {
        extra_env.insert("HERDR_JUMPR_SIDEBAR_BADGES".to_string(), "false".to_string());
    }

    client.open_jump_popup(
        PLUGIN_ID,
        JUMP_ENTRYPOINT,
        &cfg.popup_width,
        &cfg.popup_height,
        plugin_root.as_deref(),
        extra_env,
    )
}

/// Toggle, list, or clear marked `(workspace, tab)` positions.
fn cmd_mark(args: &[String]) -> Result<(), String> {
    let cfg = Config::load();
    let client = HerdrClient::from_env();
    let mut store = MarkStore::load();

    match args.first().map(String::as_str) {
        Some("clear") => {
            store.clear();
            store.save()?;
            if cfg.mark_toast {
                let _ = client.show_toast("Marks cleared", None);
            }
            Ok(())
        }
        Some("list") => {
            for (i, m) in store.entries.iter().enumerate() {
                println!(
                    "{}. {} / {}  ({} / {})",
                    i + 1,
                    m.workspace_label,
                    m.tab_label,
                    m.workspace_id,
                    m.tab_id
                );
            }
            Ok(())
        }
        None | Some("toggle") => {
            let snapshot = client.session_snapshot()?;
            store.sync_with_snapshot(&snapshot);

            let (ws_id, tab_id, ws_label, tab_label) = resolve_current_position(&snapshot)?;
            let display = format!("{} / {}", ws_label, tab_label);
            let outcome = store.toggle(MarkEntry {
                workspace_id: ws_id,
                tab_id,
                workspace_label: ws_label,
                tab_label,
            });
            store.save()?;

            if cfg.mark_toast {
                match outcome {
                    ToggleOutcome::Added => {
                        let _ = client.show_toast("Mark added", Some(&display));
                    }
                    ToggleOutcome::Removed => {
                        let _ = client.show_toast("Mark removed", Some(&display));
                    }
                }
            }
            Ok(())
        }
        Some(other) => Err(format!(
            "unknown mark subcommand '{}' (expected toggle, clear, or list)",
            other
        )),
    }
}

fn resolve_current_position(
    snapshot: &herdr::SessionSnapshot,
) -> Result<(String, String, String, String), String> {
    // Prefer live snapshot focus; fall back to `HERDR_PLUGIN_CONTEXT_JSON` if needed.
    let ws = snapshot
        .focused_workspace_id
        .as_deref()
        .and_then(|id| snapshot.workspaces.iter().find(|w| w.workspace_id == id))
        .or_else(|| snapshot.workspaces.iter().find(|w| w.focused));

    let tab = snapshot
        .focused_tab_id
        .as_deref()
        .and_then(|id| snapshot.tabs.iter().find(|t| t.tab_id == id))
        .or_else(|| snapshot.tabs.iter().find(|t| t.focused));

    if let (Some(w), Some(t)) = (ws, tab) {
        return Ok((
            w.workspace_id.clone(),
            t.tab_id.clone(),
            w.label.clone(),
            t.label.clone(),
        ));
    }

    if let Ok(ctx_raw) = env::var("HERDR_PLUGIN_CONTEXT_JSON") {
        if let Ok(ctx) = json::parse(&ctx_raw) {
            if let (Some(wid), Some(tid)) = (ctx.get_str("workspace_id"), ctx.get_str("tab_id")) {
                let wlabel = ctx
                    .get_str("workspace_label")
                    .unwrap_or(wid)
                    .to_string();
                let tlabel = ctx.get_str("tab_label").unwrap_or(tid).to_string();
                return Ok((wid.to_string(), tid.to_string(), wlabel, tlabel));
            }
        }
    }

    Err("could not determine active workspace and tab to mark".to_string())
}

/// Records the active focus location when invoked by Herdr `[[events]]` hooks.
fn cmd_record_event() -> Result<(), String> {
    let cfg = Config::load();
    let client = HerdrClient::from_env();
    let Ok(snapshot) = client.session_snapshot() else {
        return Ok(());
    };
    let Some(entry) = history::entry_from_snapshot(&snapshot) else {
        return Ok(());
    };

    let path = HistoryStore::default_path();
    let _lock = FileLock::acquire(&path);
    let mut store = HistoryStore::load_from(path);
    let now = history::now_unix_ms();
    if store.record(entry, cfg.history_max_entries, now) {
        let _ = store.save();
    }
    Ok(())
}

/// Records the current location before jumping via `Ctrl-B f` so `Ctrl-B ,` always returns here.
fn record_origin_before_jump(snapshot: &herdr::SessionSnapshot, cfg: &Config) {
    let Some(entry) = history::entry_from_snapshot(snapshot) else {
        return;
    };
    let path = HistoryStore::default_path();
    let _lock = FileLock::acquire(&path);
    let mut store = HistoryStore::load_from(path);
    store.sync_with_snapshot(snapshot);
    let now = history::now_unix_ms();
    // Temporarily clear suppression because this is an intentional new user jump.
    store.suppress_until_unix_ms = 0;
    store.record(entry, cfg.history_max_entries, now);
    store.last_push_unix_ms = 0;
    let _ = store.save();
}

/// Steps backward (`forward == false`) or forward (`forward == true`) in the jump stack.
fn cmd_history_step(forward: bool) -> Result<(), String> {
    let cfg = Config::load();
    let client = HerdrClient::from_env();
    let snapshot = client.session_snapshot()?;
    let current = history::entry_from_snapshot(&snapshot);

    let path = HistoryStore::default_path();
    let _lock = FileLock::acquire(&path);
    let mut store = HistoryStore::load_from(path);
    store.sync_with_snapshot(&snapshot);

    let now = history::now_unix_ms();
    if let Some(ref cur) = current {
        store.ensure_current(cur, cfg.history_max_entries, now);
    }

    let dest = if forward {
        store.step_forward(current.as_ref(), now)
    } else {
        store.step_back(current.as_ref(), now)
    };

    if let Some(target) = dest {
        store.save()?;
        // Release lock before issuing RPC focus calls so any triggered event hooks see updated state.
        drop(_lock);
        client.focus_location(
            &target.workspace_id,
            &target.tab_id,
            target.pane_id.as_deref(),
        )?;
        if cfg.history_toast {
            let label = target.display_label();
            let title = if forward { "Forward" } else { "Back" };
            let _ = client.show_toast(title, Some(&label));
        }
    } else if cfg.history_toast {
        let title = if forward {
            "Jump stack: newest"
        } else {
            "Jump stack: oldest"
        };
        let _ = client.show_toast(title, None);
    }
    Ok(())
}

/// Inspect or clear the focus jump stack.
fn cmd_history(args: &[String]) -> Result<(), String> {
    let cfg = Config::load();
    let client = HerdrClient::from_env();
    let path = HistoryStore::default_path();
    let _lock = FileLock::acquire(&path);
    let mut store = HistoryStore::load_from(path);

    match args.first().map(String::as_str) {
        Some("clear") => {
            store.clear();
            store.save()?;
            if cfg.history_toast || cfg.mark_toast {
                let _ = client.show_toast("History cleared", None);
            }
            Ok(())
        }
        None | Some("list") => {
            if let Ok(snapshot) = client.session_snapshot() {
                if store.sync_with_snapshot(&snapshot) {
                    let _ = store.save();
                }
            }
            if store.entries.is_empty() {
                println!("Jump history is empty.");
                return Ok(());
            }
            for (i, e) in store.entries.iter().enumerate() {
                let marker = if i == store.cursor { ">" } else { " " };
                let pane_str = e
                    .pane_id
                    .as_deref()
                    .map(|p| format!(" [{}]", p))
                    .unwrap_or_default();
                println!("{} {:>2}. {}{}", marker, i + 1, e.display_label(), pane_str);
            }
            Ok(())
        }
        Some(other) => Err(format!(
            "unknown history subcommand '{}' (expected list or clear)",
            other
        )),
    }
}

/// Non-interactive listing of jump targets + assigned hints.
fn cmd_list(args: &[String]) -> Result<(), String> {
    let as_json = args.iter().any(|a| a == "--json");
    let (scope, _) = parse_scope_arg(args)?;
    let cfg = Config::load();
    let client = HerdrClient::from_env();
    let snapshot = client.session_snapshot()?;
    let remote_machines = if cfg.show_remote {
        client.probe_remote_machines(cfg.remote_probe_timeout_ms)
    } else {
        Vec::new()
    };
    let mut marks = MarkStore::load();
    if marks.sync_with_snapshot(&snapshot) {
        let _ = marks.save();
    }
    let model = JumpModel::build(&snapshot, &remote_machines, &marks.entries, &cfg, scope);

    if as_json {
        let items: Vec<JsonValue> = model
            .targets
            .iter()
            .map(|t| {
                JsonValue::obj(vec![
                    ("hint", JsonValue::String(t.hint.clone())),
                    ("kind", JsonValue::String(format!("{:?}", t.kind))),
                    ("title", JsonValue::String(t.title.clone())),
                    ("subtitle", JsonValue::String(t.subtitle.clone())),
                    ("focused", JsonValue::Bool(t.focused)),
                ])
            })
            .collect();
        println!("{}", JsonValue::Array(items).to_json_string());
    } else {
        for t in &model.targets {
            let indent = if t.is_subitem { "  └─ " } else { "" };
            println!(
                "{}[{}] {:<15} {}{}",
                indent,
                t.hint,
                format!("{:?}", t.kind),
                t.title,
                if t.subtitle.is_empty() {
                    String::new()
                } else {
                    format!("  ({})", t.subtitle)
                }
            );
        }
    }
    Ok(())
}

/// Interactive jump popup loop.
fn cmd_run(args: &[String]) -> Result<(), String> {
    let (mut scope, no_badges) = parse_scope_arg(args)?;
    let mut cfg = Config::load();
    if no_badges {
        cfg.sidebar_badges = false;
    }

    let client = HerdrClient::from_env();
    let snapshot = client.session_snapshot()?;
    let remote_machines = if cfg.show_remote {
        client.probe_remote_machines(cfg.remote_probe_timeout_ms)
    } else {
        Vec::new()
    };
    let mut marks = MarkStore::load();
    if marks.sync_with_snapshot(&snapshot) {
        let _ = marks.save();
    }

    tty::install_signal_handlers();

    let mut model = JumpModel::build(&snapshot, &remote_machines, &marks.entries, &cfg, scope);
    let mut badges = SidebarBadges::new(&client, &cfg);
    badges.sync(&model.targets, "");

    let mut raw = RawTerminal::enter().map_err(|e| format!("failed to enter raw TTY: {}", e))?;

    let digit_filters_enabled = !cfg.keys.iter().any(|c| ('1'..='7').contains(c));
    let mut prefix = String::new();
    let mut status_msg: Option<String> = None;

    loop {
        let (cols, rows) = tty::terminal_size();
        let rstate = RenderState {
            model: &model,
            scope,
            prefix: &prefix,
            status_msg: status_msg.as_deref(),
            sidebar_badges_enabled: cfg.sidebar_badges,
            digit_filters_enabled,
            mark_key: cfg.mark_key,
        };
        if let Err(e) = ui::render(cols, rows, &rstate) {
            badges.clear();
            raw.leave();
            return Err(format!("render failed: {}", e));
        }

        let key = tty::read_key_event(150).map_err(|e| format!("input error: {}", e))?;
        match key {
            KeyEvent::Timeout => continue,
            KeyEvent::Resize => continue,
            KeyEvent::Escape | KeyEvent::Cancel => {
                badges.clear();
                raw.leave();
                return Ok(());
            }
            KeyEvent::Backspace => {
                status_msg = None;
                if !prefix.is_empty() {
                    prefix.pop();
                    badges.sync(&model.targets, &prefix);
                }
            }
            KeyEvent::Tab => {
                status_msg = None;
                prefix.clear();
                scope = scope.next();
                model = JumpModel::build(&snapshot, &remote_machines, &marks.entries, &cfg, scope);
                badges.sync(&model.targets, "");
            }
            KeyEvent::Enter => {
                // If only a single candidate matches, or if a multi-tab workspace / marks group
                // matches this prefix, jump directly to it.
                let target_hints = model.hints();
                if let MatchResult::Prefix(indices) = hints::match_prefix(&target_hints, &prefix) {
                    let chosen = if indices.len() == 1 {
                        Some(indices[0])
                    } else if !prefix.is_empty() {
                        indices
                            .iter()
                            .copied()
                            .find(|&i| {
                                matches!(
                                    model.targets[i].kind,
                                    targets::TargetKind::Workspace
                                        | targets::TargetKind::RemoteWorkspace
                                        | targets::TargetKind::Mark
                                )
                            })
                    } else {
                        None
                    };
                    if let Some(idx) = chosen {
                        let action = model.targets[idx].action.clone();
                        badges.clear();
                        raw.leave();
                        record_origin_before_jump(&snapshot, &cfg);
                        return targets::execute_jump(&client, &action);
                    }
                }
            }
            KeyEvent::Char(ch) => {
                status_msg = None;

                // Allow `,` (Back) and `.` (Forward) directly inside the popup when not hint keys
                if prefix.is_empty() && !cfg.keys.contains(&ch) && (ch == ',' || ch == '.') {
                    badges.clear();
                    raw.leave();
                    return cmd_history_step(ch == '.');
                }

                // Optional quick scope filter via digits 1..7 when digits aren't hint keys
                if prefix.is_empty() && digit_filters_enabled {
                    let next_scope = match ch {
                        '1' => Some(Scope::All),
                        '2' => Some(Scope::Marks),
                        '3' => Some(Scope::Workspaces),
                        '4' => Some(Scope::Tabs),
                        '5' => Some(Scope::Panes),
                        '6' => Some(Scope::Agents),
                        '7' => Some(Scope::Remote),
                        _ => None,
                    };
                    if let Some(sc) = next_scope {
                        scope = sc;
                        model = JumpModel::build(
                            &snapshot,
                            &remote_machines,
                            &marks.entries,
                            &cfg,
                            scope,
                        );
                        badges.sync(&model.targets, "");
                        continue;
                    }
                }

                // Try exact character first (including reserved `mark_key`), then lowercase fallback
                let is_valid_key = |c: char| cfg.keys.contains(&c) || c == cfg.mark_key;
                let candidate_char = if is_valid_key(ch) {
                    ch
                } else {
                    let lower = ch.to_ascii_lowercase();
                    if is_valid_key(lower) {
                        lower
                    } else {
                        status_msg = Some(format!("Key '{}' is not an active hint", ch));
                        continue;
                    }
                };

                let mut next_prefix = prefix.clone();
                next_prefix.push(candidate_char);
                let target_hints = model.hints();

                match hints::match_prefix(&target_hints, &next_prefix) {
                    MatchResult::Exact(idx) => {
                        let action = model.targets[idx].action.clone();
                        badges.clear();
                        raw.leave();
                        record_origin_before_jump(&snapshot, &cfg);
                        return targets::execute_jump(&client, &action);
                    }
                    MatchResult::Prefix(_) => {
                        prefix = next_prefix;
                        badges.sync(&model.targets, &prefix);
                    }
                    MatchResult::NoMatch => {
                        status_msg = Some(format!("No target for '{}'", next_prefix));
                    }
                }
            }
        }
    }
}
