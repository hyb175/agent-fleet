#!/usr/bin/env bash
# snapshotd.sh — the fleet's single snapshot writer (one per server).
#
# Polls tmux once per interval, resolves each agent's state and each workspace's
# branch (reusing the file caches in status.sh), and writes the result to
# fleet.snapshot atomically. The rails and the picker READ that file instead of
# each polling tmux — removing the N-rail redundancy that saturated the server.
#
# Snapshot format: docs/snapshot-format.md (records, sentinels, the
# fields-grow-at-the-end rule, staleness, federation). Fixtures both the bash
# readers and ui/internal/snapshot parse live in tests/fixtures/snapshot/.
#   T <epoch> <interval>
#   C <client>|<session>|<window_id>                  one per client ("-" headless)
#   S <session>|<rollup_state>|<branch>|<pin>         one per workspace
#   A <session>|<window_id>|<window_index>|<window_name>|<pane_id>|<label>|<state>|<pane_index>|<age>|<intent>|<iso>|<diffstat>|<race>|<question>|<ctx>
#   U <cents_today>|<sessions_today>                  claude spend, from usage-tap.sh

set -uo pipefail

SOCK="${AGENT_FLEET_SOCKET:-agent-fleet}"
ROOT="${AGENT_FLEET_ROOT:?AGENT_FLEET_ROOT not set}"
INTERVAL="${AGENT_FLEET_SNAP_INTERVAL:-1}"

# shellcheck source=status.sh
source "$ROOT/scripts/status.sh"
# shellcheck source=cache.sh
source "$ROOT/scripts/cache.sh"

CACHE="$AF_CACHE_DIR"
SNAP="$CACHE/fleet.snapshot"
LOCK="$CACHE/snapshotd.lock"
mkdir -p "$CACHE" 2>/dev/null || exit 0

tx() { "${TMUX_BIN:-tmux}" -L "$SOCK" "$@"; }

# Single instance: atomic mkdir lock; take over unless the holder is a LIVE
# snapshotd. kill -0 alone isn't enough — after an unclean shutdown the pid can
# be recycled by an unrelated process, locking every writer out forever.
holder_is_snapshotd() {
  local hp; hp="$(cat "$LOCK/pid" 2>/dev/null)"
  [[ -n "$hp" ]] && kill -0 "$hp" 2>/dev/null \
    && ps -p "$hp" -o command= 2>/dev/null | grep -q snapshotd
}
cleanup() {
  # Don't leave a stale loading bar on any terminal after the fleet stops — but
  # only on ttys that are STILL LIVE. PROG_TTYS accumulates every tty this
  # daemon ever wrote, so by shutdown most name panes that are long gone, and a
  # recycled tty number would put escape sequences on an unrelated terminal.
  # Intersect with what tmux reports now, and skip entirely if the server is
  # already gone. tty_write, not a plain redirect: a shutdown must not hang.
  local t w live
  live="$(tx list-panes -a -F '#{pane_tty}' 2>/dev/null)"
  if [[ -n "$live" ]]; then
    for t in "${!PROG_TTYS[@]}"; do
      grep -qxF "$t" <<<"$live" || continue
      tty_write "$t" $'\033Ptmux;\033\033]9;4;0\007\033\\'
    done
    sleep 0.3        # let the clears land, then drop anything still stuck
    progress_reap
  fi
  # …nor frozen tab glyphs: unlike the rail, the tab bar has no staleness
  # guard, so a glyph left behind would read as live forever.
  for w in "${!WOPT_LAST[@]}"; do
    tx set-option -w -t "$w" -u @fleet-win-state 2>/dev/null || true
  done
  # Snapshot before lock: consumers gate fabrication/staleness on the lock
  # dir, so the lock must be the LAST thing to vanish.
  rm -rf "$SNAP" "$LOCK" 2>/dev/null
  exit 0
}

# --- terminal progress bar (OSC 9;4, DCS-wrapped for tmux) ------------------
# Claude Code doesn't emit these under tmux, so the daemon synthesizes them
# from agent states: the bar mirrors the ACTIVE window's most-urgent agent
# (indeterminate = working, red = needs input, clear = done/idle/none).
# Emitting from here — continuously, not edge-triggered on hook events — is
# what makes it reliable: transitions that happen while a window is hidden
# (tmux forwards passthrough only from visible panes) self-heal within a
# tick of you switching there, and scrape-tier agents (hand-started) are
# covered because the daemon resolves their states too.
# Written via the active window's rail tty (any visible pane forwards).
PROGRESS_ON="${AGENT_FLEET_PROGRESS:-1}"
# Per-tty state: with several clients attached the daemon drives one bar per
# active window's tty, so each terminal mirrors ITS OWN view (tmux forwards a
# pane's passthrough only to the clients where that pane is visible).
declare -A PROG_LAST=() PROG_AGE=() PROG_TTYS=()

# Opening a tty can block FOREVER: a pty whose master is gone has no carrier,
# and open() waits for one — the daemon then stops writing snapshots and every
# rail on the machine freezes on stale data. "A tty tmux still lists" is not a
# sufficient guard, because tmux keeps reporting a client for a tick or two
# after its terminal dies. So the write happens in a child and the next tick
# kills whatever is still stuck.
declare -a PROG_PENDING=()
tty_write() {  # <tty> <bytes>
  { printf '%s' "$2" > "$1"; } 2>/dev/null &
  PROG_PENDING+=("$!")
}

# A real write finishes in microseconds, so anything alive from the last tick is
# wedged in open(). Safe to kill by pid: these are our own children and are
# never waited on before the kill, so the pid can't have been recycled.
progress_reap() {
  local p
  for p in ${PROG_PENDING[@]+"${PROG_PENDING[@]}"}; do
    kill -9 "$p" 2>/dev/null
    wait "$p" 2>/dev/null
  done
  PROG_PENDING=()
}
# INVARIANT: <tty> must come from the CURRENT tick's list-panes, never from a
# remembered one — a dead pane's tty number can be recycled by an unrelated
# process, and writing there would paint escape sequences on someone else's
# terminal (see cleanup above).
# Last tab glyph pushed per window (see build) — change-detection state.
declare -A WOPT_LAST=()
# Wait-escalation: at most ONE re-notification per wait episode. The mark
# is set when a wait crosses the threshold and cleared the moment the pane
# leaves wait. AGENT_FLEET_NOTIFY_ESCALATE = seconds; 0 = off. ON by default:
# "an agent has been stuck on a question for 10 minutes while you are deep
# elsewhere" is the product's core case — it must not need discovering an
# env var first.
ESCALATE="${AGENT_FLEET_NOTIFY_ESCALATE:-600}"
[[ "$ESCALATE" =~ ^[0-9]+$ ]] || ESCALATE=600
declare -A ESC_DONE=()
# First tick after a (re)start seeds ESC_DONE silently: waits already past
# the threshold re-notified under the PREVIOUS daemon — a reload must not
# re-fire the whole backlog at once ("once per wait episode" survives
# restarts). Only episodes crossing the threshold on OUR watch notify.
FIRST_TICK=1
# Container agents' hooks run INSIDE the container where notify.sh has no
# desktop to talk to — the daemon edge-detects their transitions host-side.
# Container panes only: host agents' hooks already notify, and firing here
# too would double every popup. First observation never fires (boot spam).
declare -A CTR_PREV=()
progress_emit() {  # <state> <tty>
  [[ "$PROGRESS_ON" == "1" ]] || return 0
  local st="$1" tty="$2" seq
  [[ -n "$tty" && -w "$tty" ]] || return 0
  case "$st" in
    working) seq=$'\033Ptmux;\033\033]9;4;3\007\033\\' ;;      # indeterminate
    wait)    seq=$'\033Ptmux;\033\033]9;4;2;100\007\033\\' ;;  # full red: needs you
    *)       seq=$'\033Ptmux;\033\033]9;4;0\007\033\\' ;;      # clear
  esac
  # Dedupe per tick, but re-assert every few ticks so a missed write (e.g.
  # terminal reattach, pane invisible at write time) can't leave the bar stale.
  PROG_AGE[$tty]=$(( ${PROG_AGE[$tty]:-0} + 1 ))
  if [[ "$st" != "${PROG_LAST[$tty]:-}" ]] || (( ${PROG_AGE[$tty]} >= 5 )); then
    tty_write "$tty" "$seq"
    PROG_LAST[$tty]="$st"; PROG_AGE[$tty]=0; PROG_TTYS[$tty]=1
  fi
}

# Federated hosts: remote-poll.sh mirrors each one into remote/<host>.snapshot,
# already id-qualified, so this is a concatenation rather than a parse. Prints
# nothing at all when no host is configured — the common case must stay exactly
# as it was. A poller that stopped writing (its own process died) is treated
# like a host that is down, so the rail can never show frozen remote states as
# live.
REMOTE_DIR="$CACHE/remote"
remote_records() {
  local f host head fetched status now
  [[ -d "$REMOTE_DIR" ]] || return 0
  printf -v now '%(%s)T' -1
  for f in "$REMOTE_DIR"/*.snapshot; do
    [[ -e "$f" ]] || continue
    host="$(basename "$f" .snapshot)"
    read -r head fetched status < "$f" 2>/dev/null || continue
    [[ "$head" == "RT" ]] || continue
    if [[ "$status" == "ok" && "$fetched" =~ ^[0-9]+$ ]] \
       && (( now - fetched <= INTERVAL * 3 + 7 )); then
      tail -n +2 "$f" 2>/dev/null
    else
      # One row instead of stale agents: the workspace list shows the host is
      # unreachable, and no consumer needs new code to render it.
      printf 'S %s|none|(unreachable)\n' "$host"
    fi
  done
}

build() {
  local now; printf -v now '%(%s)T' -1
  # T carries the poll interval so consumers can scale their staleness
  # threshold — a hardcoded cutoff false-alarms when the interval is raised.
  local out="T $now $INTERVAL"$'\n'
  # Active view PER CLIENT — one C record each, so every attached terminal
  # (e.g. one local, one over ssh) gets its own highlight and progress bar
  # instead of everyone following the first client. NOTE: `display-message -c`
  # only sets the client for #{client_*} formats, so the session->active-window
  # map is built separately from list-windows (one call for all sessions).
  local -A SESS_WIN=() AWIN=()
  local s w cname csess clients
  while IFS='|' read -r s w; do
    [[ -n "$s" ]] && SESS_WIN[$s]="$w"
  done < <(tx list-windows -a -F '#{window_active}|#{session_name}|#{window_id}' 2>/dev/null \
           | awk -F'|' '$1=="1"{print $2"|"$3}')
  # Control-mode clients (Fleet Desktop) view no window and size none; a C
  # record means a terminal is showing that window.
  clients="$(tx list-clients -F '#{client_control_mode}|#{client_name}|#{client_session}' 2>/dev/null | sed -n 's/^0|//p')"
  if [[ -n "$clients" ]]; then
    while IFS='|' read -r cname csess; do
      [[ -n "$cname" && -n "$csess" ]] || continue
      w="${SESS_WIN[$csess]:-}"
      out+="C $cname|$csess|$w"$'\n'
      [[ -n "$w" ]] && AWIN[$w]=1
    done <<<"$clients"
  else
    # Headless (no attached client): fall back to the server's current view so
    # consumers still see a C record and the bar keeps being exercised.
    local cur; cur="$(tx display-message -p '#{session_name}|#{window_id}' 2>/dev/null || echo '|')"
    out+="C -|$cur"$'\n'
    w="${cur##*|}"; [[ -n "$w" ]] && AWIN[$w]=1
  fi

  local snap
  snap="$(tx list-panes -a \
    -F '#{session_name}|#{window_id}|#{window_name}|#{window_index}|#{pane_id}|#{pane_current_command}|#{pane_tty}|#{@fleet-agent-kind}|#{@fleet-sidenav}|#{pane_current_path}|#{pane_index}|#{@fleet-session}' \
    2>/dev/null)"

  declare -A BEST ROLL
  local agents="" wid wn widx pane cmd tty kind sid label st r pidx age m intent iso ds race qq tid trec fsess fsid ctx
  local -A W_RAIL_TTY=() W_ANY_TTY=() W_BEST=() W_STATE=()
  local -A TAB_BEST=() TAB_STATE=()
  while IFS='|' read -r s wid wn widx pane cmd tty kind sid _ pidx fsess _; do
    [[ -z "$pane" ]] && continue
    # Track each ACTIVE window's ttys for the progress bar (rail preferred —
    # it's present in every window and always visible with it).
    if [[ -n "${AWIN[$wid]:-}" ]]; then
      [[ -z "${W_ANY_TTY[$wid]:-}" ]] && W_ANY_TTY[$wid]="$tty"
      [[ "$sid" == "1" && -z "${W_RAIL_TTY[$wid]:-}" ]] && W_RAIL_TTY[$wid]="$tty"
    fi
    [[ "$sid" == "1" ]] && continue
    label="$(pane_agent_kind "$kind" "$cmd" "$tty" "$sid")"
    [[ -n "$label" ]] || continue
    st="$(state_for_pane "$pane" "$cmd")"
    # Scrape-tier agents (no hook status file) get a "~" label suffix so a
    # wrong state in the rail/picker is attributable to the heuristic tier.
    [[ -f "$AF_CACHE/$pane.status" ]] || label="$label~"
    # State age from the status file's mtime — computed only for the states
    # renderers show it for (wait/done), so the stat fork stays rare.
    age="-"
    if [[ ( "$st" == "wait" || "$st" == "done" ) && -f "$AF_CACHE/$pane.status" ]]; then
      m="$(stat -c %Y "$AF_CACHE/$pane.status" 2>/dev/null || stat -f %m "$AF_CACHE/$pane.status" 2>/dev/null || echo '')"
      [[ "$m" =~ ^[0-9]+$ ]] && age=$(( now - m ))
    fi
    # Task intent for the row title: pane pointer file -> task record's intent
    # line. Builtin reads only — no forks added to the tick path. tid MUST
    # reset per pane: if gc deletes the pointer between the -r test and the
    # read, a stale tid would title this pane with another agent's intent.
    intent="-"; iso="-"; ds="-"; race="-"; tid=""
    if [[ -r "$AF_CACHE/$pane.task" ]]; then
      { read -r tid < "$AF_CACHE/$pane.task"; } 2>/dev/null || true
      if [[ -n "${tid:-}" && -r "$CACHE/tasks/$tid" ]]; then
        # Full walk, no early break: diffstat lines are appended
        # chronologically and the LAST one wins, so the tail must be read.
        # Still builtin-only — the fork-free rule is about forks, not lines.
        # TODO: if long-lived records (weeks of state lines × many agents)
        # ever crowd the tick budget, move diffstat to a panes/<pane>.diffstat
        # sidecar (one read) and restore the early break.
        while IFS= read -r trec; do
          case "$trec" in
            "intent "*)    intent="${trec#intent }" ;;
            "isolation "*) iso="${trec#isolation }" ;;
            "diffstat "*)  ds="${trec#diffstat }"; ds="${ds%% *}" ;;
            "race "*)      race="${trec##* }" ;;   # "<rid> <k>/<N>": the badge is k/N
          esac
        done < "$CACHE/tasks/$tid"
      fi
    fi
    # The enum-like fields are CLI-controlled; ds is hook-written but format-
    # checked here so a corrupt record can't smuggle a '|' into the snapshot.
    [[ "$ds" =~ ^\+[0-9]+-[0-9]+$ ]] || ds="-"
    [[ "$race" =~ ^[0-9]+/[0-9]+$ ]] || race="-"
    # Short code for the rail/picker; the enum is CLI-controlled, no scrubbing.
    case "$iso" in
      sandbox) iso="sbx" ;; worktree) iso="wt" ;; container) iso="ctr" ;; *) iso="-" ;;
    esac
    # Session mirror: a container agent's hook captures the session id
    # into panes/<pane>.session but can't set the pane option (no tmux in the
    # container). Mirror it host-side — one tmux call, once per pane: the
    # option is non-empty on every later tick. persist-save then resumes it.
    if [[ -z "$fsess" && -f "$AF_CACHE/$pane.session" ]]; then
      fsid=""
      { read -r fsid < "$AF_CACHE/$pane.session"; } 2>/dev/null || true
      if [[ -n "$fsid" ]]; then
        tx set-option -p -t "$pane" @fleet-session "$fsid" 2>/dev/null || true
      fi
    fi
    # Host-side notification edge for container panes (see CTR_PREV above).
    # Hook-authored states only: scrape-tier heuristics flap during the
    # in-pane image build and claude boot (and every restore purges the
    # status files, reopening that window) — a heuristic flap must never
    # become a desktop popup.
    if [[ "$iso" == "ctr" && -f "$AF_CACHE/$pane.status" ]]; then
      if [[ -n "${CTR_PREV[$pane]:-}" && "${CTR_PREV[$pane]}" != "$st" ]]; then
        case "$st" in
          wait) bash "$ROOT/scripts/notify.sh" "$SOCK" "$pane" "needs your input" >/dev/null 2>&1 & ;;
          done) bash "$ROOT/scripts/notify.sh" "$SOCK" "$pane" "finished" >/dev/null 2>&1 & ;;
        esac
      fi
      CTR_PREV[$pane]="$st"
    fi
    # One escalation per wait episode: re-notify once past the threshold,
    # re-arm when the pane leaves wait.
    if [[ "$st" == "wait" ]]; then
      if (( ESCALATE > 0 )) && [[ "$age" =~ ^[0-9]+$ ]] && (( age >= ESCALATE )) \
         && [[ -z "${ESC_DONE[$pane]:-}" ]]; then
        ESC_DONE[$pane]=1
        if (( ! FIRST_TICK )); then
          AGENT_FLEET_NOTIFY="${AGENT_FLEET_NOTIFY:-1}" \
            bash "$ROOT/scripts/notify.sh" "$SOCK" "$pane" "still waiting ($(( age / 60 ))m)" >/dev/null 2>&1 &
        fi
      fi
    elif [[ -n "${ESC_DONE[$pane]:-}" ]]; then
      unset "ESC_DONE[$pane]"
    fi
    # '|' is this file's field delimiter; window names are user-controlled
    # (rename-window) and intents are user-typed, so swap it for a lookalike
    # in display fields. Session names are sanitized at creation by the CLI.
    wn="${wn//|/¦}"; intent="${intent//|/¦}"; [[ -n "$intent" ]] || intent="-"
    # Pushed question (ask-human): wait rows title themselves with it. Pane
    # sidecar file, builtin read — no forks on the tick path; user text, so
    # the field delimiter is display-scrubbed like intent.
    qq="-"
    if [[ "$st" == "wait" && -r "$AF_CACHE/$pane.question" ]]; then
      { read -r qq < "$AF_CACHE/$pane.question"; } 2>/dev/null || true
      [[ -n "$qq" ]] || qq="-"
      qq="${qq//|/¦}"
    fi
    # Trailing pane_index/age/intent let renderers disambiguate shared windows
    # ("name.2"), show wait/done duration, and title rows by what the agent is
    # FOR; readers of older short rows parse the missing fields as empty
    # (fields grow at the END — CONTRIBUTING).
    # Context window used (%), written by usage-tap.sh on claude's status
    # line refresh. Builtin read, format-checked like ds.
    ctx="-"
    { read -r ctx < "$AF_CACHE/$pane.ctx"; } 2>/dev/null
    [[ "$ctx" =~ ^[0-9]+$ ]] || ctx="-"
    agents+="A $s|$wid|$widx|$wn|$pane|$label|$st|$pidx|$age|$intent|$iso|$ds|$race|$qq|$ctx"$'\n'
    r="$(state_rank "$st")"
    if [[ -z "${BEST[$s]:-}" ]] || (( r < BEST[$s] )); then BEST[$s]="$r"; ROLL[$s]="$st"; fi
    # Most-urgent agent state per active window drives that window's bar.
    if [[ -n "${AWIN[$wid]:-}" ]] && (( r < ${W_BEST[$wid]:-9} )); then
      W_BEST[$wid]="$r"; W_STATE[$wid]="$st"
    fi
    # …and per EVERY window (not just active ones) drives its tab glyph.
    if (( r < ${TAB_BEST[$wid]:-9} )); then
      TAB_BEST[$wid]="$r"; TAB_STATE[$wid]="$st"
    fi
  done <<<"$snap"

  # Tab-bar glyphs: worst agent state per window -> @fleet-win-state (the
  # glyph) + @fleet-win-color (the theme's color for it), which
  # window-status-format renders before #I:#W. Static shapes (tabs can't
  # animate cheaply; ⠿ = busy). Set only on CHANGE — the common tick sets
  # nothing — and cleared when a window's agents are gone.
  local g c
  for w in "${!TAB_STATE[@]}"; do
    case "${TAB_STATE[$w]}" in
      wait)    g="◆" c="$AF_THEME_WAIT" ;;
      working) g="⠿" c="$AF_THEME_WORKING" ;;
      done)    g="✓" c="$AF_THEME_DONE" ;;
      idle)    g="○" c="$AF_THEME_MUTED" ;;
      *)       g="" c="" ;;
    esac
    if [[ "${WOPT_LAST[$w]:-}" != "$g" ]]; then
      tx set-option -w -t "$w" @fleet-win-state "$g" 2>/dev/null || true
      tx set-option -w -t "$w" @fleet-win-color "$c" 2>/dev/null || true
      WOPT_LAST[$w]="$g"
    fi
  done
  for w in "${!WOPT_LAST[@]}"; do
    if [[ -z "${TAB_STATE[$w]:-}" && -n "${WOPT_LAST[$w]}" ]]; then
      tx set-option -w -t "$w" -u @fleet-win-state 2>/dev/null || true
      tx set-option -w -t "$w" -u @fleet-win-color 2>/dev/null || true
      WOPT_LAST[$w]=""
    fi
  done

  # One bar per active window, deduped by tty (two clients viewing the same
  # window share a rail): each terminal mirrors the state of ITS current view.
  local -A seen_tty=()
  for w in "${!AWIN[@]}"; do
    tty="${W_RAIL_TTY[$w]:-${W_ANY_TTY[$w]:-}}"
    [[ -n "$tty" && -z "${seen_tty[$tty]:-}" ]] || continue
    seen_tty[$tty]=1
    progress_emit "${W_STATE[$w]:-none}" "$tty"
  done

  # Per-session dir from the session's active pane (consistent, unlike "first
  # pane seen"), so a stray pane in another cwd can't mislabel the branch.
  local sess dir br pin
  while IFS='|' read -r sess pin; do
    [[ -z "$sess" ]] && continue
    dir="$(tx display-message -p -t "$sess" '#{pane_current_path}' 2>/dev/null || echo '')"
    # Non-git workspace: show the dir basename, not the whole path.
    br="$(git_branch "$dir")"; [[ -z "$br" ]] && br="${dir##*/}"
    br="${br//|/¦}"   # display field; '|' is the record delimiter
    # Pin label (af pin): user text, scrubbed like the other display fields.
    pin="${pin//|/¦}"; [[ -n "$pin" ]] || pin="-"
    out+="S $sess|${ROLL[$sess]:-none}|$br|$pin"$'\n'
  done < <(tx list-sessions -F '#{session_name}|#{@fleet-pin}' 2>/dev/null | sort)

  out+="$agents"
  # Today's spend: usage-tap.sh keeps one cents file per claude session per
  # day. Builtin glob + reads; tens of files.
  local day f c cents=0 nsess=0
  printf -v day '%(%F)T' -1
  for f in "$AF_STATE_DIR/usage/$day/"*; do
    [[ -f "$f" ]] || continue
    c=""; { read -r c < "$f"; } 2>/dev/null
    [[ "$c" =~ ^[0-9]+$ ]] || continue
    cents=$(( cents + c )); nsess=$(( nsess + 1 ))
  done
  (( nsess )) && out+="U $cents|$nsess"$'\n'
  # Command substitution eats trailing newlines, and a final record without one
  # is silently dropped by every consumer's `while read` loop — so re-add it.
  # Empty (no hosts configured) leaves `out` untouched.
  local remote; remote="$(remote_records)"
  [[ -n "$remote" ]] && out+="$remote"$'\n'
  printf '%s' "$out" > "$SNAP.tmp.$$" 2>/dev/null && mv "$SNAP.tmp.$$" "$SNAP" 2>/dev/null
}

# Persist the session/window/pane layout to disk every SAVE_EVERY ticks, so a
# reboot can be rebuilt by `agent-fleet attach`. Cheap (one fork per interval).
SAVE_EVERY="${AGENT_FLEET_SAVE_INTERVAL:-15}"

# Only take the lock and run when executed directly — sourcing gets the helpers
# alone, so tests can exercise them without a second daemon claiming the lock.
if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
  if ! mkdir "$LOCK" 2>/dev/null; then
    holder_is_snapshotd && exit 0
    rm -rf "$LOCK" 2>/dev/null; mkdir "$LOCK" 2>/dev/null || exit 0
  fi
  echo $$ > "$LOCK/pid"
  trap cleanup INT TERM HUP

  ticks=0
  while true; do
    tx list-sessions >/dev/null 2>&1 || cleanup   # server gone → exit
    progress_reap
    build
    FIRST_TICK=0
    ticks=$(( ticks + 1 ))
    if (( ticks >= SAVE_EVERY )); then
      ticks=0
      AGENT_FLEET_SOCKET="$SOCK" "$ROOT/scripts/persist-save.sh" 2>/dev/null || true
    fi
    sleep "$INTERVAL"
  done
fi
