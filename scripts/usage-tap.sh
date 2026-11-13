#!/usr/bin/env bash
# usage-tap.sh <socket> — the fleet overlay's statusLine command for claude.
#
# Claude Code pipes its session JSON to the status line on every refresh; this
# records the two numbers the rail shows, then hands the same JSON to the
# user's own statusLine command, so the footer inside claude is unchanged:
#   panes/<pane>.ctx                 context window used, integer percent
#   usage/<day>/<session_id>         cents spent today by that session
#   usage/last/<session_id>          the session's cumulative cost at the last
#                                    refresh, so each refresh adds only the
#                                    delta (a run spanning midnight splits
#                                    across days; a resumed run restarting at
#                                    0 counts from 0 again)
# The ledger lives in the state dir: the cache is purged at boot, and a
# reboot must not zero the day. Fork-free on bash 4 (hook tier: bash 3.2
# forks one `date`). Never fails the status line.

socket="${1:-${AGENT_FLEET_SOCKET:-agent-fleet}}"
AGENT_FLEET_SOCKET="$socket" source "$(dirname "${BASH_SOURCE[0]}")/cache.sh"

input=""
IFS= read -r -d '' input || true

ws='[[:space:]]*'
re_sid="\"session_id\"$ws:$ws\"([^\"]+)\""
re_cost="\"total_cost_usd\"$ws:$ws([0-9]+)(\\.([0-9]+))?[,}[:space:]]"
re_ctx="\"used_percentage\"$ws:$ws([0-9]+)"

if [[ -n "${TMUX_PANE:-}" && "$input" =~ $re_ctx ]]; then
  printf '%s\n' "${BASH_REMATCH[1]}" > "$AF_CACHE_DIR/panes/$TMUX_PANE.ctx" 2>/dev/null
fi

if [[ "$input" =~ $re_sid ]]; then
  sid="${BASH_REMATCH[1]//[^A-Za-z0-9-]/_}"
  if [[ "$input" =~ $re_cost ]]; then
    frac="${BASH_REMATCH[3]}00"
    cents=$(( 10#${BASH_REMATCH[1]} * 100 + 10#${frac:0:2} ))
    if (( BASH_VERSINFO[0] >= 5 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 2) )); then
      printf -v day '%(%F)T' -1
    else
      day="$(date +%F)"
    fi
    led="$AF_STATE_DIR/usage"
    mkdir -p "$led/last" "$led/$day" 2>/dev/null
    last=0 today=0
    { read -r last < "$led/last/$sid"; } 2>/dev/null
    { read -r today < "$led/$day/$sid"; } 2>/dev/null
    [[ "$last" =~ ^[0-9]+$ ]] || last=0
    [[ "$today" =~ ^[0-9]+$ ]] || today=0
    if (( cents != last )); then
      delta=$(( cents - last ))
      (( delta < 0 )) && delta=$cents   # a new run of the session restarts at 0
      printf '%s\n' "$(( today + delta ))" > "$led/$day/$sid" 2>/dev/null
      printf '%s\n' "$cents" > "$led/last/$sid" 2>/dev/null
    fi
  fi
fi

# The user's own statusLine command from ~/.claude/settings.json (the overlay
# replaced it for this process). Builtin read and regex: no jq fork per refresh.
settings=""
{ IFS= read -r -d '' settings < "$HOME/.claude/settings.json"; } 2>/dev/null
re_user="\"statusLine\"$ws:$ws\\{[^}]*\"command\"$ws:$ws\"(([^\"\\\\]|\\\\.)*)\""
if [[ "$settings" =~ $re_user ]]; then
  cmd="${BASH_REMATCH[1]//\\\"/\"}"; cmd="${cmd//\\\\/\\}"
  [[ "$cmd" == *usage-tap.sh* ]] && exit 0
  exec sh -c "$cmd" <<<"$input"
fi
exit 0
