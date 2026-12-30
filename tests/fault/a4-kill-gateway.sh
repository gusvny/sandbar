#!/bin/bash
# A4: SIGKILL the gateway during the agent step.
#   -> the agent step fails and the task waits for a person with a reason, no automatic
#      retry; `up` brings the gateway back and the next task completes.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=A4; begin A4 "kill the gateway during the agent step"
ensure_up >/dev/null
T=$(new_task demo "Kill probe A4: document README" "[[sandbar:probe-gateway]] Append a section 'Usage' to README.md with two sentences on how to run the tests. Do not change any other file.")
TOKEN=$(wait_activity_token "$T" agent 1 60); [ -n "$TOKEN" ] || { end BLOCKED "the agent round never started"; exit 0; }
TH=$(task_transcript_path "$T" agent 1); PROF=$(task_round_profile demo "$T" agent 1)
TH=$(wait_file "$TH" 60); PROF=$(wait_file "$PROF" 60)
kill9 "$(pid_of gateway)" | say
if ! wait_state "$T" awaiting_ruling 240; then
  say "state: $(state_of "$T"); detail: $(tk "$T" | j "d.get('detail','')")"
  curl -s --noproxy '*' -X POST "$API/v1/tasks/$T/cancel" >/dev/null
  end BLOCKED "the failed agent never reached the ruling wait"
  exit 0
fi
R=$(waiting_reason "$T"); say "state awaiting_ruling; reason: ${R:0:220}"
check "the task waits for a person after the gateway died" test "$(state_of "$T")" = awaiting_ruling
check "the reason names the failure ('${R:0:100}')" test -n "$R"
NA=$(acts_of "$T" | grep -c " agent "); check "no automatic retry of the agent (agent rows: $NA)" test "$NA" = 1
check "the agent round's transcript is under sessions/tasks/... ($TH)" test -f "$TH"
check "the agent round's Seatbelt profile exists ($PROF)" test -f "$PROF"
"$S" task reject "$T" --reason "the gateway death ended the agent" >/dev/null 2>&1
wait_closed "$T" 60 >/dev/null
UP=$("$S" up); say "$UP" | tail -1; check "up starts the gateway again" grep -q "gateway *started" <<<"$UP"
check "status all green" sh -c "\"$S\" status | tail -1 | grep -q 'all green'"
mkws demo
T2=$(new_task demo "After gateway restart: exact quotient" "In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
CS2=$(wait_closed "$T2" 240); check "the next task completes (got '${CS2:-timeout}')" test "$CS2" = completed
end PASS "gateway death: agent fails and the task waits, no retry; next task completes"
