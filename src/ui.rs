use std::io::{self, Write};

use crate::herdr::{AgentStatus, PaneLayoutSnapshot};
use crate::targets::{JumpModel, JumpTarget, Scope, TargetKind};

// ANSI styling constants (Catppuccin-inspired high-contrast theme)
const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";

const FG_TEXT: &str = "\x1b[38;2;205;214;244m";
const FG_SUBTEXT: &str = "\x1b[38;2;147;153;178m";
const FG_MUTED: &str = "\x1b[38;2;108;112;134m";
const FG_BORDER: &str = "\x1b[38;2;88;91;112m";
const FG_ACCENT: &str = "\x1b[38;2;137;180;250m";
const FG_MAUVE: &str = "\x1b[38;2;203;166;247m";
const FG_GREEN: &str = "\x1b[38;2;166;227;161m";
const FG_YELLOW: &str = "\x1b[38;2;249;226;175m";
const FG_RED: &str = "\x1b[38;2;243;139;168m";
const FG_TEAL: &str = "\x1b[38;2;148;226;213m";

// High-contrast hint key badge: dark foreground on bright pink/red background
const BADGE_ACTIVE: &str = "\x1b[1;38;2;17;17;27;48;2;243;139;168m";
const BADGE_PREFIX: &str = "\x1b[38;2;108;112;134;48;2;49;50;68m";
const BADGE_NEXT: &str = "\x1b[1;38;2;17;17;27;48;2;249;226;175m";
const BADGE_DIM: &str = "\x1b[2;38;2;108;112;134m";
const PILL_ACTIVE: &str = "\x1b[1;38;2;17;17;27;48;2;137;180;250m";
const PILL_IDLE: &str = "\x1b[38;2;147;153;178;48;2;49;50;68m";

pub struct RenderState<'a> {
    pub model: &'a JumpModel,
    pub scope: Scope,
    pub prefix: &'a str,
    pub status_msg: Option<&'a str>,
    pub sidebar_badges_enabled: bool,
    pub digit_filters_enabled: bool,
    pub mark_key: char,
}

pub fn render(cols: u16, rows: u16, state: &RenderState<'_>) -> io::Result<()> {
    let w = (cols as usize).max(32);
    let h = (rows as usize).max(10);

    let mut buf = String::with_capacity(w * h * 2);
    buf.push_str("\x1b[H\x1b[2J");

    // Header (rows 1..=2)
    draw_header(&mut buf, w, state);

    // Body region: row 3 .. h-2 (1-indexed)
    let body_top = 3usize;
    let body_bottom = h.saturating_sub(2).max(body_top);
    let body_height = body_bottom.saturating_sub(body_top) + 1;

    if state.model.targets.is_empty() {
        move_to(&mut buf, body_top + body_height / 2, 3);
        buf.push_str(FG_SUBTEXT);
        buf.push_str("No jumpable items in this scope. Press Tab to switch scope or Esc to close.");
        buf.push_str(RESET);
    } else if w >= 72 {
        draw_two_column(&mut buf, w, body_top, body_height, state);
    } else {
        draw_single_column(&mut buf, w, body_top, body_height, state);
    }

    // Footer (last row)
    draw_footer(&mut buf, w, h, state);

    let mut out = io::stdout();
    out.write_all(buf.as_bytes())?;
    out.flush()
}

fn move_to(buf: &mut String, row: usize, col: usize) {
    buf.push_str(&format!("\x1b[{};{}H", row, col));
}

fn draw_header(buf: &mut String, w: usize, state: &RenderState<'_>) {
    move_to(buf, 1, 2);
    buf.push_str(BOLD);
    buf.push_str(FG_ACCENT);
    buf.push_str("⚡ HERDR JUMPER");
    buf.push_str(RESET);

    buf.push_str("  ");
    if state.prefix.is_empty() {
        buf.push_str(FG_SUBTEXT);
        buf.push_str(&format!("{} targets", state.model.targets.len()));
        buf.push_str(RESET);
    } else {
        buf.push_str(FG_YELLOW);
        buf.push_str(BOLD);
        buf.push_str(&format!("prefix: {}", state.prefix));
        buf.push_str(RESET);
    }

    // Scope pills on the right if width permits
    let scopes = [
        (Scope::All, "1"),
        (Scope::Marks, "2"),
        (Scope::Workspaces, "3"),
        (Scope::Tabs, "4"),
        (Scope::Panes, "5"),
        (Scope::Agents, "6"),
        (Scope::Remote, "7"),
    ];
    let mut pills = String::new();
    let mut pills_width = 0usize;
    for (sc, num) in scopes {
        let label = if state.digit_filters_enabled {
            format!(" {}:{} ", num, sc.label())
        } else {
            format!(" {} ", sc.label())
        };
        pills_width += label.chars().count() + 1;
        if sc == state.scope {
            pills.push_str(PILL_ACTIVE);
        } else {
            pills.push_str(PILL_IDLE);
        }
        pills.push_str(&label);
        pills.push_str(RESET);
        pills.push(' ');
    }

    if w > pills_width + 30 {
        let col = w.saturating_sub(pills_width);
        move_to(buf, 1, col);
        buf.push_str(&pills);
    }

    // Separator rule on row 2
    move_to(buf, 2, 1);
    buf.push_str(FG_BORDER);
    for _ in 0..w {
        buf.push('─');
    }
    buf.push_str(RESET);
}

fn draw_footer(buf: &mut String, w: usize, h: usize, state: &RenderState<'_>) {
    if h >= 4 {
        move_to(buf, h - 1, 1);
        buf.push_str(FG_BORDER);
        for _ in 0..w {
            buf.push('─');
        }
        buf.push_str(RESET);
    }

    move_to(buf, h, 2);
    if let Some(msg) = state.status_msg {
        buf.push_str(FG_RED);
        buf.push_str(BOLD);
        buf.push_str(&truncate_str(msg, w.saturating_sub(4)));
        buf.push_str(RESET);
        return;
    }

    let help = if state.digit_filters_enabled {
        "key: jump  │  1-7/Tab: filter  │  Bksp: undo  │  Esc/C-g: cancel"
    } else {
        "key: jump  │  Tab: filter  │  Bksp: undo  │  Esc/C-g: cancel"
    };
    buf.push_str(FG_SUBTEXT);
    buf.push_str(&truncate_str(help, w.saturating_sub(28)));
    buf.push_str(RESET);

    if state.sidebar_badges_enabled && w >= 60 {
        let tag = "$jump sidebar active";
        let col = w.saturating_sub(tag.len() + 1);
        move_to(buf, h, col);
        buf.push_str(FG_TEAL);
        buf.push_str(DIM);
        buf.push_str(tag);
        buf.push_str(RESET);
    }
}

fn draw_two_column(
    buf: &mut String,
    w: usize,
    top: usize,
    height: usize,
    state: &RenderState<'_>,
) {
    let left_w = ((w * 46) / 100).clamp(28, 52);
    let divider_col = left_w + 2;
    let right_col = divider_col + 2;
    let right_w = w.saturating_sub(right_col);

    // Draw vertical divider
    buf.push_str(FG_BORDER);
    for r in top..(top + height) {
        move_to(buf, r, divider_col);
        buf.push('│');
    }
    buf.push_str(RESET);

    // Left column: Marks (first!), Workspaces (with nested tab subitems), Remote, Agents
    let mut row = top;
    let max_row = top + height;

    let marks: Vec<&JumpTarget> = state
        .model
        .targets
        .iter()
        .filter(|t| t.kind == TargetKind::Mark)
        .collect();
    let workspaces = collect_workspace_tree(&state.model.targets, TargetKind::Workspace);
    let remotes = collect_remote_tree(&state.model.targets);
    let agents: Vec<&JumpTarget> = state
        .model
        .targets
        .iter()
        .filter(|t| t.kind == TargetKind::Agent)
        .collect();

    if !marks.is_empty() && row < max_row {
        let heading = if state.scope == Scope::All && marks.len() > 1 {
            format!("★ MARKS ({})", state.mark_key)
        } else {
            "★ MARKS".to_string()
        };
        row = draw_section_list(
            buf,
            row,
            max_row,
            2,
            left_w,
            &heading,
            FG_YELLOW,
            &marks,
            state.prefix,
        );
        row += 1;
    }

    if !workspaces.is_empty() && row < max_row {
        row = draw_section_list(
            buf,
            row,
            max_row,
            2,
            left_w,
            "WORKSPACES",
            FG_ACCENT,
            &workspaces,
            state.prefix,
        );
        row += 1;
    }

    if !remotes.is_empty() && row < max_row {
        row = draw_section_list(
            buf,
            row,
            max_row,
            2,
            left_w,
            "REMOTE",
            FG_MAUVE,
            &remotes,
            state.prefix,
        );
        row += 1;
    }

    if !agents.is_empty() && row < max_row {
        let _ = draw_section_list(
            buf,
            row,
            max_row,
            2,
            left_w,
            "AGENTS",
            FG_TEAL,
            &agents,
            state.prefix,
        );
    }

    // Right column: Active workspace tabs (or standalone tabs in Scope::Tabs) + Spatial Pane Map
    let mut rrow = top;
    let tabs: Vec<&JumpTarget> = state
        .model
        .targets
        .iter()
        .filter(|t| {
            t.kind == TargetKind::Tab
                && (!t.is_subitem
                    || state
                        .model
                        .active_workspace_id
                        .as_deref()
                        .zip(t.parent_workspace_id.as_deref())
                        .is_some_and(|(a, b)| a == b))
        })
        .collect();
    let panes: Vec<&JumpTarget> = state
        .model
        .targets
        .iter()
        .filter(|t| t.kind == TargetKind::Pane)
        .collect();

    if !tabs.is_empty() && rrow < max_row {
        let heading = format!("TABS ({})", state.model.active_workspace_label);
        rrow = draw_tabs_strip(
            buf,
            rrow,
            max_row,
            right_col,
            right_w,
            &heading,
            &tabs,
            state.prefix,
        );
        rrow += 1;
    }

    if !panes.is_empty() && rrow < max_row {
        let remaining_h = max_row.saturating_sub(rrow);
        if let Some(layout) = &state.model.active_layout {
            if remaining_h >= 7 && right_w >= 26 && layout.area.width > 0 && layout.area.height > 0
            {
                let map_title = format!(
                    "PANES — {} {}",
                    state.model.active_tab_label,
                    if layout.zoomed { "(zoomed)" } else { "(layout)" }
                );
                move_to(buf, rrow, right_col);
                buf.push_str(BOLD);
                buf.push_str(FG_YELLOW);
                buf.push_str(&truncate_str(&map_title, right_w));
                buf.push_str(RESET);
                rrow += 1;

                let map_h = remaining_h.saturating_sub(1).min(18);
                draw_spatial_pane_map(
                    buf,
                    rrow,
                    right_col,
                    right_w,
                    map_h,
                    layout,
                    &panes,
                    state.prefix,
                );
                return;
            }
        }

        let _ = draw_section_list(
            buf,
            rrow,
            max_row,
            right_col,
            right_w,
            "PANES",
            FG_YELLOW,
            &panes,
            state.prefix,
        );
    }
}

fn draw_single_column(
    buf: &mut String,
    w: usize,
    top: usize,
    height: usize,
    state: &RenderState<'_>,
) {
    let mut row = top;
    let max_row = top + height;
    let col_w = w.saturating_sub(3);

    let marks: Vec<&JumpTarget> = state
        .model
        .targets
        .iter()
        .filter(|t| t.kind == TargetKind::Mark)
        .collect();
    let workspaces = collect_workspace_tree(&state.model.targets, TargetKind::Workspace);
    let remotes = collect_remote_tree(&state.model.targets);
    let standalone_tabs: Vec<&JumpTarget> = state
        .model
        .targets
        .iter()
        .filter(|t| t.kind == TargetKind::Tab && !t.is_subitem)
        .collect();
    let panes: Vec<&JumpTarget> = state
        .model
        .targets
        .iter()
        .filter(|t| t.kind == TargetKind::Pane)
        .collect();
    let agents: Vec<&JumpTarget> = state
        .model
        .targets
        .iter()
        .filter(|t| t.kind == TargetKind::Agent)
        .collect();

    let marks_heading = if state.scope == Scope::All && marks.len() > 1 {
        format!("★ MARKS ({})", state.mark_key)
    } else {
        "★ MARKS".to_string()
    };

    let sections: [(&str, &str, Vec<&JumpTarget>); 6] = [
        (&marks_heading, FG_YELLOW, marks),
        ("WORKSPACES", FG_ACCENT, workspaces),
        ("REMOTE", FG_MAUVE, remotes),
        ("TABS", FG_GREEN, standalone_tabs),
        ("PANES", FG_YELLOW, panes),
        ("AGENTS", FG_TEAL, agents),
    ];

    for (title, color, items) in sections {
        if !items.is_empty() && row < max_row {
            row = draw_section_list(
                buf,
                row,
                max_row,
                2,
                col_w,
                title,
                color,
                &items,
                state.prefix,
            );
            row += 1;
        }
    }
}

fn collect_workspace_tree<'a>(
    targets: &'a [JumpTarget],
    ws_kind: TargetKind,
) -> Vec<&'a JumpTarget> {
    let mut out = Vec::new();
    let mut in_parent = false;
    for t in targets {
        if t.kind == ws_kind {
            in_parent = true;
            out.push(t);
        } else if t.is_subitem && in_parent {
            out.push(t);
        } else {
            in_parent = false;
        }
    }
    out
}

fn collect_remote_tree<'a>(targets: &'a [JumpTarget]) -> Vec<&'a JumpTarget> {
    let mut out = Vec::new();
    let mut in_remote = false;
    for t in targets {
        if matches!(t.kind, TargetKind::RemoteWorkspace | TargetKind::RemoteMachine) {
            in_remote = t.kind == TargetKind::RemoteWorkspace;
            out.push(t);
        } else if t.is_subitem && in_remote {
            out.push(t);
        } else {
            in_remote = false;
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn draw_section_list(
    buf: &mut String,
    start_row: usize,
    max_row: usize,
    col: usize,
    width: usize,
    heading: &str,
    heading_color: &str,
    items: &[&JumpTarget],
    prefix: &str,
) -> usize {
    let mut row = start_row;
    if row >= max_row {
        return row;
    }

    move_to(buf, row, col);
    buf.push_str(BOLD);
    buf.push_str(heading_color);
    buf.push_str(&truncate_str(heading, width));
    buf.push_str(RESET);
    row += 1;

    for (idx, item) in items.iter().enumerate() {
        if row >= max_row {
            break;
        }
        move_to(buf, row, col);
        let matches = item.hint.starts_with(prefix);

        let mut indent_used = 0usize;
        if item.is_subitem {
            let next_is_sub = items.get(idx + 1).is_some_and(|n| n.is_subitem);
            let branch = if next_is_sub { "  ├─ " } else { "  └─ " };
            buf.push_str(FG_BORDER);
            if !matches {
                buf.push_str(DIM);
            }
            buf.push_str(branch);
            buf.push_str(RESET);
            indent_used = 5;
        }

        write_hint_badge(buf, &item.hint, prefix);
        buf.push(' ');

        // Status icon
        if matches {
            buf.push_str(status_color(&item.status));
        } else {
            buf.push_str(FG_MUTED);
            buf.push_str(DIM);
        }
        buf.push_str(item.status.icon());
        buf.push_str(RESET);
        buf.push(' ');

        let hint_used = indent_used + item.hint.len() + 5; // indent + badge + spaces + icon
        let avail = width.saturating_sub(hint_used);

        let focus_mark = if item.focused { " ★" } else { "" };
        let sub = if item.subtitle.is_empty() {
            String::new()
        } else {
            format!("  {}", item.subtitle)
        };

        let title_budget = avail.saturating_sub(focus_mark.chars().count());
        let title_str = truncate_str(&item.title, title_budget);
        let title_len = title_str.chars().count();

        if matches {
            if item.focused {
                buf.push_str(BOLD);
                buf.push_str(FG_TEXT);
            } else {
                buf.push_str(FG_TEXT);
            }
        } else {
            buf.push_str(DIM);
            buf.push_str(FG_MUTED);
        }
        buf.push_str(&title_str);
        if item.focused {
            buf.push_str(FG_ACCENT);
            buf.push_str(focus_mark);
        }
        buf.push_str(RESET);

        let rem = avail.saturating_sub(title_len + focus_mark.chars().count());
        if rem > 3 && !sub.is_empty() {
            buf.push_str(FG_MUTED);
            if !matches {
                buf.push_str(DIM);
            }
            buf.push_str(&truncate_str(&sub, rem));
            buf.push_str(RESET);
        }

        row += 1;
    }

    row
}

#[allow(clippy::too_many_arguments)]
fn draw_tabs_strip(
    buf: &mut String,
    start_row: usize,
    max_row: usize,
    col: usize,
    width: usize,
    heading: &str,
    tabs: &[&JumpTarget],
    prefix: &str,
) -> usize {
    let mut row = start_row;
    if row >= max_row {
        return row;
    }

    move_to(buf, row, col);
    buf.push_str(BOLD);
    buf.push_str(FG_GREEN);
    buf.push_str(&truncate_str(heading, width));
    buf.push_str(RESET);
    row += 1;

    if row >= max_row {
        return row;
    }

    // Wrap tab chips horizontally like Herdr's tab bar
    let mut cur_x = 0usize;
    move_to(buf, row, col);
    for tab in tabs {
        let chip_text = format!(
            "{}{}",
            tab.title,
            if tab.focused { " ★" } else { "" }
        );
        let chip_w = tab.hint.len() + 3 + chip_text.chars().count() + 3;
        if cur_x > 0 && cur_x + chip_w > width {
            row += 1;
            if row >= max_row {
                break;
            }
            cur_x = 0;
            move_to(buf, row, col);
        }

        let matches = tab.hint.starts_with(prefix);
        write_hint_badge(buf, &tab.hint, prefix);
        buf.push(' ');
        if matches {
            if tab.focused {
                buf.push_str(BOLD);
                buf.push_str(FG_GREEN);
            } else {
                buf.push_str(FG_TEXT);
            }
        } else {
            buf.push_str(DIM);
            buf.push_str(FG_MUTED);
        }
        buf.push_str(&truncate_str(&chip_text, width.saturating_sub(tab.hint.len() + 4)));
        buf.push_str(RESET);
        buf.push_str("   ");
        cur_x += chip_w;
    }

    row + 1
}

#[allow(clippy::too_many_arguments)]
fn draw_spatial_pane_map(
    buf: &mut String,
    top: usize,
    left: usize,
    map_w: usize,
    map_h: usize,
    layout: &PaneLayoutSnapshot,
    panes: &[&JumpTarget],
    prefix: &str,
) {
    let area_w = layout.area.width.max(1) as f64;
    let area_h = layout.area.height.max(1) as f64;
    let origin_x = layout.area.x as f64;
    let origin_y = layout.area.y as f64;

    for pane in panes {
        let Some(rect) = pane.rect else {
            continue;
        };
        let x0 = (((rect.x as f64 - origin_x) / area_w) * map_w as f64).round() as usize;
        let y0 = (((rect.y as f64 - origin_y) / area_h) * map_h as f64).round() as usize;
        let x1 = ((((rect.x + rect.width) as f64 - origin_x) / area_w) * map_w as f64)
            .round() as usize;
        let y1 = ((((rect.y + rect.height) as f64 - origin_y) / area_h) * map_h as f64)
            .round() as usize;

        let bx0 = x0.min(map_w.saturating_sub(4));
        let by0 = y0.min(map_h.saturating_sub(3));
        let bw = x1.saturating_sub(bx0).max(5).min(map_w.saturating_sub(bx0));
        let bh = y1.saturating_sub(by0).max(3).min(map_h.saturating_sub(by0));

        let matches = pane.hint.starts_with(prefix);
        let border_color = if !matches {
            FG_MUTED
        } else if pane.focused {
            FG_ACCENT
        } else {
            FG_BORDER
        };

        // Top border
        move_to(buf, top + by0, left + bx0);
        buf.push_str(border_color);
        if !matches {
            buf.push_str(DIM);
        }
        buf.push('┌');
        for _ in 0..bw.saturating_sub(2) {
            buf.push('─');
        }
        buf.push('┐');

        // Side borders
        for dy in 1..bh.saturating_sub(1) {
            move_to(buf, top + by0 + dy, left + bx0);
            buf.push('│');
            move_to(buf, top + by0 + dy, left + bx0 + bw - 1);
            buf.push('│');
        }

        // Bottom border
        move_to(buf, top + by0 + bh - 1, left + bx0);
        buf.push('└');
        for _ in 0..bw.saturating_sub(2) {
            buf.push('─');
        }
        buf.push('┘');
        buf.push_str(RESET);

        // Interior content: centered/top-left hint badge + title + subtitle
        let inner_w = bw.saturating_sub(2);
        let mid_y = top + by0 + bh / 2;

        if bh >= 5 && inner_w >= 6 {
            // Badge on top-inner row, title centered, subtitle below
            move_to(buf, top + by0 + 1, left + bx0 + 2);
            write_hint_badge(buf, &pane.hint, prefix);
            if pane.focused {
                buf.push_str(FG_ACCENT);
                buf.push_str(" ★");
                buf.push_str(RESET);
            }

            let label = truncate_str(&pane.title, inner_w.saturating_sub(2));
            move_to(buf, mid_y, left + bx0 + 2);
            if matches {
                buf.push_str(BOLD);
                buf.push_str(FG_TEXT);
            } else {
                buf.push_str(DIM);
                buf.push_str(FG_MUTED);
            }
            buf.push_str(&label);
            buf.push_str(RESET);

            if mid_y + 1 < top + by0 + bh - 1 {
                let sub = truncate_str(&pane.subtitle, inner_w.saturating_sub(2));
                move_to(buf, mid_y + 1, left + bx0 + 2);
                buf.push_str(FG_MUTED);
                buf.push_str(&sub);
                buf.push_str(RESET);
            }
        } else {
            // Compact single inner row
            move_to(buf, top + by0 + 1, left + bx0 + 1);
            write_hint_badge(buf, &pane.hint, prefix);
            let rem = inner_w.saturating_sub(pane.hint.len() + 3);
            if rem > 0 {
                buf.push(' ');
                if matches {
                    buf.push_str(FG_TEXT);
                } else {
                    buf.push_str(DIM);
                    buf.push_str(FG_MUTED);
                }
                buf.push_str(&truncate_str(&pane.title, rem));
                buf.push_str(RESET);
            }
        }
    }
}

fn write_hint_badge(buf: &mut String, hint: &str, prefix: &str) {
    if prefix.is_empty() {
        buf.push_str(BADGE_ACTIVE);
        buf.push(' ');
        buf.push_str(hint);
        buf.push(' ');
        buf.push_str(RESET);
    } else if let Some(rest) = hint.strip_prefix(prefix) {
        buf.push_str(BADGE_PREFIX);
        buf.push(' ');
        buf.push_str(prefix);
        buf.push_str(RESET);
        buf.push_str(BADGE_NEXT);
        buf.push_str(rest);
        buf.push(' ');
        buf.push_str(RESET);
    } else {
        buf.push_str(BADGE_DIM);
        buf.push(' ');
        buf.push_str(hint);
        buf.push(' ');
        buf.push_str(RESET);
    }
}

fn status_color(status: &AgentStatus) -> &'static str {
    match status {
        AgentStatus::Working => FG_ACCENT,
        AgentStatus::Blocked => FG_RED,
        AgentStatus::Done => FG_GREEN,
        AgentStatus::Idle => FG_SUBTEXT,
        AgentStatus::Unknown => FG_MUTED,
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}
