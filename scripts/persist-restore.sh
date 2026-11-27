#!/usr/bin/env bash
# persist-restore.sh — rebuild the fleet from a restore file (see persist-save.sh).
#
# Recreates sessions, windows (name + exact split layout) and panes in their
# saved cwds, then re-renders the left rail per window. The sidenav auto-hook
# is suppressed during the rebuild (via a throwaway scratch session that absorbs
# the first-window race) so it can't add duplicate rails. Hooked agents are
# relaunched by recorded kind — `claude --resume <id>` / `kimi --session <id>` /
# `opencode --session <id>` when a session id was saved, else a FRESH agent in
# the saved dir. A failed/expired resume drops to a shell; every non-agent pane
# returns as a shell in its dir.
#
# Called by ensure_server on a cold boot and by `agent-fleet restore`. Exits
# non-zero (leaving the caller to create a fresh session) when there's nothing
# to restore, or when the state belongs to another tmux socket.
# Fields are TAB-separated with every field forced non-empty — see
# persist-save.sh for why (tmux escapes control-char delimiters in -F output;
# read collapses runs of whitespace IFS).

set -uo pipefail

SOCK="${AGENT_FLEET_SOCKET:-agent-fleet}"
ROOT="${AGENT_FLEET_ROOT:?AGENT_FLEET_ROOT not set}"
CONF="${AGENT_FLEET_CONF:-$ROOT/conf/agent-fleet.conf}"
export AGENT_FLEET_CONF="$CONF"   # the conf's Prefix r reload expands this at parse time
# Render the palette's tmux side before booting — the conf sources
# $AGENT_FLEET_THEME_CONF (exported by theme.sh) at parse time.
source "$ROOT/scripts/theme.sh"
theme_write_conf
# shellcheck source=cache.sh
source "$ROOT/scripts/cache.sh"
source "$ROOT/scripts/overlay.sh"
CACHE="$AF_CACHE_DIR"
STATE="$CACHE/fleet.state"
US=$'\t'   # matches persist-save; every field is non-empty so tab won't collapse
RESTORE_AGENTS="${AGENT_FLEET_RESTORE_AGENTS:-1}"   # relaunch claude with --resume
# Pause between agent relaunches. A cold boot that forks every agent at once
# (each spawning its shell, hooks and MCP servers) starved tmux of forks and
# left a rail pane with pane_pid -1; spreading the launches keeps the burst
# below what the machine can absorb. 0 disables (tests).
RESTORE_STAGGER="${AGENT_FLEET_RESTORE_STAGGER:-0.5}"
RLOG="$CACHE/restore.log"
OVERLAY="$CACHE/hooks-settings.json"                # status-hooks settings overlay

[[ -f "$STATE" ]] || exit 1
tx() { "${TMUX_BIN:-tmux}" -L "$SOCK" "$@"; }
# respawn <pane> <cmd> — respawn-pane -k, keeping tmux's error (e.g. "fork
# failed") in restore.log instead of dropping it, so a pane left without a
# process is diagnosable. Returns tmux's status.
respawn() {
  local out
  if out="$(tx respawn-pane -k -t "$1" "$2" 2>&1)"; then return 0; fi
  printf '%(%F %T)T respawn %s: %s\n' -1 "$1" "${out:-failed}" >> "$RLOG" 2>/dev/null
  return 1
}
# codex_session_for_dir <cwd> — the newest codex thread a user started in that
# dir, from the rollout files codex keeps (filename ends in the thread id, the
# first line names the cwd — within its first few hundred bytes in every codex
# version seen, hence the 4 KiB read). Subagent threads are skipped: resuming
# one would detach it from its parent. Ids already handed to another pane this
# run (SIDS_TAKEN) are skipped too: two panes in one dir must not both append
# to the same thread. Empty when nothing matches.
codex_session_for_dir() {
  local f head
  while IFS= read -r f; do
    [[ -n "$f" ]] || continue
    head="$(head -c 4096 "$f" 2>/dev/null)"
    [[ "$head" == *"\"cwd\":\"$1\""* ]] || continue
    [[ "$head" == *'"subagent"'* ]] && continue
    f="${f##*/rollout-}"; f="${f%.jsonl}"; f="${f:20}"   # past "YYYY-MM-DDTHH-MM-SS-"
    [[ "$SIDS_TAKEN" == *" $f "* ]] && continue
    printf '%s' "$f"
    return
  done < <(ls -t "$HOME"/.codex/sessions/*/*/*/rollout-*.jsonl 2>/dev/null)
}

# The cache dir is socket-scoped (cache.sh), so this state file already lives
# under the socket that saved it — but this in-band check stays as a second
# guard (e.g. AF_CACHE_ROOT copied/shared some other way would otherwise
# rebuild the whole fleet a second time and `claude --resume` every agent
# twice — two processes appending to one transcript). Only rebuild onto the
# socket that saved the state; state files predating the S record carry no
# socket and are restored as before.
state_sock="$(awk -F"$US" '$1=="S"{print $2; exit}' "$STATE" 2>/dev/null)"
if [[ -n "$state_sock" && "$state_sock" != "$SOCK" \
      && "${AGENT_FLEET_RESTORE_ANY_SOCKET:-0}" != "1" ]]; then
  echo "persist-restore: saved state belongs to socket '$state_sock', not '$SOCK' — refusing." >&2
  echo "                 set AGENT_FLEET_RESTORE_ANY_SOCKET=1 to rebuild it here anyway." >&2
  exit 3
fi

# Concurrent cold boots (several terminal tabs each running `agent-fleet
# attach` after a reboot) must not race the rebuild: the loser used to fail its
# scratch-session creation and boot a stray home session — or attach
# mid-restore and resize the half-built layout. One restorer holds the lock;
# the others wait for it and adopt its outcome.
RLOCK="$CACHE/restore.lock"
if ! mkdir "$RLOCK" 2>/dev/null; then
  hp="$(cat "$RLOCK/pid" 2>/dev/null)"
  lk_m="$(stat -c %Y "$RLOCK" 2>/dev/null || stat -f %m "$RLOCK" 2>/dev/null || echo 0)"
  printf -v now_s '%(%s)T' -1
  live_holder=0
  if [[ -n "$hp" ]] && kill -0 "$hp" 2>/dev/null; then live_holder=1
  elif (( now_s - lk_m < 120 )); then live_holder=1   # pid not written yet — grace
  fi
  if (( live_holder )); then
    for _ in $(seq 1 150); do [[ -d "$RLOCK" ]] || break; sleep 0.2; done
    tx list-sessions >/dev/null 2>&1 && exit 0        # peer restored it
    exit 1
  fi
  rm -rf "$RLOCK" 2>/dev/null; mkdir "$RLOCK" 2>/dev/null || exit 1   # stale takeover
fi
echo $$ > "$RLOCK/pid"
trap 'rm -rf "$RLOCK" 2>/dev/null' EXIT
trap 'rm -rf "$RLOCK" 2>/dev/null; exit 129' INT TERM HUP

# --- parse the state file ---------------------------------------------------
declare -A WLAYOUT WNAME WACTIVE   # key: session US widx
declare -A PANES                   # key: session US widx -> "pidx US rail US cwd\n"...
declare -A SEEN PIN
sess_order=(); attached=""
while IFS="$US" read -r kind f2 f3 f4 f5 f6 f7 f8 f9 f10 _; do
  case "$kind" in
    A) attached="$f2" ;;
    N) PIN["$f2"]="$f3" ;;
    W) WLAYOUT["$f2$US$f3"]="$f5"; WNAME["$f2$US$f3"]="$f6"; WACTIVE["$f2$US$f3"]="$f4"
       [[ -z "${SEEN[$f2]:-}" ]] && { SEEN[$f2]=1; sess_order+=("$f2"); } ;;
    # pidx, sidenav, session, cwd, agent kind, task id (f9/f10 empty in older
    # state files — kind resolves to claude at relaunch below, task to none)
    P) PANES["$f2$US$f3"]+="$f4$US$f5$US$f7$US$f8$US${f9:--}$US${f10:--}"$'\n' ;;
  esac
done < "$STATE"
(( ${#sess_order[@]} )) || exit 1
# Every recorded session id, so a guessed id (codex_session_for_dir) can never
# double up a thread some hooked pane resumes by record — whatever the order.
SIDS_TAKEN=" "
while IFS="$US" read -r kind _ _ _ _ _ f7 _; do
  [[ "$kind" == "P" && -n "$f7" && "$f7" != "-" ]] && SIDS_TAKEN+="$f7 "
done < "$STATE"

# A fresh server reuses pane ids from %0, so every per-pane state file from the
# previous boot is stale — and a stale .session gate file would permanently
# block the hook from capturing the new claude session id (gc only prunes files
# for DEAD panes; recycled ids look live). Purge before any id is reused.
rm -f "$CACHE/panes/"*.status "$CACHE/panes/"*.ackdone "$CACHE/panes/"*.session "$CACHE/panes/"*.task "$CACHE/panes/"*.question "$CACHE/panes/"*.turns 2>/dev/null || true
[[ -f "$CACHE/events.log" ]] && mv -f "$CACHE/events.log" "$CACHE/events.log.1" 2>/dev/null || true

# --- start the server (loads conf: hooks + rail-auto), then suppress the auto
#     rail. The scratch session takes the first-window auto-rail so our rebuilt
#     windows stay under our control; it's removed at the end. --------------
# A server killed a moment ago can still be on the socket (tmux 3.6 on Linux
# returns from kill-server before the socket is unlinked): the client then
# connects to it and gets "server exited" instead of starting a fresh one.
# Retry briefly rather than give up the whole rebuild.
for _ in 1 2 3 4 5 6 7 8 9 10; do
  "${TMUX_BIN:-tmux}" -L "$SOCK" -f "$CONF" new-session -d -s "__af_restore__" -x 220 -y 50 2>/dev/null && break
  sleep 0.2
done
tx has-session -t "__af_restore__" 2>/dev/null || exit 1
# Remember the user's effective auto-rail setting (conf + local.conf just
# loaded) so we can put it back afterwards instead of clobbering an opt-out.
prev_auto="$(tx show-option -gqv @fleet-sidenav-auto 2>/dev/null)"
tx set-option -g @fleet-sidenav-auto off 2>/dev/null || true
tx set-environment -g AGENT_FLEET_ROOT "$ROOT" 2>/dev/null || true
tx set-environment -g AGENT_FLEET_SOCKET "$SOCK" 2>/dev/null || true

rail_cmd="exec env AGENT_FLEET_SOCKET='$SOCK' AGENT_FLEET_ROOT='$ROOT' '$ROOT/scripts/rail-launch.sh'"

for s in "${sess_order[@]}"; do
  # The scratch name is reserved; a real session that somehow carries it can't
  # be rebuilt — say so instead of silently dropping it.
  [[ "$s" == "__af_restore__" ]] && { echo "persist-restore: skipping reserved session name __af_restore__" >&2; continue; }

  # window indexes for this session, sorted numerically
  widxs=()
  for key in "${!WLAYOUT[@]}"; do [[ "$key" == "$s$US"* ]] && widxs+=("${key#*"$US"}"); done
  widxs_sorted=(); while IFS= read -r x; do [[ -n "$x" ]] && widxs_sorted+=("$x"); done \
    < <(printf '%s\n' "${widxs[@]}" | sort -n)

  first=1; active_win=""
  for widx in "${widxs_sorted[@]}"; do
    wk="$s$US$widx"
    layout="${WLAYOUT[$wk]}"; wname="${WNAME[$wk]}"; wact="${WACTIVE[$wk]:-0}"

    # panes sorted by pane index; parallel arrays: cwd, agent session, rail
    # flag, agent kind, task id
    cwds=(); sids=(); rails=(); kinds=(); tasks=(); while IFS="$US" read -r pidx prail psid pcwd pkind ptask; do
      [[ -z "$pidx" ]] && continue
      cwds+=("$pcwd"); sids+=("$psid"); rails+=("$prail"); kinds+=("${pkind:--}"); tasks+=("${ptask:--}")
    done < <(printf '%s' "${PANES[$wk]:-}" | sort -t"$US" -k1,1n)
    (( ${#cwds[@]} )) || continue

    # create the window with pane 1, then split to the saved pane count
    if (( first )); then
      # Size the detached session from the saved layout ("csum,WxH,…"): at the
      # default 80x24, repeated splits run out of rows and ~6+-pane windows
      # silently lose panes before select-layout can reproduce the geometry.
      dims="${layout#*,}"; dims="${dims%%,*}"
      dim_w="${dims%x*}"; dim_h="${dims#*x}"
      [[ "$dim_w" =~ ^[0-9]+$ && "$dim_h" =~ ^[0-9]+$ ]] || { dim_w=220; dim_h=50; }
      win_id="$(tx new-session -d -P -F '#{window_id}' -s "$s" -n "$wname" -c "${cwds[0]}" -x "$dim_w" -y "$dim_h" 2>/dev/null)"
      first=0
    else
      win_id="$(tx new-window -d -P -F '#{window_id}' -t "$s:" -n "$wname" -c "${cwds[0]}" 2>/dev/null)"
    fi
    [[ -n "$win_id" ]] || continue
    i=1
    while (( i < ${#cwds[@]} )); do
      tx split-window -d -t "$win_id" -c "${cwds[$i]}" 2>/dev/null || true
      # Rebalance after every split: repeatedly splitting the same active pane
      # halves it into oblivion (50 rows → 5 splits max); tiled keeps capacity
      # proportional to the window area. The exact saved layout is applied below.
      tx select-layout -t "$win_id" tiled 2>/dev/null || true
      i=$(( i + 1 ))
    done

    # reproduce the exact geometry (rail slot included)
    tx select-layout -t "$win_id" "$layout" 2>/dev/null || true

    # Re-render the rail into the pane that WAS the rail — identified by the
    # saved P-record flag, not by geometry. Panes were created in sorted
    # saved-index order and tmux lists them in index order, so position k maps
    # 1:1. The old geometry match (left=0, width==30, full height) silently
    # failed whenever a client attached mid-restore and scaled the layout,
    # leaving a bare shell (cwd = wherever the rail was spawned from, usually
    # the fleet repo) sitting where the rail should be — and without the
    # @fleet-sidenav flag, the ensure hook could never self-heal it.
    pane_ids=(); while IFS= read -r p; do [[ -n "$p" ]] && pane_ids+=("$p"); done \
      < <(tx list-panes -t "$win_id" -F '#{pane_id}' 2>/dev/null)
    railp=""
    for (( k = 0; k < ${#rails[@]} && k < ${#pane_ids[@]}; k++ )); do
      [[ "${rails[$k]}" == "1" ]] && { railp="${pane_ids[$k]}"; break; }
    done
    # Tag the pane as a rail only once the rail is running: a tagged pane with
    # no process (pane_pid -1) is what the focus hook would otherwise signal.
    if [[ -n "$railp" ]] && respawn "$railp" "$rail_cmd"; then
      tx set-option -p -t "$railp" @fleet-sidenav 1 2>/dev/null || true
      tx set-option -p -t "$railp" remain-on-exit off 2>/dev/null || true
    fi

    # Relaunch agents into live work panes, matched by cwd (fallback: any unused
    # work pane). Resume by saved id, or start fresh when the id is missing; a
    # failed/expired resume drops to a shell so the pane survives.
    if [[ "$RESTORE_AGENTS" == "1" ]]; then
      work_ids=(); work_cwds=()
      while IFS='|' read -r pid pr pcwd2; do
        [[ "$pr" == "1" ]] && continue
        work_ids+=("$pid"); work_cwds+=("$pcwd2")
      done < <(tx list-panes -t "$win_id" -F '#{pane_id}|#{?@fleet-sidenav,1,0}|#{pane_current_path}' 2>/dev/null)
      used=" "; j=0
      while (( j < ${#sids[@]} )); do
        sid="${sids[$j]}"; scwd="${cwds[$j]}"; skind="${kinds[$j]:--}"; stask="${tasks[$j]:--}"; j=$(( j + 1 ))
        has_sid=1; [[ "$sid" == "-" || -z "$sid" ]] && has_sid=0
        # The id lands inside a shell-parsed relaunch string; every supported
        # CLI mints ids from [A-Za-z0-9._-] (hermes: [0-9a-f_]), and hermes'
        # upstream explicitly does NOT validate ids arriving via its API
        # server — an out-of-charset id starts the agent fresh instead.
        [[ "$sid" == *[!A-Za-z0-9._-]* ]] && has_sid=0
        # A pane with no saved session-id is only relaunched when it WAS an
        # agent of a kind we know how to start — then it starts fresh (below).
        # A plain shell pane (kind '-' and no id) stays a shell.
        if (( ! has_sid )); then
          case "$skind" in claude|kimi|codex|opencode|hermes) : ;; *) continue ;; esac
        fi
        # Pre-kind state files carry no kind; every hooked agent then was claude.
        [[ "$skind" == "-" || -z "$skind" ]] && skind="claude"
        chosen=""; k=0
        while (( k < ${#work_ids[@]} )); do
          [[ "${work_cwds[$k]}" == "$scwd" && "$used" != *" ${work_ids[$k]} "* ]] && { chosen="${work_ids[$k]}"; break; }
          k=$(( k + 1 ))
        done
        if [[ -z "$chosen" ]]; then
          k=0; while (( k < ${#work_ids[@]} )); do
            [[ "$used" != *" ${work_ids[$k]} "* ]] && { chosen="${work_ids[$k]}"; break; }; k=$(( k + 1 ))
          done
        fi
        [[ -z "$chosen" ]] && continue
        used+="$chosen "
        # Relaunch command by kind: resume the saved session when we have an id,
        # otherwise start the agent FRESH in the saved dir (better than a shell).
        # kimi/codex hooks are install-wide, so their fresh form takes no flag.
        case "$skind" in
          kimi)     (( has_sid )) && rc="kimi --session $sid" || rc="kimi" ;;
          codex)    # No hook-recorded id (scrape tier): codex's own rollouts
                    # name the thread's cwd, so the newest user thread started
                    # in this dir is the best guess — better than a fresh codex.
                    # Same charset gate as a recorded id: it lands in $rc.
                    if (( ! has_sid )); then
                      sid="$(codex_session_for_dir "$scwd")"
                      if [[ -n "$sid" && "$sid" != *[!A-Za-z0-9._-]* ]]; then has_sid=1; SIDS_TAKEN+="$sid "; fi
                    fi
                    (( has_sid )) && rc="codex resume $sid"   || rc="codex" ;;
          opencode) (( has_sid )) && rc="opencode --session $sid" || rc="opencode" ;;
          hermes)   (( has_sid )) && rc="hermes --resume $sid" || rc="hermes" ;;
          *)     (( has_sid )) && rc="claude --resume $sid" || rc="claude"
                 # Sandbox-rung task: relaunch with ITS overlay (hooks +
                 # sandbox superset) so a reboot never quietly drops the rung.
                 # A purged cache REGENERATES the overlay from the record (the
                 # record's dir line is the sandboxed root) — falling back to
                 # the hooks overlay would relaunch unsandboxed while the
                 # record and the rail's sbx badge keep claiming the rung.
                 sbf=""
                 if [[ -n "$stask" && "$stask" != "-" ]]; then
                   sbf="$(awk '$1=="sandboxfile"{sub(/^sandboxfile /,""); print; exit}' "$CACHE/tasks/$stask" 2>/dev/null || true)"
                 fi
                 if [[ -n "$sbf" && ! -f "$sbf" ]]; then
                   sbroot="$(awk '$1=="dir"{sub(/^dir /,""); print; exit}' "$CACHE/tasks/$stask" 2>/dev/null || true)"
                   if [[ -n "$sbroot" ]]; then
                     mkdir -p "$(dirname "$sbf")" 2>/dev/null || true
                     overlay_write_sandbox "$sbf" "$ROOT/scripts/agent-status-hook.sh" "$SOCK" "$sbroot" 2>/dev/null || sbf=""
                   else
                     sbf=""
                   fi
                 fi
                 if [[ -n "$sbf" && -f "$sbf" ]]; then rc="$rc --settings $(printf '%q' "$sbf")"
                 elif [[ -f "$OVERLAY" ]]; then rc="$rc --settings $(printf '%q' "$OVERLAY")"
                 fi ;;
        esac
        # Container-rung task: relaunching claude on the HOST would
        # silently drop the container boundary the record still claims. Route
        # through the CLI's resume shim instead — it rebuilds the container
        # command from the record (resuming the captured session) and execs
        # it, or degrades to a shell with a visible note if docker is gone.
        riso=""
        if [[ -n "$stask" && "$stask" != "-" ]]; then
          riso="$(awk '$1=="isolation"{print $2; exit}' "$CACHE/tasks/$stask" 2>/dev/null || true)"
        fi
        if [[ "$riso" == "container" ]]; then
          # The pane below runs `bash -lc`, whose login PATH reorders, so a
          # caller-pinned container CLI rides in the command itself.
          rc="env AGENT_FLEET_SOCKET=$(printf '%q' "$SOCK")"
          [[ -n "${DOCKER_BIN:-}" ]] && rc="$rc DOCKER_BIN=$(printf '%q' "$DOCKER_BIN")"
          [[ -n "${DEVCONTAINER_BIN:-}" ]] && rc="$rc DEVCONTAINER_BIN=$(printf '%q' "$DEVCONTAINER_BIN")"
          rc="$rc $(printf '%q' "$ROOT/bin/agent-fleet") _container-resume $(printf '%q' "$stask")"
        fi
        tx set-option -p -t "$chosen" @fleet-agent-kind "$skind" 2>/dev/null || true
        tx set-option -w -t "$chosen" @fleet-agent "$skind" 2>/dev/null || true
        # Re-link the task record to the pane's NEW id (pane ids restart at %0
        # on a fresh server): re-tag the option, re-arm the pointer file, and
        # rewrite the record's `pane` line so id<->pane stays resolvable.
        if [[ -n "$stask" && "$stask" != "-" && -f "$CACHE/tasks/$stask" ]]; then
          tx set-option -p -t "$chosen" @fleet-task "$stask" 2>/dev/null || true
          mkdir -p "$CACHE/panes" 2>/dev/null || true
          printf '%s\n' "$stask" > "$CACHE/panes/$chosen.task" 2>/dev/null || true
          # shellcheck disable=SC2015 # write-then-swap idiom: mv failing must still clean up the temp
          { grep -v '^pane ' "$CACHE/tasks/$stask" 2>/dev/null; printf 'pane %s\n' "$chosen"; } > "$CACHE/tasks/$stask.tmp.$$" \
            && mv "$CACHE/tasks/$stask.tmp.$$" "$CACHE/tasks/$stask" 2>/dev/null \
            || rm -f "$CACHE/tasks/$stask.tmp.$$" 2>/dev/null
          # A relaunched agent is parked at its prompt, whatever it was doing at
          # the last save — log the discontinuity (deduped) so `task ls` doesn't
          # keep presenting a pre-reboot 'working' as current.
          last_state="$(grep '^state ' "$CACHE/tasks/$stask" 2>/dev/null | tail -1)"
          if [[ "$last_state" != "state idle "* ]]; then
            printf -v now_ts '%(%s)T' -1
            printf 'state idle %s\n' "$now_ts" >> "$CACHE/tasks/$stask" 2>/dev/null || true
          fi
        fi
        if (( has_sid )); then
          # Re-arm persistence for the NEXT reboot: without these, the next
          # auto-save (~15s away) records '-' for this pane and the resumed
          # session id is lost. --resume keeps the same session id, so the gate
          # file is correct, not stale.
          tx set-option -p -t "$chosen" @fleet-session "$sid" 2>/dev/null || true
          mkdir -p "$CACHE/panes" 2>/dev/null || true
          printf '%s\n' "$sid" > "$CACHE/panes/$chosen.session" 2>/dev/null || true
          # A failed resume (deleted/expired session) drops to a shell; clearing
          # the gate + option lets a manually-started claude capture its new id
          # instead of every future save retrying the dead sid. The task pointer
          # and @fleet-task go too: a NEW agent started in the surviving shell
          # must not append its history and session id into the old task's
          # record (and the next auto-save must not re-bind the old tid to it).
          fb="rm -f $(printf '%q' "$CACHE/panes/$chosen.session") $(printf '%q' "$CACHE/panes/$chosen.task") 2>/dev/null; $(printf '%q' "${TMUX_BIN:-tmux}") -L $(printf '%q' "$SOCK") set-option -p -u @fleet-session 2>/dev/null; $(printf '%q' "${TMUX_BIN:-tmux}") -L $(printf '%q' "$SOCK") set-option -p -u @fleet-task 2>/dev/null; exec bash -i"
        else
          # Fresh agent: no id yet. Leave @fleet-session unset (clear any stale
          # gate) so the hook captures the new session's id on its first event.
          tx set-option -p -t "$chosen" -u @fleet-session 2>/dev/null || true
          rm -f "$CACHE/panes/$chosen.session" 2>/dev/null || true
          fb="exec bash -i"
        fi
        # Same exit semantics as the launch (cmd_add): a task pane ends with
        # its agent; an interactive one — no `origin task` in the record, or
        # no record at all — hands the pane to a shell, after _release
        # untags it (the reset fb does by hand). Success or failure alike,
        # hence `;` not `||`.
        if [[ -z "$stask" || "$stask" == "-" ]] || ! grep -qx 'origin task' "$CACHE/tasks/$stask" 2>/dev/null; then
          fb="$(printf '%q' "$ROOT/bin/agent-fleet") _release; exec env -u AF_TASK_PRESPAWNED $(printf '%q' "$ROOT/scripts/pane-shell.sh")"
          respawn "$chosen" "bash -lc '$rc; $fb'" || true
        else
          respawn "$chosen" "bash -lc '$rc || { $fb; }'" || true
        fi
        [[ "$RESTORE_STAGGER" != "0" ]] && sleep "$RESTORE_STAGGER"
      done
    fi

    # leave focus on a work (non-rail) pane
    workp="$(tx list-panes -t "$win_id" -F '#{pane_id} #{@fleet-sidenav}' 2>/dev/null \
            | awk '$2!="1"{print $1; exit}')"
    [[ -n "$workp" ]] && tx select-pane -t "$workp" 2>/dev/null || true

    [[ "$wact" == "1" ]] && active_win="$win_id"
  done
  [[ -n "$active_win" ]] && tx select-window -t "$active_win" 2>/dev/null || true
done

for s in "${!PIN[@]}"; do
  tx set-option -t "=$s:" @fleet-pin "${PIN[$s]}" 2>/dev/null || true
done

# restored split windows need their active-pane indicators tuned
"$ROOT/scripts/border-tune.sh" 2>/dev/null || true

# tidy up: drop the scratch session, put the user's auto-rail setting back
tx kill-session -t "__af_restore__" 2>/dev/null || true
tx set-option -g @fleet-sidenav-auto "${prev_auto:-on}" 2>/dev/null || true

# best-effort: make the previously-attached session most-recent so a bare
# `attach-session` lands there.
[[ -n "$attached" ]] && tx has-session -t "$attached" 2>/dev/null \
  && tx switch-client -t "$attached" 2>/dev/null || true

exit 0
