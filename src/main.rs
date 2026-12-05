mod badges;
mod config;
mod herdr;
mod hints;
mod json;
mod targets;
mod tty;
mod ui;

use std::collections::BTreeMap;
use std::env;
use std::process;

use hints::MatchResult;
use badges::SidebarBadges;
use config::Config;
use herdr::HerdrClient;
use json::JsonValue;
use targets::{JumpModel, Scope};
use tty::{KeyEvent, RawTerminal};
use ui::RenderState;

const PLUGIN_ID: &str = "herdr-jumper";
const JUMP_ENTRYPOINT: &str = "jump";

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        None | Some("run") => cmd_run(&args[args.first().map_or(0, |_| 1)..]),
        Some("open") => cmd_open(&args[1..]),
        Some("list") => cmd_list(&args[1..]),
        Some("--help" | "-h" | "help") => {
            print_help();
            Ok(())
        }
        Some("--version" | "-V") => {
            println!("herdr-jumper {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(other) => Err(format!("unknown subcommand '{}' (try --help)", other)),
    };

    if let Err(err) = res {
        eprintln!("herdr-jumper: {}", err);
        process::exit(1);
    }
}

fn print_help() {
    println!(
        "herdr-jumper {} — Hint-key jumper plugin for Herdr

USAGE:
  herdr-jumper open [--scope <all|workspaces|remote|tabs|panes|agents>]
      Open the interactive jump popup inside Herdr via the socket API.
      (Used by the `herdr-jumper.jump` plugin action bound to Ctrl-B f.)

  herdr-jumper run [--scope <all|workspaces|remote|tabs|panes|agents>] [--no-badges]
      Run the interactive jump TUI directly in the current terminal/popup.

  herdr-jumper list [--scope <...>] [--json]
      Print the current jump targets and their assigned hint keys (for scripting/debugging).
",
        env!("CARGO_PKG_VERSION")
    );
}

fn parse_scope_arg(args: &[String]) -> Result<(Scope, bool), String> {
    let mut scope = env::var("HERDR_JUMPER_SCOPE")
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
/// (`<plugin_root>/target/release/herdr-jumper`).
fn resolve_plugin_root() -> Option<String> {
    if let Ok(root) = env::var("HERDR_PLUGIN_ROOT") {
        if !root.is_empty() {
            return Some(root);
        }
    }
    let exe = env::current_exe().ok()?;
    // <root>/target/release/herdr-jumper -> <root>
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
        "HERDR_JUMPER_SCOPE".to_string(),
        scope.label().to_ascii_lowercase(),
    );
    if let Some(ref root) = plugin_root {
        extra_env.insert("HERDR_PLUGIN_ROOT".to_string(), root.clone());
    }
    if no_badges {
        extra_env.insert("HERDR_JUMPER_SIDEBAR_BADGES".to_string(), "false".to_string());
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
    let model = JumpModel::build(&snapshot, &remote_machines, &cfg, scope);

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

    tty::install_signal_handlers();

    let mut model = JumpModel::build(&snapshot, &remote_machines, &cfg, scope);
    let mut badges = SidebarBadges::new(&client, &cfg);
    badges.sync(&model.targets, "");

    let mut raw = RawTerminal::enter().map_err(|e| format!("failed to enter raw TTY: {}", e))?;

    let digit_filters_enabled = !cfg.keys.iter().any(|c| ('1'..='6').contains(c));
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
                model = JumpModel::build(&snapshot, &remote_machines, &cfg, scope);
                badges.sync(&model.targets, "");
            }
            KeyEvent::Enter => {
                // If only a single candidate matches, or if a multi-tab workspace matches this
                // prefix (e.g. pressing `c` then `Enter`), jump directly to it.
                let target_hints = model.hints();
                if let MatchResult::Prefix(indices) = hints::match_prefix(&target_hints, &prefix) {
                    let chosen = if indices.len() == 1 {
                        Some(indices[0])
                    } else if !prefix.is_empty() {
                        indices.into_iter().find(|&i| {
                            matches!(
                                model.targets[i].kind,
                                targets::TargetKind::Workspace
                                    | targets::TargetKind::RemoteWorkspace
                            )
                        })
                    } else {
                        None
                    };
                    if let Some(idx) = chosen {
                        let action = model.targets[idx].action.clone();
                        badges.clear();
                        raw.leave();
                        return targets::execute_jump(&client, &action);
                    }
                }
            }
            KeyEvent::Char(ch) => {
                status_msg = None;

                // Optional quick scope filter via digits 1..6 when digits aren't hint keys
                if prefix.is_empty() && digit_filters_enabled {
                    let next_scope = match ch {
                        '1' => Some(Scope::All),
                        '2' => Some(Scope::Workspaces),
                        '3' => Some(Scope::Tabs),
                        '4' => Some(Scope::Panes),
                        '5' => Some(Scope::Agents),
                        '6' => Some(Scope::Remote),
                        _ => None,
                    };
                    if let Some(sc) = next_scope {
                        scope = sc;
                        model = JumpModel::build(&snapshot, &remote_machines, &cfg, scope);
                        badges.sync(&model.targets, "");
                        continue;
                    }
                }

                // Try exact character first, then lowercase fallback if user had Caps Lock/Shift
                let candidate_char = if cfg.keys.contains(&ch) {
                    ch
                } else {
                    let lower = ch.to_ascii_lowercase();
                    if cfg.keys.contains(&lower) {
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
