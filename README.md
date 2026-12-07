# herdr-jumpr

Fast hint-key navigation plugin for [Herdr](https://herdr.dev).

Trigger jump mode with **`Ctrl-B f`** (`prefix+f`), see every visible target labeled with short hint keys (`a`, `b`, `c`, …), and press the hint key to jump immediately — no arrow keys, no fuzzy typing, no `Enter`.

```text
★ MARKS (m)
  ├─ [ma] ● api / review          (tab 2 · 1p)
  └─ [mb] ○ web / main            (tab 1 · 1p)
[aa] Workspace   1 api            (3t/3p)
  ├─ [ab] Tab    1: main          (1p)
  ├─ [ac] Tab    2: review        (1p)
  └─ [ad] Tab    3: logs          (1p)
[b]  Workspace   2 herdr-jumpr   (1t/1p)
[c]  Pane        shell            (…/Code/herdr-jumpr)
[d]  Agent       claude           (api/main · working)
```

- **Marks (`Ctrl-B ;`)** — Bookmark your current `(workspace, tab)` position (press again to toggle off). Saved marks appear **first** in `Ctrl-B f` under the **`m`** key (`Ctrl-B f m` for 1 mark, or `Ctrl-B f ma`, `mb`, `mc`, … for multiple marks).
- **Jump History (`Ctrl-B ,` / `Ctrl-B .`)** — Browser/Vim-style Back & Forward stack across workspaces, tabs, and split panes (automatically recorded on every focus change, isolated per Herdr session).
- **1-key jump** for single-tab workspaces, panes, agents, and remote machines (e.g. `Ctrl-B f b`).
- **Workspace → Tab jump** for multi-tab workspaces:
  - Press the workspace key **twice** (e.g. `Ctrl-B f aa`, or `a` + `Enter`) to jump to the workspace itself.
  - Press the workspace key followed by a tab key (e.g. `Ctrl-B f ac`) to jump straight to that tab in that workspace.
- **2D spatial pane map** matching your active tab's split layout.
- **Live sidebar badges** (`$jump`) that light up next to workspaces and agents directly in Herdr's sidebar and clear automatically on jump or cancel.
- **Zero external Rust dependencies** — compiles offline in seconds into a single ~500 KB native binary for instant popup startup.

---

## Requirements

- **Herdr** `>= 0.7.0`
- **Rust / Cargo** (`cargo` on your `PATH`, used by the plugin's `[[build]]` step)
- **OS:** Linux, macOS, or Windows

---

## Installation

> **Security note (Herdr best practice):** Herdr plugins run unsandboxed with your user permissions and execute the `[[build]]` command in `herdr-plugin.toml` during installation. Review [`herdr-plugin.toml`](herdr-plugin.toml) before installing.

### Option 1: Install from GitHub (recommended)

```bash
herdr plugin install ipavlo/herdr-jumpr
```

Herdr clones the repository, prompts to run `cargo build --release` from `herdr-plugin.toml`, and registers the plugin automatically. Pass `--ref <tag-or-branch>` to pin a specific version, or `-y` to skip confirmation.

### Option 2: Install from a local clone

> Note: `herdr plugin link` does **not** run `[[build]]` automatically — build the release binary first.

```bash
git clone https://github.com/ipavlo/herdr-jumpr.git
cd herdr-jumpr
cargo build --release
herdr plugin link "$PWD"
```

Verify the plugin is installed and enabled:

```bash
herdr plugin list
```

---

## Setup

### 1. Bind a key in `config.toml`

*(Config file path: `~/.config/herdr/config.toml` on Linux/macOS, or `%APPDATA%\herdr\config.toml` on Windows.)*

Herdr plugins do not claim default keybindings automatically; keybindings live in your `config.toml`.

`prefix+f` (`Ctrl-B f`, **f**ocus) is unbound in Herdr's default keymap and sits on the home row without needing `Shift` (recommended). If you prefer a `j`-based mnemonic without conflicting with `prefix+j` (`focus_pane_down`), **`prefix+shift+j`** (`Ctrl-B J`) is also free as a backup option.

Add this to `~/.config/herdr/config.toml`:

```toml
[[keys.command]]
key = "prefix+f"          # or "prefix+shift+j" (Ctrl-B J)
type = "plugin_action"
command = "herdr-jumpr.jump"
description = "Quick jump to workspace, remote, tab, pane, or agent"

[[keys.command]]
key = "prefix+semicolon"  # Ctrl-B ; to mark/unmark current (workspace, tab)
type = "plugin_action"
command = "herdr-jumpr.mark"
description = "Toggle jump mark for current workspace and tab"

[[keys.command]]
key = "prefix+comma"      # Ctrl-B , to jump Back in focus history
type = "plugin_action"
command = "herdr-jumpr.back"
description = "Jump back in focus history"

[[keys.command]]
key = "prefix+period"     # Ctrl-B . to jump Forward in focus history
type = "plugin_action"
command = "herdr-jumpr.forward"
description = "Jump forward in focus history"
```

*(Optional)* You can also bind any of the scoped actions:

| Action ID | Target scope |
| --- | --- |
| `herdr-jumpr.jump` | All visible targets (marks first under `m`, workspaces + nested tabs, remote, panes, agents) |
| `herdr-jumpr.mark` | Toggle mark for the current `(workspace, tab)` position |
| `herdr-jumpr.back` | Step backward in the focus jump stack (`Ctrl-B ,`) |
| `herdr-jumpr.forward` | Step forward in the focus jump stack (`Ctrl-B .`) |
| `herdr-jumpr.clear-history` | Clear the focus jump stack for the current session |
| `herdr-jumpr.clear-marks` | Clear all saved marks |
| `herdr-jumpr.jump-marks` | Saved marks with direct single-key hints |
| `herdr-jumpr.jump-workspaces` | Workspaces (with nested multi-tab subitems) |
| `herdr-jumpr.jump-tabs` | Tabs with direct single-key hints |
| `herdr-jumpr.jump-panes` | Visible panes in the active tab |
| `herdr-jumpr.jump-agents` | Active agents |
| `herdr-jumpr.jump-remote` | Remote machines and mirrored remote workspaces |

### 2. (Optional) Enable live `$jump` badges in Herdr's sidebar

To display hint keys directly in Herdr's sidebar while jump mode is open, add the `$jump` token to `[ui.sidebar.spaces]` and `[ui.sidebar.agents]` in `~/.config/herdr/config.toml`:

```toml
[ui.sidebar.spaces]
rows = [
  [{ token = "$jump", fg = "#f38ba8", bold = true }, "state_icon", "workspace"],
  ["branch", "git_status"],
]

[ui.sidebar.agents]
rows = [
  [{ token = "$jump", fg = "#f38ba8", bold = true }, "state_icon", "workspace", "tab"],
  ["agent"],
]
```

When jump mode is closed, `$jump` is unset and takes no space.

### 3. (Optional) Enable in-app toast notifications for marks

Herdr disables in-app toasts by default (`delivery = "off"`). To see `"Mark added"` / `"Mark removed"` toasts when pressing `Ctrl-B ;`, enable Herdr toasts in `~/.config/herdr/config.toml`:

```toml
[ui.toast]
delivery = "herdr"
```

### 4. Reload Herdr config (no restart required)

Apply the new keybinding and sidebar layout live:

```bash
herdr server reload-config
```

Or press **`Ctrl-B Shift-R`** inside Herdr. You can press **`Ctrl-B ?`** afterward to confirm `prefix+f`, `prefix+semicolon`, `prefix+comma`, and `prefix+period` appear in your active keymap.

---

## Controls

| Key | Action |
| --- | --- |
| `a`–`z` | Jump to target (or narrow prefix for multi-tab workspaces / 2-key hints) |
| `,` / `.` | Step Back / Forward in focus history directly from the popup |
| `1`–`7` or `Tab` | Filter scope (`All`, `Marks`, `Spaces`, `Tabs`, `Panes`, `Agents`, `Remote`) |
| `Backspace` | Undo last prefix character |
| `Enter` | Jump to the sole remaining match (or the matched multi-tab workspace) |
| `Esc` / `Ctrl-G` / `Ctrl-C` | Cancel and restore sidebar badges |

---

## Plugin Configuration

To customize hint keys, popup size, or visible categories, find your plugin config directory:

```bash
herdr plugin config-dir herdr-jumpr
```

Copy [`config.example.toml`](config.example.toml) to `$(herdr plugin config-dir herdr-jumpr)/config.toml`:

```bash
mkdir -p "$(herdr plugin config-dir herdr-jumpr)"
cp config.example.toml "$(herdr plugin config-dir herdr-jumpr)/config.toml"
```

Key options (all optional):

| Option | Default | Description |
| --- | --- | --- |
| `keys` | `"abcdefghijklmnopqrstuvwxyz"` | Hint character order (e.g. `"asdfghjklqwertyuiopzxcvbnm"` for home-row first) |
| `sidebar_badges` | `true` | Inject `$jump` badges into Herdr's sidebar while jump mode is active |
| `badge_token` | `"jump"` | Sidebar metadata token name |
| `badge_format` | `"[{key}]"` | Sidebar badge format (`{key}` is replaced with the active hint) |
| `badge_ttl_ms` | `15000` | Safety auto-expiry TTL for sidebar badges |
| `popup_width` / `popup_height` | `"84%"` / `"80%"` | Modal popup dimensions (percentage string or cell integer) |
| `show_workspaces` / `show_tabs` / `show_panes` / `show_agents` / `show_remote` / `show_marks` | `true` | Toggle target categories |
| `mark_key` | `"m"` | Reserved hint key for marks at the top of the jump list |
| `mark_toast` | `true` | Show Herdr toast notification when adding/removing marks |
| `history_max_entries` | `50` | Maximum focus locations kept in the per-session Back/Forward jump stack |
| `history_toast` | `false` | Show Herdr toast notification when stepping Back/Forward |
| `show_all_tabs` | `false` | In standalone `Tabs` scope, show tabs across all workspaces |
| `include_current` | `true` | Assign a hint to the currently focused item |
| `remote_prefixes` | `[]` | Extra workspace label prefixes classified as remote (in addition to `machine`/`host`/`remote` tokens and `host:workspace` names) |
| `remote_probe_timeout_ms` | `180` | Timeout when probing `herdr machine status --json` (`0` disables probing) |

---

## Managing & Troubleshooting

- **Check plugin status:** `herdr plugin list`
- **Inspect plugin error logs:** `herdr plugin log`
- **Inspect detected targets & hints from CLI:** `./target/release/herdr-jumpr list` (or `--json`)
- **Inspect focus jump stack from CLI:** `./target/release/herdr-jumpr history list` (or `clear`)
- **Temporarily disable / re-enable:**
  ```bash
  herdr plugin disable herdr-jumpr
  herdr plugin enable herdr-jumpr
  ```
- **Update (GitHub install):** re-run `herdr plugin install ipavlo/herdr-jumpr`
- **Update (local clone):** `git pull && cargo build --release` *(no restart or relink needed unless `herdr-plugin.toml` changed)*
- **Uninstall (GitHub install):** `herdr plugin uninstall herdr-jumpr`
- **Unlink (local clone):** `herdr plugin unlink herdr-jumpr`

---

## Publishing to the Herdr Plugin Directory

If you host this repository publicly on GitHub and want it indexed automatically at `herdr.dev/plugins`, add the GitHub repository topic **`herdr-plugin`**. Keep `herdr-plugin.toml` at the repository root on the default branch.
