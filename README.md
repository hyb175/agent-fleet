# agent-fleet

[![CI](https://github.com/hyb175/agent-fleet/actions/workflows/ci.yml/badge.svg)](https://github.com/hyb175/agent-fleet/actions/workflows/ci.yml)

A tmux-native session manager for running and supervising multiple coding agents — Claude Code first-class, Kimi Code / Codex / opencode / Hermes Agent hook-tier, cursor detected. A workspace is a tmux **session**; an agent is a tmux **window**. Everything runs on a dedicated tmux socket, isolated from your daily tmux server and config.

The CLI is `agent-fleet` (alias `af`).

## Contents

- [Requirements](#requirements)
- [Install](#install)
- [Upgrade](#upgrade)
- [Two surfaces](#two-surfaces)
- [Quick start](#quick-start)
- [Running the fleet remotely](#running-the-fleet-remotely)
  - [Federating several fleets](#federating-several-fleets)
- [Concepts](#concepts)
- [Commands](#commands)
- [Keybindings](#keybindings)
- [Status detection](#status-detection)
- [Notifications](#notifications)
- [Isolation ladder](#isolation-ladder)
- [Persistence (survives reboot)](#persistence-survives-reboot)
- [Environment variables](#environment-variables)
- [Uninstall](#uninstall)
- [Troubleshooting](#troubleshooting)
- [Testing](#testing)
- [License](#license)

---

## Requirements

| Tool | Required | Notes |
| --- | --- | --- |
| `tmux` ≥ 3.2 | yes | `display-popup`, `split-window -f`, per-pane options |
| `bash` ≥ 4 | yes | daemon and CLI use associative arrays; macOS ships 3.2 — `brew install bash` and put it ahead of `/bin/bash` on `PATH`. The status hooks and the `claude` shim run under the agent's own bash and stay 3.2-compatible |
| `claude` | optional | default agent command; hooks attach on launch |
| `git` | optional | branch / ahead-count labels |
| `zoxide` | optional | frecent directories in the connect view |
| `go` ≥ 1.24 | optional | builds `bin/afui`, the native UI, from a checkout (`make ui`) or on a platform without a release binary; tagged installs download it from the release |
| `osascript` / `notify-send` | optional | desktop notifications (macOS / Linux) |

The rail, picker and inbox are `bin/afui`, one Go binary: release installs download it (darwin/linux × arm64/amd64, checksum-verified), checkouts build it. Without it the fleet has no UI, so `install.sh` and `agent-fleet upgrade` refuse up front rather than install one.

A truecolor + Unicode terminal is recommended (theme colors and the braille spinner degrade otherwise). Developed on macOS; Linux works (notifications and `stat`/`ps` fall back to portable forms) but is less battle-tested.

---

## Install

**Remote (no clone)** — downloads the release tarball to `~/.local/share/agent-fleet` and symlinks the CLI:

```sh
curl -fsSL https://raw.githubusercontent.com/hyb175/agent-fleet/master/install.sh | bash
```

**Nix flake:**

```sh
nix profile install github:hyb175/agent-fleet
```

**From a clone** (dev — edits are live):

```sh
git clone https://github.com/hyb175/agent-fleet
agent-fleet/install.sh
```

`install.sh` symlinks `agent-fleet` (and `af`) into `~/.local/bin` and provisions the status cache under `~/.cache/agent-fleet`. It also puts the native UI binary at `bin/afui`: downloaded and checksum-verified from the GitHub release when `AGENT_FLEET_REF` is a `vX.Y.Z` tag, built from `ui/` otherwise (Go on `PATH`); when neither is possible it refuses before downloading anything. `agent-fleet upgrade` fetches the binary for the new tag the same way and refuses likewise, and `--rollback` restores the previous one with the rest of the tree. It auto-detects its mode: piped through `curl` it downloads the tarball; run from a checkout it symlinks in place. `PREFIX=/usr/local` changes the prefix; `AGENT_FLEET_REF=v0.1.0` pins a tag/branch. If `~/.local/bin` isn't on `PATH`, add `export PATH="$HOME/.local/bin:$PATH"`.

---

## Upgrade

For a managed install (the `curl` route), update to the newest release tag:

```sh
agent-fleet upgrade            # confirm, then fetch + swap + reload the running fleet
agent-fleet upgrade --check    # report installed vs latest, change nothing
agent-fleet upgrade --rollback # restore the previous version
```

It only updates when a newer `vX.Y.Z` tag exists (`-y` skips the prompt; `AGENT_FLEET_REF=<tag|sha>` forces a ref). The previous tree is kept as `~/.local/share/agent-fleet.prev` for rollback. A dev checkout or Nix install isn't touched — `upgrade` prints the `git pull` / `nix profile upgrade` command instead.

---

## Two surfaces

**Picker** (`Prefix o`) — popup to jump to an agent, switch workspaces, or spawn one in a directory. `Prefix w` opens the workspace switcher. The picker (and `Prefix M`) run in `afui`: in-process fuzzy filter, live refresh while open, mouse.

**Inbox** (`Prefix i`) — the attention queue: every agent waiting on you or finished, ranked, with the question or the diffstat visible before you attach. Approve/deny/reply inline (`^y`/`^n`/`^t`), `^a` approves every waiting agent after confirming, or `^v` a done task straight into review. Grouped `NEEDS YOU` / `DONE` rows, a live preview panel, answers guarded by a fingerprint of the exact capture the panel shows.

**Sidenav rail** (`Prefix b`, on by default) — left-edge rail: every workspace with its agents on tree guides under it, a blank line between groups, live status, refreshed in place. The rule on top carries the fleet's attention counts (or the active filter), every workspace row its own, and a row's **name** is painted by its state — waiting and done in their own color, idle muted. Agents carry their tab number (`2:api-fix`, so `Prefix 2` goes there once you're in that workspace) and don't repeat the workspace name the header already gives, which leaves room for the age, diffstat and isolation rung. A claude row shows how full its context window is (`claude 71%`); the line above the footer sums what claude cost today across every session (`today $42.10 · 18 sessions`, Claude Code's own API-list-price figure, kept across reboots in the state dir). Both come from the fleet's `statusLine` overlay (`scripts/usage-tap.sh`), which then runs your own `statusLine` command, so claude's footer is unchanged; an agent picks it up on its next launch. The footer sits on the bottom row. A scrolling agent list, mouse click and wheel, and a keyboard focus mode (`Prefix B`) with a waiting-only toggle, a text filter and per-workspace folding. Its width is fixed (`AGENT_FLEET_SIDENAV_WIDTH`, 30 cols) — dragging its border doesn't resize it, so starting a selection there can't knock the layout askew; borders between work panes still drag normally.

```
┌──────────────────────────────┬─────────────────────────┐
│─ fleet ─────────── ◆1 ⠿1 ✓1 ─│                         │
│ ◆ home                       │   your agent / shell    │
│   main · ◆1                  │   (the work pane)       │
│ └ ◆ 1:code-review            │                         │
│     claude · 4m              │                         │
│                              │                         │
│▎⠹ webapp                     │                         │
│▎  feat/api ↑2 · ⠿1 ✓1        │                         │
│▎├ ⠹ 2:api-fix                │                         │
│▎│   claude                   │                         │
│ └ ✓ 3:tests                  │                         │
│     claude · 12m · +8-2      │                         │
│                              │                         │
│ · notes                      │                         │
│   notes                      │                         │
│                              │                         │
│ prefix+o open · prefix+b hide│                         │
└──────────────────────────────┴─────────────────────────┘
```

**Status glyphs:** `◆` waiting on you · `⠋…⠏` working · `✓` done · `○` idle — each state has its own shape, so they read without color vision. Window tabs in the status bar carry the same glyph for their worst agent (`⠿` = busy); waiting and done agents show time in state (`· 4m`). Agents spawned via `af task` are titled by their tab name in the rail and picker (the picker trails the **intent** as detail) and by their intent in the inbox, and the picker sorts the longest-waiting first within each urgency rank. Attempts of a `task race` carry a `⑂k/N` badge.

---

## Quick start

```sh
agent-fleet attach                 # boot + attach (creates the 'home' workspace)
```

Inside the fleet (prefix `Ctrl-a`):

```
Ctrl-a o      picker → Tab to connect view → pick a repo → Enter (spawn workspace)
Ctrl-a C      add a Claude agent to the current workspace, jump to it
Ctrl-a b      toggle the sidenav rail
Ctrl-a L      switch to the previous workspace
```

---

## Running the fleet remotely

Put the **whole fleet** on the host that runs the agents, then attach to it:

```sh
ssh devbox            # install agent-fleet there the same way as anywhere else
agent-fleet attach
```

As a one-liner, `ssh -t devbox 'bash -lc "agent-fleet attach"'` — `-t` because tmux needs a TTY, and a login shell because a non-interactive ssh command won't have `~/.local/bin` on `PATH`.

Run the agents and the fleet on the **same** machine. The status hooks execute in the agent's own process and write to that machine's cache, so a split setup (fleet local, agent remote over SSH) loses hook-tier status, notifications, and resume — the reason the earlier Codespaces integration was removed. With the whole fleet on the host, status, rail, persistence, and `--resume` behave exactly as they do locally.

Because agents keep running on the host, closing your laptop doesn't stop them — reattach later and the fleet is where you left it. Any persistent box works (VM, Coder workspace, another Mac); a private network like Tailscale avoids exposing SSH.

**Two differences from a local fleet:**

- **Notifications reach you over SSH only via the terminal route** — with a Ghostty/WezTerm/iTerm2 client attached, the default `auto` sends OSC notifications through tmux to your laptop's terminal. The desktop route (`osascript` / `notify-send`) runs wherever the hook runs, i.e. on the host. `AGENT_FLEET_NOTIFY=0` turns notifications off.
- **Terminal size follows the most recently active client** (tmux `window-size latest`). With two clients of different sizes attached, the windows resize to whoever acted last.

Several people can attach at once — the fleet tracks state per client, so each viewer gets their own rail highlight and progress bar. `tmux -L agent-fleet attach -r` attaches read-only for an observer.

### Federating several fleets

Running fleets on more than one machine (laptop + devbox) means two rails to watch. List the other hosts and their agents appear in this fleet's rail and picker alongside the local ones:

```sh
mkdir -p ~/.config/agent-fleet
printf 'devbox\nbuildbox\n' > ~/.config/agent-fleet/remotes   # one host per line, '#' comments
agent-fleet reload                                            # picks up config changes
```

Each host keeps a **complete** fleet of its own — agents, hooks, daemon, persistence. Only the snapshot travels: one poller per host copies that host's `fleet.snapshot` over SSH every `AGENT_FLEET_REMOTE_INTERVAL` seconds and qualifies its ids as `<host>/<id>`, so nothing about the local fleet changes. A host that's unreachable, or whose daemon has stopped writing, collapses to a single `(unreachable)` row rather than showing frozen states as live.

⏎ on a remote row opens a tab that runs `ssh -t <host> agent-fleet goto <id>`, landing you on that exact agent. The remote fleet is then **nested** inside the pane, so its prefix needs a double tap. Use `ssh` config aliases and key auth — the poller runs `ssh -o BatchMode=yes`, so anything that prompts is treated as down.

Federation is read-mostly: remote agents' states show up here, but `add`, `kill`, and layout persistence stay per-host.

---

## Concepts

| Concept | Maps to | Notes |
| --- | --- | --- |
| workspace | tmux **session** | named for a directory's basename, or a custom name |
| agent | tmux **window** running `claude` | the window tab is the agent |
| task | a record file (no tmux object) | the agent's intent + state history; outlives the pane |
| tab | native tmux window tab | no extra concept |
| pane | a PTY | agent owns its window; split (`\|` / `-`) for sidecars |
| fleet | tmux server on socket `agent-fleet` | isolated from daily tmux |

**Task records.** Every agent created through the fleet gets a task record — one file under `~/.cache/agent-fleet/tasks/` holding its intent, directory, agent kind, Claude session id, and a timestamped state history appended by the status hooks. `agent-fleet task "<prompt>"` sets the intent explicitly and starts the agent with the prompt already submitted; plain `add` records the agent's name as the intent. Records outlive the agent pane and survive reboots — restore re-links each one to its respawned pane. Read them with `agent-fleet task ls` / `task show`.

**Status** shows as a glyph — hook-launched agents report it directly, hand-started ones are scraped (see [Status detection](#status-detection)). **Visiting a done agent clears it:** opening it via picker, `Prefix Space`, `Prefix Tab`, or rail click marks it seen and drops it to idle; it returns to done on new output.

---

## Commands

| Command | Description |
| --- | --- |
| `agent-fleet attach [workspace]` | Boot and attach (or switch, if inside). Default when run with no subcommand. |
| `agent-fleet connect <dir\|name> [workspace-name]` (alias `c`) | Create or switch to a workspace. Defaults to `$PWD`; a name overrides the directory basename. Names are sanitized (`:`, `.`, space, `/`, `\|` → `_`). |
| `agent-fleet add [name] [--to <ws>] [--new-workspace <name>] [--cmd <cmd>] [--dir <dir>] [--focus]` | Add an agent window. Defaults: command `$AGENT_FLEET_CMD` (claude), current/first workspace, name after the workspace. Launches with fleet status hooks. `--new-workspace` gives it its own workspace; `--focus` jumps to it (used by `Prefix C`). |
| `agent-fleet task "<prompt>" [--repo <dir>] [--name <name>] [--isolation <rung>] [--focus]` | Spawn an interactive agent from an intent: resolves (or creates) the workspace for the directory, starts a hooked `claude` with the prompt as its argument, and writes a task record. A one-word prompt needs `task -- "<word>"`: a bare word that is not a subcommand exits 2, so a mistyped `task lsit` never spawns an agent. `--isolation` picks the [isolation ladder](#isolation-ladder) rung (`--isolated`/`--no-isolated` are legacy spellings of `worktree`/`host`). Prints `<task-id> <pane-id>`. |
| `agent-fleet task race <N> "<prompt>" [--repo <dir>] [--name <name>] [--isolation <rung>] [--focus]` | Best-of-N: spawn N attempts at one intent, each an isolated worktree task (own branch, pane, record) sharing a race id; the rail, picker and inbox badge them `⑂k/N`. Prints the race id and each `<task-id> <pane-id>`. Needs a git repo; the `host` rung is raised to `worktree`. |
| `agent-fleet task ls` (alias `list`) | List task records with state, `[branch]` (`*` dirty, `^` unmerged), dead panes as `(gone)`, and any orphaned worktrees. |
| `agent-fleet task show <id\|%pane>` | Print a task record (intent, dir, session id, worktree/branch, state history). |
| `agent-fleet task intent <id\|%pane> "<text>"` | Set a task's intent by hand; the inbox titles the row with it and the picker shows it after the tab name (the rail shows only the tab name, which stays short). Renaming a tab (`Prefix T`) updates an adopted agent's placeholder intent automatically. |
| `agent-fleet task adopt [%pane] ["intent"]` | Bring an existing pane into the record loop (intent defaults to the window name). Hooked agents auto-adopt on their first event; adopt covers idle agents and panes from before the record system. |
| `agent-fleet task done\|drop <id\|%pane>` | Mark a task terminal (merged / abandoned) — the gate `clean` requires. |
| `agent-fleet task clean [<id\|%pane>] [--dry-run] [--force] [--keep-branch]` | Reclaim terminal tasks' worktrees and branches. Refuses dirty trees and unmerged branches without `--force` — unreviewed work is never eaten silently. |
| `agent-fleet task history` (alias `agent-fleet history`) | Finished tasks grouped per day (newest first, `n tasks, n merged` headers): outcome (merged / abandoned / pr; `abandoned~` = agent killed without an outcome), duration, total wait time, repo, intent. Reads task records only — survives restarts and reboots. |
| `agent-fleet review --race <rid> [--pick <k\|id>] [--keep-branches]` | Compare a race's attempts side by side (state, branch, commits ahead of the merge-base, diff size, uncommitted work); on a TTY, prompt for the winner. `--pick` decides: the winner gets the atomic finish (merge, close, reclaim), the others are marked abandoned, their panes closed and their worktrees and branches reclaimed. `task history` shows the race as one entry (`⑂N attempts`). |
| `agent-fleet review <id\|%pane> [--diff-only\|--pr\|--merge\|--send <notes>]` | Review a done task's diff (vs its merge-base, `delta` when installed), then act: open a PR from the task branch (records non-terminal state `pr` — mark `done` after it merges), merge locally (marks `merged`, feeding `clean`), or send notes back into the live agent session. No flag: diff + interactive menu. Also `^v` on a done inbox row. |
| `agent-fleet answer <id\|%pane> approve\|deny\|text "<reply>" [--fp <sum>]` | Guarded keystrokes into a **waiting** agent: Enter, Escape, or a typed reply. `--fp` (from `answer <pane> fp`) refuses when the pane changed since the caller looked, so a reply never lands in a prompt nobody saw. `answer --all approve [--yes]` clears every local wait, confirming first. Refusals exit 1, nothing sent. The inbox's `^y`/`^n`/`^t`/`^a` call this. |
| `agent-fleet send <id\|%pane> "<text>" [--op <id>] [--fp <sum>] [--wait <s>] [--idle <s>]` | Deliver a message to an **idle hooked claude or codex** pane and wait for the agent's own consumption receipt (the `UserPromptSubmit` hook, matched by prompt hash and the native turn id). Prints `op=… status=consumed\|turn_ended\|unconfirmed\|mismatch\|busy\|refused`. Intent is journaled under `$XDG_STATE_HOME` and claimed atomically before anything is typed: concurrent retries of one `--op` paste once, a replay reports the outcome and never types again, the same `--op` for another pane or other text is a conflict (exit 2), and an unconfirmed delivery is never resent. Busy agents get nothing (exit 3) so the caller keeps its queue; a session a human typed into within `--idle` seconds (default 2) is refused (`human_active`), and so is a prompt box that already holds typed text (`composer_busy`, read from the screen), rather than merged with; a pane someone is scrolled back in is refused too (`pane_in_mode`). `send --status <op>` re-reads a past delivery. Contract and proof: [docs/runtime-contract.md](docs/runtime-contract.md). |
| `agent-fleet interrupt <id\|%pane>` | Escape a **working hooked claude** pane's current response. Claude emits no event for an interrupt, so this prints `status=sent reason=no_native_receipt` (exit 4) and nothing stronger. Distinct from `answer deny`, `kill`, and `owned … stop`. |
| `agent-fleet events [--since <token:offset>] [--pane %N]` | The runtime event stream (`<epoch> <pane> <kind> …`: session, state, prompt/turn_end receipts, questions, deliveries, interrupts, releases, kills) with a resumable cursor on its last line. Rotated on cold boot; an old cursor gets `status=expired` (exit 6) and a fresh cursor. |
| `agent-fleet capabilities` | `key=value` lines for machine callers: host, state/cache dirs, which receipt channels and owned backends this install really has. |
| `agent-fleet owned --driver <exe>\|--backend fleet launch\|inspect\|answer\|stop` | The owned-worker JSON protocol ([docs/owned-protocol.md](docs/owned-protocol.md)): an external driver, or the bundled Linux backend under `backends/owned/`. |
| `agent-fleet ask-human "<question>"` | For the **agent** to run: push a question into the fleet inbox instead of being scraped into a bare wait. The question becomes the inbox row's text, leads the preview, and rides the notification; the pane stays `wait` even when the asking turn ends, and the question retires when your answer arrives. Hooked-tier agents on host, sandbox, and container rungs (containers call `$AGENT_FLEET_ROOT/bin/agent-fleet ask-human …` — bin rides in read-only). |
| `agent-fleet goto <pane_id>` | Focus a specific agent pane (used by the picker). |
| `agent-fleet back` | Jump to the previously focused pane (`Prefix Tab`); toggles between two. |
| `agent-fleet rename-workspace [<old>] <new>` | Rename a workspace; agents named after it follow. |
| `agent-fleet rename-tab [<session:window>] <new>` | Rename a tab. |
| `agent-fleet pin <ws> [<label>]` / `unpin <ws>` | Put a workspace on the rail's top shelf, titled `<label>`, above a rule. For tools that own a workspace (desk pins `home`); any process can call it. Survives a reboot restore. |
| `agent-fleet move [<target>] --to <ws> [--focus]` (alias `mv`) | Move a tab to another workspace. Target: `%pane`, `<ws>:<window>`, `@window-id`, or the current tab. `--focus` follows it (`Prefix M`). |
| `agent-fleet kill <target> [--wait [s]]` (alias `rm`) | Kill a workspace (`<name>`), window (`<ws>:<window>`), or pane (`%id`). With `--wait`, the target's process trees (pid + start time) and any task container are censused first and polled after the kill: `status=stopped processes=N` only when every one is gone, else `status=unknown alive=…` (exit 4). |
| `agent-fleet list` (alias `ls`) | List workspaces and windows. |
| `agent-fleet pick` | Open the picker (or attach from a bare shell). |
| `agent-fleet hooks-file` | Print the generated Claude settings overlay path. |
| `agent-fleet kimi-hooks [install\|remove\|status]` | Manage the status-hooks block in `~/.kimi/config.toml`. |
| `agent-fleet hermes-hooks [install\|remove\|status]` | Manage the fleet shell-hook entries in `~/.hermes/config.yaml`. Data-anchored (hermes rewrites its config, so no fenced block); inert until you approve each hook in hermes' own consent flow (`hermes hooks list`). |
| `agent-fleet codex-hooks [install\|remove\|status]` | Same for `~/.codex/config.toml` (codex trust-gates hooks — approve once at startup). |
| `agent-fleet opencode-hooks [install\|remove\|status]` | Manage the fleet status plugin at `~/.config/opencode/plugins/agent-fleet.js` (no trust gate — plugins run at startup). |
| `agent-fleet reload` | Re-source the config and respawn the daemon + rails (pick up new code/binds after an upgrade or `git pull`). |
| `agent-fleet theme [name]` | List palettes, or switch live. See [Theming](#theming). |
| `agent-fleet config [path\|edit]` | Show where config lives, or open your overrides (`local.conf`) in `$EDITOR`. |
| `agent-fleet save` / `restore` | Snapshot / rebuild the layout (auto on a timer and on `stop`; restore runs on cold-boot attach). |
| `agent-fleet stop` | Save the layout, then kill the fleet server. |
| `agent-fleet upgrade [--check\|--rollback] [-y]` | Update a managed install. See [Upgrade](#upgrade). |
| `agent-fleet uninstall [-y] [--purge]` | Stop the fleet, unlink the CLI, clear state. Removes a managed install, never a dev checkout; `--purge` also drops the config dir. |
| `agent-fleet --version` | Print the version. |

---

## Keybindings

Prefix is `Ctrl-a`. The fleet runs on its own socket, so no collision with daily tmux.

| Key | Action |
| --- | --- |
| `Prefix o` | Open the picker (fleet/spaces/connect; `Tab` cycles, `^f`/`^s`/`^z` jump). Fleet view lists agents most-urgent-first. |
| `Prefix i` | Open the inbox — every `wait`/`done` agent ranked longest-suffering-first, with the pane's actual question (or the task's diffstat) previewed. `⏎` attaches, `^r` refreshes. |
| `Prefix w` | Quick workspace switch (picker → spaces view) |
| `Prefix f` | Picker → connect view: recent folders + unvisited siblings (git repos first). `Enter` spawns a shell workspace, `^a` with a claude agent, `^r` names it. |
| `Prefix b` | Toggle the sidenav rail |
| `Prefix B` | Focus the rail: `j`/`k` move, `⏎` jumps, `w` waiting only, `/` text filter, `z` folds a workspace, `Esc` back to the work pane. Wheel scrolls the agent list. |
| `Prefix c` | New plain shell window (tmux default) |
| `Prefix C` | Add a Claude agent — menu picks a new tab or a new workspace; starts in the current dir, jumps to it |
| `Prefix g` | Open the desk board (`desk open`; no-op when `desk` is not installed) |
| `Prefix R` | Force-repaint the focused pane (fixes a stale Claude frame) |
| `Prefix ?` | Fleet keymap as a menu — every row also launches its action (tmux's raw dump stays at `:list-keys`) |
| `Prefix Tab` | Jump back to the previously focused agent; toggles between two |
| `Prefix Space` | Triage jump — next agent needing input (`wait`, then `done`), cycling; most urgent first |
| `Prefix L` | Switch to the previous workspace |
| `Prefix M` | Move the current tab to another workspace (a popup picks the destination) |
| `Prefix &` | Close the current tab (even with multiple panes) |
| `Prefix W` / `Prefix T` | Rename the current workspace / tab |
| `Prefix r` | Reload the fleet config |
| `Prefix \|` / `Prefix -` | Split horizontally / vertically (keep cwd) |
| `Prefix h/j/k/l` | Move between panes |
| `Prefix 1`–`9` | Jump to window 1–9 (tmux built-in) |
| Left-click rail row | Focus that agent / workspace |

---

## Status detection

**Hook tier (precise).** Agents from `agent-fleet add` / `Prefix C` run `claude --settings <overlay>`. Claude Code hooks map state: `UserPromptSubmit`/`PreToolUse` → **working**, `Notification` → **wait**, `Stop` → **done**. `SessionStart` writes no status — it records the session id at launch so the agent can be resumed after a reboot even if you never prompted it. The overlay (hooks only) is written to `~/.cache/agent-fleet/hooks-settings.json` and applied per-agent — your global `~/.claude/settings.json` is untouched.

**Hand-typed `claude` is hooked too.** Shell panes start through a launcher (`default-command`) that puts the repo's `shims/` on `PATH`, so `claude`, `claude -r`, `claude --resume`, `claude -c` resolve to a shim that attaches the hooks (and resume-after-reboot). Non-interactive calls (`-p`, `--help`, `--version`) and commands already carrying `--settings` pass through; `AGENT_FLEET_SHIM=0` opts out.

**Kimi and Codex** load hooks only from their global config, so `agent-fleet kimi-hooks` / `codex-hooks` write a removable block there (idempotent, a no-op outside fleet panes). Same event map; codex trust-gates hooks, so approve them once in its startup review. Kimi's block is fenced; codex rewrites its config and appends its own tables at the end, so the codex entries are identified by content and `remove` strips exactly them — codex's trust table and anything you added stay.

**Hermes Agent** (`agent-fleet hermes-hooks`) maps `on_session_start`→identity, `pre_llm_call`/`pre_tool_call`→working, `pre_approval_request`→wait, `on_session_end`→done in `~/.hermes/config.yaml`. No fenced block — hermes re-serializes its config and strips comments, so the entries are identified by their command string (the same string hermes' consent allowlist keys on). Install is inert until you approve each (event, command) pair in hermes' own trust flow: it prompts at the next interactive session, and `hermes hooks list` shows pending/approved. Reboot restore relaunches `hermes --resume <id>`.

**opencode** loads JS plugins rather than shell-command hooks, so `agent-fleet opencode-hooks` installs one small, wholly-owned plugin file at `~/.config/opencode/plugins/agent-fleet.js` (remove = delete, guarded so a file the fleet didn't generate is never touched). Same state map (`chat.message`/`tool.execute.before` → working, `permission.ask` → wait, session idle → done), observe-only on permissions. Note: opencode runs plugins at startup with no trust review — the file is deliberately tiny and readable.

**Scrape tier (approximate).** Hand-started `claude`, `codex`, `opencode`, `kimi`, `hermes`, and cursor's `agent` (shown `cursor`) are detected without hooks — extend with `AGENT_FLEET_AGENT_CMDS`. Tools without hooks (cursor) read `idle` while working. Scraped agents wear a `~` suffix on their kind in the rail (`claude~`), so an off-looking state is attributable to the heuristic tier.

A single daemon (`snapshotd.sh`, one per fleet) polls tmux once a second, resolves states/branches, and writes `fleet.snapshot`. Rails and picker read that snapshot, so the number of rails adds no tmux load.

---

## Notifications

A hooked agent changing to **wait** or **done** fires a notification whose body leads with the **task intent**. Two routes, `AGENT_FLEET_NOTIFY_VIA` picks: **terminal** sends an OSC 777 / OSC 9 notification through tmux to every attached client, so the terminal itself shows it (Ghostty, WezTerm, iTerm2, foot, rxvt; works over SSH; no helper needed; clicking focuses the terminal). **desktop** uses `terminal-notifier` on macOS (clicking jumps to the agent; the plain `osascript` banner isn't clickable) or `notify-send` on Linux (a *Jump to agent* action when the daemon supports actions). The default, `auto`, takes the terminal route when a client with a known terminal is attached and the desktop route otherwise. A client already looking at the agent's pane gets no toast — the pane is the notification (this matters on WezTerm, which toasts even for the focused window). `AGENT_FLEET_NOTIFY_ON=wait` drops the **done** toasts and keeps only the ones that need you (default `wait,done`). Scrape-tier agents don't notify. `AGENT_FLEET_NOTIFY=0` silences.

An agent stuck in **wait** past `AGENT_FLEET_NOTIFY_ESCALATE` seconds re-notifies **once per wait episode** (default 600 — ten minutes; `0` disables; the daemon re-arms when the agent resumes). Inbox rows past the threshold wear a `!` marker.

The fleet also drives a **terminal progress bar** (OSC 9;4 — Ghostty 1.2+, iTerm2, WezTerm): indeterminate while the active window's agent works, red when it needs input, cleared when done. Claude doesn't emit these under tmux, so the daemon synthesizes them from the active window's most-urgent state. `AGENT_FLEET_PROGRESS=0` disables it (daemon restart to change).

---

## Isolation ladder

The end goal is safe autonomy: agents running with minimal permission prompts without risking the host. Each `af task` runs at one of four rungs — each including the previous rungs' guarantees:

| Rung | What it guarantees | What it does NOT |
| --- | --- | --- |
| `host` | Nothing — the agent works in your checkout with your permissions. | Everything. |
| `worktree` | Git isolation: a per-task branch (`af/task/<name>`) + private worktree; parallel tasks can't collide, your checkout stays untouched. | The agent's processes can still write anywhere you can. |
| `sandbox` | worktree + Claude Code's native OS bash sandbox ([Seatbelt on macOS, bubblewrap+socat on Linux](https://code.claude.com/docs/en/sandboxing)): filesystem writes scoped to the task's worktree, sandboxed bash auto-allowed — fewer prompts, kernel-enforced boundaries. If the sandbox can't start, claude refuses visibly (`failIfUnavailable`) rather than silently running unsandboxed. | Network egress is not restricted; claude-only (other agent kinds degrade to `worktree` with a note). |
| `container` | The agent runs interactively inside Docker — the pane holds the container's PTY. Detection per repo: `.devcontainer/devcontainer.json` + the devcontainer CLI when present (the repo's config owns its guarantees), else the default hardened image `af-default` (built from `docker/` on first use: Claude Code + iptables **default-deny egress**, allowlist documented in `docker/init-firewall.sh` — Anthropic APIs, npm, github, sentry). Worktree, parent `.git` (the git handback — commits land on the host branch instantly), fleet cache, scripts, and `~/.claude` are mounted at identical host paths; `CLAUDE_CODE_OAUTH_TOKEN` passes through. Container stops when the task is marked terminal. | Requires docker (degrades to `sandbox` with a note). Reboot restore re-links containers in #13 (until then a container task restores as a shell — never silently as an unboxed host agent). |

**Choosing a rung** (first match wins): `--isolation <rung>` per call → `AGENT_FLEET_ISOLATION` env → `isolation <rung>` line in `<repo>/.agent-fleet` (check it in to set a repo policy) → one-word `~/.config/agent-fleet/isolation` (global default) → `host`. Legacy spellings still work: `--isolated` = worktree, `--no-isolated` = host, `AGENT_FLEET_TASK_ISOLATED=1` defaults to worktree.

**Degrading is always visible**: missing bubblewrap/socat or a non-claude agent drop the task one rung down with a note on stderr; a non-git dir drops `worktree` to `host`, while a `sandbox` task keeps its rung (sandboxed, scoped to the shared checkout). The task record's `isolation` line always carries the rung that actually ran. The rail, picker, and inbox show it as a `wt` / `sbx` / `ctr` suffix. The sandbox settings are a per-task `--settings` overlay — your global `~/.claude/settings.json` is never touched.

---

## Persistence (survives reboot)

tmux is in-memory, so a reboot ends the fleet. agent-fleet saves the layout to `~/.cache/agent-fleet/<socket>/fleet.state` and rebuilds it on the next attach.

**Restored** — sessions, tabs (names + order), the exact split layout, each pane's working directory. Hooked agents come back **resumed**: the fleet records each agent's session id and kind and relaunches `claude --resume <id>`, `kimi --session <id>`, or `codex resume <id>`. This covers `add` / `Prefix C`, hand-typed `claude` / `claude -r`, and hand-typed `kimi` / `codex`.

The id is recorded at launch (`SessionStart`), so an agent you opened but never prompted still resumes. If the id is missing anyway, the agent comes back **fresh** in that dir — a new conversation, not a shell. Scrape-tier agents (hand-started, hooks never fired) are saved under their detected kind, so they come back fresh too; a scrape-tier codex resumes the newest thread codex itself recorded for that dir.

**Not restored** — other programs and non-agent panes come back as shells in the right dir; a failed/expired resume also falls back to a shell. `AGENT_FLEET_RESTORE_AGENTS=0` restores everything as shells.

**When** — saved every `AGENT_FLEET_SAVE_INTERVAL` daemon ticks (≈15s), on `stop`, and on `save`; restored automatically on `attach` after a stop, or manually via `restore`. To boot at login, run `agent-fleet attach` from your shell profile or a launchd/systemd unit.

**Socket-scoped** — the cache dir (and this state file with it) is scoped per socket, and the state file also records the socket it was saved on as a second, in-band check; restore refuses to rebuild it anywhere else. Without this a throwaway `AGENT_FLEET_SOCKET=scratch agent-fleet attach` would clone the live fleet and `--resume` every agent a second time — two processes appending to one transcript. If you deliberately renamed your socket, `AGENT_FLEET_RESTORE_ANY_SOCKET=1 agent-fleet restore` moves the layout over.

---

## Environment variables

| Variable | Default | Purpose |
| --- | --- | --- |
| `AGENT_FLEET_CONF` | `<repo>/conf/agent-fleet.conf` | Base tmux config passed to every `tmux -f` |
| `AGENT_FLEET_SOCKET` | `agent-fleet` | tmux socket name (server isolation) |
| `AGENT_FLEET_CMD` | `claude` | Default command for `add`; hooks attach only when it's `claude` |
| `AGENT_FLEET_ISOLATION` | unset | Default [isolation ladder](#isolation-ladder) rung for `task` (`host`/`worktree`/`sandbox`/`container`); beaten by `--isolation`, beats the repo/global config files |
| `AGENT_FLEET_TASK_ISOLATED` | unset | Legacy: `1` makes `task` default to worktree isolation (per-task branch + worktree under `~/.local/state/agent-fleet/worktrees/`); `--no-isolated` overrides per call |
| `AGENT_FLEET_THEME` | unset | One-shot palette override — see [Theming](#theming) |
| `AGENT_FLEET_AGENT_CMDS` | `claude codex opencode agent kimi hermes` | Commands recognized as agents when scraping (space-separated) |
| `AGENT_FLEET_HOME_SESSION` | `home` | Placeholder session created on first boot |
| `AGENT_FLEET_NOTIFY` | `1` | Notifications on state change (`0` disables) |
| `AGENT_FLEET_NOTIFY_VIA` | `auto` | `terminal` (OSC 777/9 through tmux to attached clients), `desktop` (`terminal-notifier` / `osascript` / `notify-send`), or `auto`: terminal when a known terminal is attached, else desktop |
| `AGENT_FLEET_NOTIFY_ON` | `wait,done` | Which states notify; `wait` alone silences every "finished" toast |
| `AGENT_FLEET_NOTIFY_ESCALATE` | `600` | Seconds in `wait` before a one-per-episode re-notification and the inbox `!` marker (`0` disables; daemon restart to change) |
| `AGENT_FLEET_PROGRESS` | `1` | Terminal progress bar (`0` disables; read at daemon start) |
| `AGENT_FLEET_SHIM` | `1` | Put the claude shim on shell panes' `PATH` (`0` opts out) |
| `AGENT_FLEET_PROJECT_ROOTS` | auto | Colon-separated dirs whose children the connect view lists |
| `AGENT_FLEET_SIDENAV_WIDTH` | `30` | Rail width in columns |
| `AGENT_FLEET_SIDENAV_MAX_ROWS` | pane height | Overrides the rail's usable lines for the `+N more` overflow cap (mainly for tests) |
| `AGENT_FLEET_SIDENAV_REFRESH` | `2` | Rail idle redraw interval (seconds) |
| `AGENT_FLEET_SIDENAV_TICK` | `0.1` | Rail spinner frame interval (seconds) |
| `AGENT_FLEET_SNAP_INTERVAL` | `1` | Snapshot daemon poll interval (seconds) |
| `AGENT_FLEET_SAVE_INTERVAL` | `15` | Layout auto-save cadence, in daemon ticks |
| `AGENT_FLEET_RESTORE_AGENTS` | `1` | Relaunch hooked agents on restore (`0` = shells) |
| `AGENT_FLEET_RESTORE_STAGGER` | `0.5` | Seconds between agent relaunches on restore (`0` = all at once); failures land in `restore.log` in the cache dir |
| `AGENT_FLEET_RESTORE_ANY_SOCKET` | `0` | Allow restoring a layout saved on a different socket |
| `AGENT_FLEET_REMOTES` | unset | Federated hosts, space/comma separated — overrides `~/.config/agent-fleet/remotes` |
| `AGENT_FLEET_REMOTE_INTERVAL` | `3` | Seconds between polls of each federated host |
| `AGENT_FLEET_SSH_CMD` | `ssh` | Command used to reach federated hosts (test seam) |
| `AGENT_FLEET_GIT_TTL` | `30` | Cached git-branch freshness (seconds) |
| `TMUX_BIN` | `tmux` | tmux binary used by the CLI and scripts |
| `DOCKER_BIN` | `docker` | docker binary for the container rung, forwarded into restored panes (whose login shell re-resolves a bare name). Whitespace or shell metacharacters are refused |
| `DEVCONTAINER_BIN` | `devcontainer` | devcontainer CLI for a repo with a `devcontainer.json`; same guard |

Runtime state lives under `${XDG_CACHE_HOME:-$HOME/.cache}/agent-fleet/<socket>` (per-socket, so two fleets on different `AGENT_FLEET_SOCKET`s never share or corrupt each other's records); `theme.conf` alone stays at the shared parent. The tmux option `@fleet-sidenav-auto` (default `on`) auto-opens the rail on new windows/attach; set `off` to opt out (`Prefix b` still toggles).

### Theming

One palette drives everything — status bar, rail, picker, borders, glyphs. Switch live:

```sh
agent-fleet theme                    # list presets (current marked *)
agent-fleet theme catppuccin-mocha   # switch + persist, no restart
```

The choice is stored in `~/.config/agent-fleet/theme`; `AGENT_FLEET_THEME` overrides it for one invocation. `agent-fleet theme` lists every preset. The eight hand-tuned ones:

| Preset | Look |
| --- | --- |
| `tokyo-night` | Default — soft dark blue |
| `catppuccin-mocha` | Warm pastel dark |
| `gruvbox` | Retro warm contrast |
| `nord` | Cool arctic blue |
| `rose-pine` | Muted rose/violet |
| `dracula` | High-contrast purple |
| `everforest` | Green forest, low contrast |
| `kanagawa` | Ink-wash Japanese |

The rest are imported from [iTerm2-Color-Schemes](https://github.com/mbadolato/iTerm2-Color-Schemes) (ayu, sonokai, nightfox, solarized-dark, one-dark, …). Each preset is nine hex slots in `conf/themes/<name>.sh`; copy one, or run `scripts/gen-theme.sh "<Ghostty Theme Name>"` to generate one. Unknown names fall back to `tokyo-night`.

### Personal layer

If `~/.config/agent-fleet/local.conf` exists, the base config sources it last (after the theme) — drop keybinds, style tweaks, or `set -g @fleet-sidenav-auto off` there without editing the repo. `agent-fleet config edit` opens it (scaffolding a template the first time); `agent-fleet config path` shows where every config file lives.

```tmux
# ~/.config/agent-fleet/local.conf
set -g @fleet-sidenav-auto off
set -g status-style "bg=#222436,fg=#c8d3f5"
```

---

## Uninstall

```sh
agent-fleet uninstall            # stop the fleet, unlink the CLI, clear ~/.cache state
agent-fleet uninstall --purge    # also remove ~/.config/agent-fleet (theme + local.conf)
```

Removes a managed install (`~/.local/share/agent-fleet`); a dev checkout is left in place. Confirms first unless `-y`. For a Nix install, use `nix profile remove`.

---

## Troubleshooting

- **`Prefix o` does nothing** — needs tmux ≥ 3.2 (`display-popup`). Check `tmux -V`.
- **Rail pane says `bin/afui is missing`** — the native UI binary is not built: `make ui` in a checkout (Go 1.24+), or `agent-fleet upgrade` to a tagged release; then `agent-fleet reload`.
- **Config changes don't take effect** — tmux reads config at server start. `Prefix r`, or `agent-fleet reload`.
- **Agent status never updates** — launch via `agent-fleet add` to wire hooks; hand-started `claude` uses the scrape fallback (less precise).

---

## Testing

```sh
make ui && tests/run-all.sh
```

Runs the integration suite (status tiers, layout persistence, multi-reboot resume, kimi/codex hooks, CLI matching, snapshot staleness, theme presets, and the rail, picker and inbox driven through tmux — so `bin/afui` must be built first). Every `tests/t-*.sh` is standalone. `make ui-test` vets, format-checks and tests the Go module under `ui/`.

---

## License

MIT. See [LICENSE](./LICENSE).
