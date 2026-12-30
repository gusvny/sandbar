#!/bin/bash
# E4: down while an in-process task agent runs -> the round stops with the worker; after the
#   next `up` the failed agent step waits for a person with the reason (nothing lands); its
#   transcript/profile remain, no container exists, its token is revoked, and rejecting
#   closes canceled and writes history.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=E4; begin E4 "down while a task runs"
ensure_up >/dev/null
T=$(new_task demo "E4 probe: document README" "[[sandbar:probe-hold]] Append a section 'Usage' to README.md with two sentences on how to run the tests. Do not change any other file.")
TOKEN=$(wait_activity_token "$T" agent 1 60); [ -n "$TOKEN" ] || { end BLOCKED "the agent round never started"; exit 0; }
TH=$(task_transcript_path "$T" agent 1); PROF=$(task_round_profile demo "$T" agent 1)
TH=$(wait_file "$TH" 60); PROF=$(wait_file "$PROF" 60)
M0=$(head_of demo)
"$S" down | tail -1 | say; sleep 1
"$S" up | tail -1 | say; refresh_plane_urls
if ! wait_state "$T" awaiting_ruling 180; then
  say "state: $(state_of "$T"); detail: $(tk "$T" | j "d.get('detail','')")"
  curl -s --noproxy '*' -X POST "$API/v1/tasks/$T/cancel" >/dev/null
  end BLOCKED "the failed agent never reached the ruling wait"
  exit 0
fi
R=$(waiting_reason "$T"); say "state awaiting_ruling; reason: ${R:0:220}"
check "the task waits for a person after up" test "$(state_of "$T")" = awaiting_ruling
check "reason given" test -n "$R"
check "main unmoved" test "$(head_of demo)" = "$M0"
check "the agent round's transcript is under sessions/tasks/... ($TH)" test -f "$TH"
check "the agent round's Seatbelt profile exists ($PROF)" test -f "$PROF"
"$S" task reject "$T" --reason "the down stopped the agent" >/dev/null 2>&1
CS=$(wait_closed "$T" 120); H=$(history_of "$T")
check "reject closes canceled (got '${CS:-timeout}')" test "$CS" = canceled
check "history written ($H)" test -n "$H" -a -f "$H"
check "the agent token is revoked after the close" wait_token_revoked "$TOKEN" 30
check "no 401 for that token after it was revoked (got $(token_401 "$TOKEN"))" test "$(token_401 "$TOKEN")" = 0
end PASS "down stopped the in-process agent; transcript/profile kept; failed agent waited after up; token revoked"
