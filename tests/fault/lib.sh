#!/bin/bash
# Shared helpers for the fault-injection suite (skeleton 1 · 08-fault). Sourced by every
# scenario script and by run_all.sh. Everything lives under a scratch SANDBAR_HOME; the
# provider key is read once from ~/.dsh/.credentials.yaml through a 600 copy that is deleted
# right after `setup`, never printed, never an argument, never in a log.
#
# Scenario scripts: source lib.sh, call `begin A1`, do checks with `ok`/`verdict`, end with
# `end <STATUS> "<one-line finding>"`. A scenario leaves sandbar `up` and all green.
set -u
export PATH="$HOME/.cargo/bin:$HOME/.temporalio/bin:$PATH"
export NO_PROXY='*' no_proxy='*' LC_ALL=C
unset HTTPS_PROXY HTTP_PROXY
FAULT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO=$(cd "$FAULT_DIR/../.." && pwd)
# The workspace's target directory is at the repository root (`control` is a member).
S=${S:-$REPO/target/release/sandbar}
# One scratch directory per run (its pid in the name): two runs on one machine must never
# share a data directory, or the guard refusal of the second would tear down the first.
SCRATCH="$FAULT_DIR/.scratch/run-${SANDBAR_FAULT_RUN_ID:-$$}"
mkdir -p "$SCRATCH"
# Runs that died leave their directory behind; remove the ones older than a day.
find "$FAULT_DIR/.scratch" -maxdepth 1 -name 'run-*' -mtime +1 -exec rm -rf {} + 2>/dev/null || true
# The suite's data directory is always a scratch directory under tests/fault/.scratch: the
# only control plane it talks to is the one it starts there. A scenario may give a second
# scratch home to the guard's own test (E5), but nothing outside the scratch tree is used.
case "${SANDBAR_HOME:-}" in
  "$SCRATCH"/*) ;;
  *) export SANDBAR_HOME="$SCRATCH/home" ;;
esac

# Every CLI call the suite makes runs against ITS OWN scratch home only. The suite's `sandbar`
# is a wrapper that refuses when the scratch home is gone: without it the real binary would fall
# back to the default data directory — the host's release instance — and register projects
# there (an "s3" project appeared on the release on 261203 after a sibling run's teardown).
REAL_S=$S
mkdir -p "$SCRATCH/bin"
printf '#!/bin/sh\n[ -d "%s" ] || { echo "the run'"'"'s scratch directory is gone; refusing to run the CLI against a default instance" >&2; exit 97; }\nexec "%s" "$@"\n' "$SCRATCH" "$REAL_S" > "$SCRATCH/bin/sandbar"
chmod +x "$SCRATCH/bin/sandbar"
S="$SCRATCH/bin/sandbar"
WS="$SCRATCH/ws"
EV="$FAULT_DIR/evidence"

# ---- ports: one port set, chosen by PORTSET ---------------------------------------------
# All five ports of a data directory are the defaults plus 100 x PORTSET, the same rule the
# development instance follows (PORTSET=1 is 7334/8334/8890/8893/8894). PORTSET=0 is the
# default set. Before anything starts, the suite writes the five into
# <scratch home>/ports.json -- the file `up`, the CLI, the gateway and Temporal already read
# -- so the suite can run while the host's own instance holds the defaults.
PORTSET=${PORTSET:-0}
case "$PORTSET" in
  ''|*[!0-9]*) echo "PORTSET must be a whole number (0, 1, 2, ...), not '$PORTSET'" >&2; exit 2 ;;
esac
PORT_OFFSET=$((PORTSET * 100))
PORT_TEMPORAL=$((7234 + PORT_OFFSET))
PORT_TEMPORAL_UI=$((8234 + PORT_OFFSET))
PORT_API=$((8790 + PORT_OFFSET))
PORT_GW_PROXY=$((8793 + PORT_OFFSET))
PORT_GW_ADMIN=$((8794 + PORT_OFFSET))
ALL_PORTS="$PORT_TEMPORAL $PORT_TEMPORAL_UI $PORT_API $PORT_GW_PROXY $PORT_GW_ADMIN"
FAKE_MODEL_PORT=${SANDBAR_FAKE_MODEL_PORT:-$((8795 + PORT_OFFSET))}
FAKE_MODEL_URL="http://127.0.0.1:$FAKE_MODEL_PORT"
FAKE_MODEL_LOG="$SCRATCH/fake-model.log"
start_fake_model() {
  mkdir -p "$SCRATCH"
  stop_fake_model
  # The gateway admin URL is the run record's when an instance exists, else this port
  # set's own admin port (never a foreign default).
  local admin; admin=$(gw_admin_url 2>/dev/null) || admin="http://127.0.0.1:$PORT_GW_ADMIN"
  python3 "$FAULT_DIR/fixtures/fake_model.py" --port "$FAKE_MODEL_PORT" --gateway-admin "$admin" > "$FAKE_MODEL_LOG" 2>&1 &
  echo $! > "$SCRATCH/fake-model.pid"
  for i in $(seq 1 50); do
    curl -s --noproxy '*' -o /dev/null "$FAKE_MODEL_URL/" && break
    sleep 0.1
  done
  if ! curl -s --noproxy '*' -o /dev/null "$FAKE_MODEL_URL/"; then
    echo "fake model did not start on $FAKE_MODEL_URL (see $FAKE_MODEL_LOG)" >&2
    return 1
  fi
  export SANDBAR_FAKE_MODEL_URL="$FAKE_MODEL_URL"
}
stop_fake_model() {
  if [ -f "$SCRATCH/fake-model.pid" ]; then
    kill "$(cat "$SCRATCH/fake-model.pid")" 2>/dev/null || true
    rm -f "$SCRATCH/fake-model.pid"
  fi
  # A run that was killed leaves its model server alive on this port set's port; the next run
  # would then post to the orphan (an older script) instead of its own. Clear the port.
  local pids; pids=$(lsof -nP -t -iTCP:"$FAKE_MODEL_PORT" -sTCP:LISTEN 2>/dev/null)
  [ -n "$pids" ] && kill $pids 2>/dev/null || true
}
RESULTS="$EV/results.tsv"
# The API, gateway and admin URLs come from the run records `up` wrote under the scratch
# home (refresh_plane_urls), never from a built-in default: the suite talks to the instance
# it started and to nothing else. Empty until that instance exists.
API=""
GW=""
GWA=""
FAILS=0
T0=$(date +%s)

say() { if [ $# -eq 0 ]; then sed 's/^/  /'; else echo "  $*"; fi; }
ok() { echo "  [ok] $*"; }
verdict() {
  echo "  [$1] $2"
  case "$1" in FAIL) FAILS=$((FAILS+1));; esac
}
# `check "<what>" <command...>`: PASS line when the command succeeds, FAIL line otherwise.
check() { local what=$1; shift; if "$@" >/dev/null 2>&1; then ok "$what"; else verdict FAIL "$what"; fi; }
begin() { T0=$(date +%s); echo; echo "=== $(date +%T) $1: $2"; assert_own_plane || exit 1; }
end() {
  local secs=$(( $(date +%s) - T0 ))
  local st=$1; shift
  if [ "$st" = "PASS" ] && [ "$FAILS" -gt 0 ]; then st=FAIL; fi
  printf 'RESULT\t%s\t%s\t%s\t%s\n' "${SCENARIO_ID:-?}" "$st" "$secs" "$*" >> "$RESULTS"
  echo "=== $(date +%T) $SCENARIO_ID $st (${secs}s): $*"
  FAILS=0
}

# ---- our own control plane: the port set, its run records, and the guard --------------
write_ports_file() { # write the run's five ports where `up` and the CLI read them
  mkdir -p "$SANDBAR_HOME"
  python3 - "$SANDBAR_HOME/ports.json" "$PORT_API" "$PORT_GW_PROXY" "$PORT_GW_ADMIN" "$PORT_TEMPORAL" "$PORT_TEMPORAL_UI" <<'PY'
import json, os, sys
path, api, proxy, admin, temporal, ui = sys.argv[1:7]
doc = {"api_port": int(api), "gateway_proxy_port": int(proxy), "gateway_admin_port": int(admin),
       "temporal_port": int(temporal), "temporal_ui_port": int(ui)}
tmp = f"{path}.tmp-{os.getpid()}"
with open(tmp, "w") as f:
    json.dump(doc, f, indent=2)
    f.write("\n")
os.replace(tmp, path)
PY
}
record_value() { # record-name key -> the value in <scratch home>/run/<name>.json, empty when absent
  python3 -c "import json; print(json.load(open('$SANDBAR_HOME/run/$1.json')).get('$2',''))" 2>/dev/null || true
}
listener_pids() { # port -> the pids listening on it, one per line (empty when the port is free)
  lsof -nP -iTCP:"$1" -sTCP:LISTEN -t 2>/dev/null | sort -u
}
our_pids() { # the pids this scratch home's run records name, space separated
  { record_value serve pid; record_value gateway pid; record_value temporal pid; } | grep -E '^[0-9]+$' | tr '\n' ' ' || true
}
port_is_ours() { # port -> 0 when every listener on it is a process this scratch home started
  local pids own pid
  pids=$(listener_pids "$1"); [ -n "$pids" ] || return 1
  own=$(our_pids)
  for pid in $pids; do case " $own " in *" $pid "*) ;; *) return 1 ;; esac; done
  return 0
}
guard_own_plane() { # refuse when a listener that is not ours holds one of the suite's ports
  local held="" p
  for p in $ALL_PORTS; do
    [ -n "$(listener_pids "$p")" ] || continue
    port_is_ours "$p" || held="${held:+$held, }$p"
  done
  if [ -n "$held" ]; then
    echo "other-instance: ports $held are held by another instance; stop it or use a different port set (PORTSET=1, 2, ...)" >&2
    echo "  this run is PORTSET=$PORTSET: api $PORT_API, gateway $PORT_GW_PROXY/$PORT_GW_ADMIN, temporal $PORT_TEMPORAL/$PORT_TEMPORAL_UI" >&2
    return 1
  fi
  write_ports_file
}
refresh_plane_urls() { # the URLs of the instance `up` started here; nothing else
  local api proxy admin
  API=""; GW=""; GWA=""
  api=$(record_value serve api_port); [ -n "$api" ] && API="http://127.0.0.1:$api"
  proxy=$(record_value gateway proxy); [ -n "$proxy" ] && GW="http://$proxy"
  admin=$(record_value gateway port); [ -n "$admin" ] && GWA="http://127.0.0.1:$admin"
  return 0
}
assert_own_plane() { # before a scenario: the plane about to be used is this scratch home's own
  # A run record of another port set means an instance started with another PORTSET: refuse
  # before the guard rewrites ports.json, so that instance keeps the file it reads.
  local api; api=$(record_value serve api_port)
  if [ -n "$api" ] && [ "$api" != "$PORT_API" ]; then
    echo "refusing to run: the scratch run record names API port $api, not this port set's $PORT_API; stop that instance (SANDBAR_HOME=$SANDBAR_HOME \"$S\" down) or run with the PORTSET it was started with" >&2
    return 1
  fi
  guard_own_plane || return 1
  refresh_plane_urls
}

# ---- API ------------------------------------------------------------------------------
own_api() { # the control plane's URL, from the scratch run record (never a default)
  local p; p=$(record_value serve api_port)
  [ -n "$p" ] || { echo "no control-plane run record under $SANDBAR_HOME/run: start the suite's own instance (\"$S\" up) first" >&2; return 1; }
  printf 'http://127.0.0.1:%s' "$p"
}
gw_proxy_url() { local p; p=$(record_value gateway proxy); [ -n "$p" ] || return 1; printf 'http://%s' "$p"; }
gw_admin_url() { local p; p=$(record_value gateway port); [ -n "$p" ] || return 1; printf 'http://127.0.0.1:%s' "$p"; }
api() { local u; u=$(own_api) || return 1; curl -s --noproxy '*' "$u$1"; }
api_code() { curl -s --noproxy '*' -o /dev/null -w '%{http_code}' "$@"; }
gw_code() { # gateway proxy: status code for GET /v1/models with the bearer header file $1
  local u; u=$(gw_proxy_url) || return 1
  curl -s --noproxy '*' -o /dev/null -w '%{http_code}' -H @"$1" "$u/v1/models"
}
j() { python3 -c "import json,sys; d=json.load(sys.stdin); print($1)"; }
new_task() { # project title desc -> id on stdout
  local out; out=$("$S" task new --project "$1" --title "$2" --desc "$3" 2>&1)
  if [ $? -ne 0 ]; then echo "task new failed: $out" >&2; return 1; fi
  echo "$out" | grep -o 'task [0-9]\{6\}-[0-9A-Za-z]\{4\}' | head -1 | cut -d' ' -f2
}
tk() { api "/v1/tasks/$1"; }
state_of() { tk "$1" | j "d.get('state')"; }
close_of() { tk "$1" | j "d.get('close_state') or ''"; }
close_row() { api "/v1/tasks/$1/activities" | j "next((a for a in reversed(d) if a['kind']=='close'), None) and json.dumps(next(a for a in reversed(d) if a['kind']=='close'))" 2>/dev/null; }
reason_of() { api "/v1/tasks/$1/activities" | python3 -c "
import json,sys; d=json.load(sys.stdin); c=[a for a in d if a['kind']=='close']
print((c[-1].get('result') or {}).get('reason') or '') if c else print('')"; }
history_of() { api "/v1/tasks/$1/activities" | python3 -c "
import json,sys; d=json.load(sys.stdin); c=[a for a in d if a['kind']=='close']
print((c[-1].get('result') or {}).get('history_path') or '') if c else print('')"; }
cleanup_of() { # task -> the close row's cleanup steps, one per line
  api "/v1/tasks/$1/activities" | python3 -c "
import json,sys; d=json.load(sys.stdin); c=[a for a in d if a['kind']=='close']
print('\n'.join((c[-1].get('result') or {}).get('cleanup') or []) if c else '')"; }
acts_of() { api "/v1/tasks/$1/activities" | python3 -c "
import json,sys
for a in json.load(sys.stdin): print(a['id'], a['kind'], a['status'], a['round'], (a.get('result') or {}).get('history_skipped',''))"; }
wait_closed() { # id timeout -> close_state, or empty on timeout
  local i; for ((i=0; i<$2*2; i++)); do local c; c=$(close_of "$1"); [ -n "$c" ] && { echo "$c"; return 0; }; sleep 0.5; done; echo ""; return 1
}
wait_detail() { # id substring timeout -> 0 when the workflow detail contains the substring
  local i; for ((i=0; i<$3*10; i++)); do tk "$1" | grep -q "\"detail\":\"[^\"]*$2" && return 0; sleep 0.1; done; return 1
}
wait_state() { # id substring timeout -> 0 when the task state contains the substring
  local i; for ((i=0; i<$3*10; i++)); do tk "$1" | grep -q "\"state\":\"[^\"]*$2" && return 0; sleep 0.1; done; return 1
}
waiting_reason() { tk "$1" | j "(d.get('approval') or {}).get('reason') or ''"; }

# ---- processes and ports ----------------------------------------------------------------
pid_of() { python3 -c "import json; print(json.load(open('$SANDBAR_HOME/run/$1.json'))['pid'])" 2>/dev/null; }
kill9() { local p=$1; kill -9 "$p" 2>/dev/null; sleep 0.3; kill -0 "$p" 2>/dev/null && { echo "pid $p still alive"; return 1; }; echo "pid $p killed"; }
listeners() { local p out=""; for p in $ALL_PORTS; do out="$out -iTCP:$p"; done; lsof -nP $out -sTCP:LISTEN 2>/dev/null | grep -v COMMAND | wc -l | tr -d ' '; }
our_procs() { pgrep -f "SANDBAR_HOME=$SANDBAR_HOME|sandbox|sandbar" >/dev/null 2>&1; ps eww -axo pid=,command= | grep -F -- "SANDBAR_HOME=$SANDBAR_HOME" | grep -v grep | wc -l | tr -d ' '; }
restart_serve() { "$S" up 2>&1 | tail -1; refresh_plane_urls; }
ensure_up() { "$S" up >/dev/null 2>&1; "$S" status 2>/dev/null | tail -1 | grep -q "all green" || { "$S" down >/dev/null 2>&1; "$S" up >/dev/null 2>&1; }; refresh_plane_urls; "$S" status | tail -1; }

nverifications() { # the verification commands running on this host for this data directory
  pgrep -f -- "sandbox-exec -f $SANDBAR_HOME/verifications/" 2>/dev/null | wc -l | tr -d ' '; }
wait_activity_open() { # task kind timeout-seconds -> "open" once a row of that kind has started and not ended, else empty
  local deadline=$(( $(date +%s) + $3 )) n
  while [ "$(date +%s)" -lt "$deadline" ]; do
    n=$(api "/v1/tasks/$1/activities" 2>/dev/null | j "sum(1 for a in d if a['kind']=='$2' and not a.get('status'))" 2>/dev/null || true)
    [ "${n:-0}" -gt 0 ] && { echo open; return 0; }
    [ -n "$(close_of "$1")" ] && break; sleep 0.05; done; echo ""; return 1; }

# ---- workspaces ---------------------------------------------------------------------------
project_toml_demo() { # name [extra TOML after the quickdev definition]
  local extra=${2:-}
  cat <<EOF
version = 1
name = "$1"

[[repositories]]
id = "app"
branch = "main"
mode = "fast-forward"

[workflows.quickdev]
definition = "builtin.quickdev"$extra

[[verifications]]
id = "tests"
repo = "app"
run = "./gate.sh"

[roles.developer]
agent = "pi"
model = "deepseek-v4-flash"
permission = "workspace-write"
EOF
}
mkws() { # name [extra TOML after quickdev] -> fresh demo workspace registered as a project (rebuilt when it exists)
  local extra=${2:-}
  rm -rf "$WS/$1"; mkdir -p "$WS/$1"; sh "$FAULT_DIR/fixtures/make-demo-repo.sh" "$WS/$1/app" >/dev/null
  project_toml_demo "$1" "$extra" > "$WS/$1/app/sandbar.project"
  git -C "$WS/$1/app" add -A && git -C "$WS/$1/app" -c user.name=demo -c user.email=demo@example.invalid commit -qm "demo: add sandbar.project"
  ln -s app/sandbar.project "$WS/$1/sandbar.project"
  "$S" project add "$WS/$1" >/dev/null
}
mkws_approval() { # name -> a demo project whose quickdev asks for approval before landing
  mkws "$1" '
approve = "landing"'
}
mkws_landonly() { # name -> a demo project with quickdev and the land-only workflow
  mkws "$1" '

[workflows.record]
definition = "builtin.land-only"'
}
mkws_slow() { # a project whose gate sleeps first, so the verification step lasts long enough to hit
  mkws "$1"
  printf '#!/bin/sh\n# a slow gate: the verification step takes a while on purpose\nsleep 15\npython3 -m unittest test_calc\n' > "$WS/$1/app/gate.sh"
  git -C "$WS/$1/app" add -A && git -C "$WS/$1/app" -c user.name=demo -c user.email=demo@example.invalid commit -qm "demo: slow gate"
}
mkws_know() { # a project whose history goes to a knowledge repository
  rm -rf "$WS/$1"; mkdir -p "$WS/$1"; sh "$FAULT_DIR/fixtures/make-demo-repo.sh" "$WS/$1/app" >/dev/null
  { project_toml_demo "$1"; cat "$FAULT_DIR/fixtures/knowledge.toml"; } > "$WS/$1/app/sandbar.project"
  git -C "$WS/$1/app" add -A && git -C "$WS/$1/app" -c user.name=demo -c user.email=demo@example.invalid commit -qm "demo: sandbar.project with history in the knowledge repo"
  mkdir -p "$WS/$1/knowledge"; git -C "$WS/$1/knowledge" init -q -b main; echo "# knowledge" > "$WS/$1/knowledge/README.md"
  git -C "$WS/$1/knowledge" add -A && git -C "$WS/$1/knowledge" -c user.name=demo -c user.email=demo@example.invalid commit -qm "README"
  ln -s app/sandbar.project "$WS/$1/sandbar.project"
  "$S" project add "$WS/$1" >/dev/null
}
head_of() { git -C "$WS/$1/app" rev-parse main; }

# ---- sessions and approval (S1-S3, P1-P3) ------------------------------------------------
new_session() { # project role -> session id on stdout
  curl -s --noproxy '*' -X POST -H 'content-type: application/json' -d "{\"project\":\"$1\",\"role\":\"$2\"}" "$API/v1/sessions" | j "d.get('id','')"
}
new_session_with() { # project role [model] [title] -> session id on stdout
  local body; body=$(python3 - "$1" "$2" "${3:-}" "${4:-}" <<'PY'
import json, sys
project, role, model, title = sys.argv[1:5]
d = {"project": project, "role": role}
if model: d["model"] = model
if title: d["title"] = title
print(json.dumps(d))
PY
)
  curl -s --noproxy '*' -X POST -H 'content-type: application/json' -d "$body" "$API/v1/sessions" | j "d.get('id','')"
}
upload_attachment() { # session name media-type base64 -> attachment id on stdout
  local body; body=$(python3 - "$1" "$2" "$3" "$4" <<'PY'
import json, sys
session, name, media, data = sys.argv[1:5]
print(json.dumps({"name": name, "media_type": media, "data": data}))
PY
)
  curl -s --noproxy '*' -X POST -H 'content-type: application/json' -d "$body" "$API/v1/sessions/$1/attachments" | j "d.get('id','')"
}
stream_turn_attachments() { # session text outfile attachment-id... -> HTTP code on stdout
  local session=$1 text=$2 out=$3; shift 3
  local body; body=$(python3 - "$text" "$@" <<'PY'
import json, sys
print(json.dumps({"text": sys.argv[1], "attachments": sys.argv[2:]}))
PY
)
  curl -s --noproxy '*' -N -o "$out" -w '%{http_code}' -X POST -H 'content-type: application/json' -d "$body" "$API/v1/sessions/$session/messages"
}
session_busy() { api "/v1/sessions/$1" | j "str(bool(d.get('busy'))).lower()"; }
session_roles() { api "/v1/sessions/$1" | j "','.join(m.get('role','') for m in d.get('messages',[]))"; }
stream_turn() { # session text outfile -> the SSE stream, as the CLI's `session say` reads it
  curl -s --noproxy '*' -N -X POST -H 'content-type: application/json' \
    -d "$(python3 -c 'import json,sys; print(json.dumps({"text": sys.argv[1]}))' "$2")" \
    "$API/v1/sessions/$1/messages" > "$3"
}
sse_done_status() { # stream file -> status of its done event, or empty
  python3 - "$1" <<'PY'
import json, sys
ev = ""
for line in open(sys.argv[1], errors="replace"):
    line = line.rstrip("\r\n")
    if line.startswith("event: "):
        ev = line[7:].strip()
    elif ev == "done" and line.startswith("data: "):
        try:
            print(json.loads(line[6:]).get("status", ""))
        except Exception:
            print("")
        raise SystemExit
print("")
PY
}
nworktrees() { git -C "$WS/$1/app" worktree list 2>/dev/null | grep -c 'runs/' || true; }

# ---- transcripts and gateway tokens (the control plane's own records) ------------------
# Ids carry the UTC date (251202-...); a transcript is sharded by that year and month.
session_ym() { local d=${1%%-*}; printf '%s/%s' "20${d:0:2}" "${d:2:2}"; }
chat_transcript_path() { # project session -> the chat turn transcript file
  echo "$SANDBAR_HOME/sessions/chat/$1/$(session_ym "$2")/$2/transcript.jsonl"; }
task_transcript_path() { # task kind round -> the agent/review round transcript file
  echo "$SANDBAR_HOME/sessions/tasks/$(session_ym "$1")/$1/$2-$3.jsonl"; }
wait_file() { # path timeout-seconds -> path when it appears, empty when it does not
  local deadline=$(( $(date +%s) + $2 ))
  while [ "$(date +%s)" -lt "$deadline" ]; do [ -f "$1" ] && { echo "$1"; return 0; }; sleep 0.1; done
  echo ""; return 1; }
wait_session_transcript() { wait_file "$(chat_transcript_path "$1" "$2")" "${3:-30}"; }
wait_task_transcript() { wait_file "$(task_transcript_path "$1" "$2" "$3")" "${4:-60}"; }
task_round_state() { # project task -> the round's state directory under the task run directory
  echo "$WS/$1/.sandbar/runs/$2/run/state"; }
task_round_profile() { # project task kind round -> the Seatbelt profile written for that round
  echo "$(task_round_state "$1" "$2")/$3-$4-control/sandbox.sb"; }
# A round's control directory (its profile and shell shim) is under `<run>/state`, which
# close removes with the rest of the pi state (`pi state removed` on the close row). So a
# profile can only be asserted while the round runs: this returns the path as soon as it
# exists and gives up when the task closes first, instead of looking after the close.
wait_round_profile() { # project task kind round timeout-seconds -> profile path, or empty
  local profile deadline ticks=0
  profile=$(task_round_profile "$1" "$2" "$3" "$4")
  deadline=$(( $(date +%s) + ${5:-60} ))
  while [ "$(date +%s)" -lt "$deadline" ]; do
    [ -f "$profile" ] && { echo "$profile"; return 0; }
    # The close state is one API call: look at it about once a second, not on every 0.1 s
    # look for the file, so a long wait does not flood the control plane.
    ticks=$((ticks + 1))
    if [ $((ticks % 10)) -eq 0 ] && [ -n "$(close_of "$2")" ]; then break; fi
    sleep 0.1
  done
  echo ""; return 1
}
activity_token() { # task kind round -> the gateway token id the activity row carries, or empty
  api "/v1/tasks/$1/activities" | python3 -c '
import json,sys
kind, rnd = sys.argv[1], int(sys.argv[2])
for a in reversed(json.load(sys.stdin)):
    if a.get("kind") == kind and (rnd == 0 or a.get("round") == rnd):
        t = (a.get("tokens") or {}).get("token_id")
        if t:
            print(t)
            break
' "$2" "$3"; }
wait_activity_token() { # task kind round timeout-seconds -> token id, or empty
  local deadline=$(( $(date +%s) + $4 )) t
  while [ "$(date +%s)" -lt "$deadline" ]; do t=$(activity_token "$1" "$2" "$3"); [ -n "$t" ] && { echo "$t"; return 0; }; sleep 0.1; done
  echo ""; return 1; }
gw_token_live() { # token id -> succeeds while the gateway still lists it as live
  local u; u=$(gw_admin_url) || return 1
  curl -s --noproxy '*' "$u/admin/tokens" | python3 -c 'import json,sys; sys.exit(0 if any(t.get("id")==sys.argv[1] for t in json.load(sys.stdin).get("tokens",[])) else 1)' "$1"; }
wait_token_revoked() { # token id timeout-seconds -> succeeds when it is no longer live
  local deadline=$(( $(date +%s) + $2 ))
  while [ "$(date +%s)" -lt "$deadline" ]; do gw_token_live "$1" || return 0; sleep 0.2; done
  return 1; }
transcript_token_ids() { # transcript file -> one gateway token id per line (sandbar.usage entries)
  python3 - "$1" <<'PY'
import json, sys
def walk(x):
    if isinstance(x, dict):
        if isinstance(x.get("token_id"), str):
            yield x["token_id"]
        for v in x.values():
            yield from walk(v)
    elif isinstance(x, list):
        for v in x:
            yield from walk(v)
seen = []
try:
    for line in open(sys.argv[1], errors="replace"):
        try:
            value = json.loads(line)
        except Exception:
            continue
        for token in walk(value):
            if token not in seen:
                seen.append(token)
except FileNotFoundError:
    pass
print("\n".join(seen))
PY
}
token_401() { # token id -> 401 lines in the gateway log that name this token (its first 8 chars)
  local pre=${1:0:8}; grep -F "token=$pre" "$SANDBAR_HOME/log/gateway.log" 2>/dev/null | grep -c 'status=401' || true; }

# ---- two-repository projects (M1, W1) -------------------------------------------------------
project_toml_two() { # name [extra TOML after the quickdev definition]
  local extra=${2:-}
  cat <<TOML
version = 1
name = "$1"

[[repositories]]
id = "app"
branch = "main"
mode = "fast-forward"

[[repositories]]
id = "lib"
branch = "main"
mode = "fast-forward"

[workflows.quickdev]
definition = "builtin.quickdev"$extra

[[verifications]]
id = "tests"
repo = "app"
run = "./gate.sh"

[[verifications]]
id = "lib-tests"
repo = "lib"
run = "./gate.sh"

[roles.developer]
agent = "pi"
model = "deepseek-v4-flash"
permission = "workspace-write"
TOML
}
mkws_two() { # name [extra TOML after quickdev] -> a two-repository workspace (app = demo repo, lib = a tiny repo with its own gate)
  local extra=${2:-}
  rm -rf "$WS/$1"; mkdir -p "$WS/$1"
  sh "$FAULT_DIR/fixtures/make-demo-repo.sh" "$WS/$1/app" >/dev/null
  project_toml_two "$1" "$extra" > "$WS/$1/app/sandbar.project"
  git -C "$WS/$1/app" add -A && git -C "$WS/$1/app" -c user.name=demo -c user.email=demo@example.invalid commit -qm "demo: add sandbar.project (two repos)"
  mkdir -p "$WS/$1/lib"; git -C "$WS/$1/lib" init -q -b main
  printf 'def add(a, b):\n    return a + b\n' > "$WS/$1/lib/calclib.py"
  printf 'import unittest, calclib\n\nclass T(unittest.TestCase):\n    def test_add(self):\n        self.assertEqual(calclib.add(1, 2), 3)\n' > "$WS/$1/lib/test_calclib.py"
  printf '#!/bin/sh\npython3 -m unittest test_calclib\n' > "$WS/$1/lib/gate.sh"; chmod +x "$WS/$1/lib/gate.sh"
  # Like the demo repository: the gate's bytecode must not count as an untracked file
  # (landing refuses a worktree that is not clean).
  printf '__pycache__/\n*.pyc\n' > "$WS/$1/lib/.gitignore"
  git -C "$WS/$1/lib" add -A && git -C "$WS/$1/lib" -c user.name=demo -c user.email=demo@example.invalid commit -qm "lib: calculator"
  ln -s app/sandbar.project "$WS/$1/sandbar.project"
  "$S" project add "$WS/$1" >/dev/null
}
red_gate_two() { # make the lib gate red so the verification (and its rework) cannot go green
  printf '#!/bin/sh\npython3 -m unittest test_calclib\nexit 1\n' > "$WS/$1/lib/gate.sh"
  git -C "$WS/$1/lib" add -A && git -C "$WS/$1/lib" -c user.name=demo -c user.email=demo@example.invalid commit -qm "lib: red gate"
}
head_of_lib() { git -C "$WS/$1/lib" rev-parse main; }
nland_rows() { api "/v1/tasks/$1/activities" | python3 -c "import json,sys; print(len([a for a in json.load(sys.stdin) if a['kind']=='land']))"; }
ngreen_verify_rows() { api "/v1/tasks/$1/activities" | python3 -c "import json,sys; print(len([a for a in json.load(sys.stdin) if a['kind'].startswith('verify') and a['status']=='green']))"; }
