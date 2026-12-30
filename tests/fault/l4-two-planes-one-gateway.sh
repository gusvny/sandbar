#!/bin/bash
# L4: two control planes sharing one gateway (the stray-process incident of 261202). A second
#   serve on a scratch home points its gateway admin at the first plane's gateway -- sharing
#   it deliberately, with SANDBAR_GATEWAY_FOREIGN=ok, which the foreign-gateway guard
#   otherwise refuses by name -- and runs its 30 s reconcile loop. A task on the first plane
#   keeps its live token: the second plane must leave a token it cannot prove is its own
#   alone.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=L4; begin L4 "a second control plane leaves the first plane's token alone"
ensure_up >/dev/null; mkws l4
HOME2="$SCRATCH/home2"; T2PORT=$((PORT_TEMPORAL + 1)); T2UI=$((PORT_TEMPORAL_UI + 1)); API2PORT=$((PORT_API + 1))   # one above this run's port set
rm -rf "$HOME2"; mkdir -p "$HOME2/log"
SERVE2_PID=""; TEMPORAL2_PID=""
cleanup2() {
  [ -n "${SERVE2_PID:-}" ] && { kill "$SERVE2_PID" 2>/dev/null; wait "$SERVE2_PID" 2>/dev/null; }
  [ -n "${TEMPORAL2_PID:-}" ] && { kill "$TEMPORAL2_PID" 2>/dev/null; wait "$TEMPORAL2_PID" 2>/dev/null; }
}
trap cleanup2 EXIT
TB=$(command -v temporal 2>/dev/null || true)
[ -n "$TB" ] || { end BLOCKED "the temporal binary is not on PATH"; exit 0; }
env SANDBAR_HOME="$HOME2" "$TB" server start-dev --ip 127.0.0.1 --port "$T2PORT" --ui-port "$T2UI" --db-filename "$HOME2/temporal.db" --log-level warn > "$EV/l4-temporal2.log" 2>&1 & TEMPORAL2_PID=$!
for i in $(seq 1 80); do lsof -nP -iTCP:"$T2PORT" -sTCP:LISTEN >/dev/null 2>&1 && break; sleep 0.25; done
if ! lsof -nP -iTCP:"$T2PORT" -sTCP:LISTEN >/dev/null 2>&1; then end BLOCKED "the second Temporal did not start"; exit 0; fi
env SANDBAR_HOME="$HOME2" TEMPORAL_ADDRESS="http://127.0.0.1:$T2PORT" SANDBAR_API_PORT="$API2PORT" SANDBAR_GATEWAY_ADMIN="$GWA" SANDBAR_GATEWAY_PROXY="$GW" SANDBAR_GATEWAY_FOREIGN=ok "$S" serve > "$EV/l4-serve2.log" 2>&1 & SERVE2_PID=$!
for i in $(seq 1 120); do [ "$(curl -s --noproxy '*' -o /dev/null -w '%{http_code}' "http://127.0.0.1:$API2PORT/v1/status" 2>/dev/null)" = 200 ] && break; sleep 0.25; done
if [ "$(curl -s --noproxy '*' -o /dev/null -w '%{http_code}' "http://127.0.0.1:$API2PORT/v1/status" 2>/dev/null)" != 200 ]; then
  say "second serve log: $(tail -5 "$EV/l4-serve2.log" | tr '\n' '|')"
  end BLOCKED "the second control plane did not start"
  exit 0
fi
SECOND_START=$(date +%s); say "second control plane: api $API2PORT, temporal $T2PORT, gateway $GWA; pid $SERVE2_PID"
T=$(new_task l4 "L4: keep the first plane's token alive" "[[sandbar:probe-hold]] Run the bash command 'sleep 60' once, then report blocked with summary l4. Change nothing.")
TOKEN=$(wait_activity_token "$T" agent 1 90); say "task $T, first-plane token: ${TOKEN:-none}"
[ -n "$TOKEN" ] || { end BLOCKED "the first plane's agent round never started"; exit 0; }
check "the first plane's token is live while its agent runs" gw_token_live "$TOKEN"
# The second plane reconciles at start and then every 30 s; the first plane's token exists
# only after its task started, so wait for the reconcile line that names it instead of for a
# fixed elapsed time. That line is the second plane's own record that it saw the token and
# left it alone.
LEFT_ALONE=""
for i in $(seq 1 160); do
  LEFT_ALONE=$(grep 'left .*gateway token(s) alone' "$EV/l4-serve2.log" 2>/dev/null | grep -F "$TOKEN" | tail -1)
  [ -n "$LEFT_ALONE" ] && break
  sleep 0.5
done
say "second plane reconcile after $(( $(date +%s) - SECOND_START )) s: ${LEFT_ALONE:0:240}"
[ -z "$LEFT_ALONE" ] && say "second serve log: $(tail -5 "$EV/l4-serve2.log" | tr '\n' '|')"
check "the second plane's reconcile saw the first plane's token and left it alone" test -n "$LEFT_ALONE"
check "the first plane's token survived the second plane's reconcile" gw_token_live "$TOKEN"
# The canned model holds the round open (probe-hold), so the task is open unless something
# went wrong here. `close_state` is empty while a task is open; it is never the word "closed".
check "the first plane's task is still open while both planes are up (close_state '$(close_of "$T")')" test -z "$(close_of "$T")"
check "no 401 for the token while both planes are up (got $(token_401 "$TOKEN"))" test "$(token_401 "$TOKEN")" = 0
"$S" task cancel "$T" >/dev/null 2>&1
CS=$(wait_closed "$T" 20)
if [ -z "$CS" ] && wait_state "$T" awaiting_ruling 30; then
  # A control plane without the STOP/CANCEL split stops the round on cancel and leaves the
  # task waiting for a person; a person's reject closes it, so this scenario leaves no open
  # task behind either way.
  "$S" task reject "$T" --reason "the shared-gateway check is done" >/dev/null 2>&1
  CS=$(wait_closed "$T" 60)
fi
say "the first plane's task: ${CS:-timeout}"
check "the first plane's task closed" test -n "$CS"
check "the first plane's token is revoked after its task closes" wait_token_revoked "$TOKEN" 30
cleanup2; SERVE2_PID=""; TEMPORAL2_PID=""
say "second control plane stopped; first plane still up"
"$S" status | tail -1 | say
check "the first control plane is still all green" sh -c '"$1" status | tail -1 | grep -q "all green"' _ "$S"
end PASS "the second plane's reconcile left the first plane's live token alone; the first task was not revoked until it closed"
