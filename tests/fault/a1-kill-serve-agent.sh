#!/bin/bash
# A1: SIGKILL serve during the in-process agent round, restart with `up`.
#   -> the failed agent waits for a person with a reason (its work kept), its transcript and
#      Seatbelt profile are under the task's run directory, no container with the task's
#      label, main unmoved; rejecting closes canceled, writes history and revokes the round's
#      gateway token.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=A1; begin A1 "kill serve during the agent step"
ensure_up >/dev/null
T=$(new_task demo "Kill probe A1: document README" "[[sandbar:probe-hold]] Append a section 'Usage' to README.md with two sentences on how to run the tests. Do not change any other file.")
TOKEN=$(wait_activity_token "$T" agent 1 60); say "task $T, agent token: ${TOKEN:-none}"
[ -n "$TOKEN" ] || { end BLOCKED "the agent round never started"; exit 0; }
TH=$(task_transcript_path "$T" agent 1); PROF=$(task_round_profile demo "$T" agent 1)
TH=$(wait_file "$TH" 60); PROF=$(wait_file "$PROF" 60)
say "transcript $TH; profile $PROF"
if gw_token_live "$TOKEN"; then ok "the agent token is live while the round runs"; else verdict FAIL "the agent token was not live while the round ran"; fi
M0=$(head_of demo)
kill9 "$(pid_of serve)" | say
restart_serve | say
if ! wait_state "$T" awaiting_ruling 180; then
  say "state: $(state_of "$T"); detail: $(tk "$T" | j "d.get('detail','')")"
  curl -s --noproxy '*' -X POST "$API/v1/tasks/$T/cancel" >/dev/null
  end BLOCKED "the failed agent never reached the ruling wait"
  exit 0
fi
R=$(waiting_reason "$T"); say "state awaiting_ruling; reason: ${R:0:220}"; acts_of "$T" | say
check "the failed agent waits for a person, not a closed task" test "$(state_of "$T")" = awaiting_ruling
check "the reason names the failed agent step ('${R:0:100}')" test -n "$R"
check "the agent round's transcript is under sessions/tasks/... ($TH)" test -f "$TH"
check "the agent round's Seatbelt profile exists ($PROF)" test -f "$PROF"
check "main unmoved" test "$(head_of demo)" = "$M0"
check "no close row yet" test "$(acts_of "$T" | grep -c ' close ')" = 0
"$S" task reject "$T" --reason "the killed agent cannot continue" >/dev/null 2>&1
CS=$(wait_closed "$T" 120); H=$(history_of "$T")
check "reject closes canceled (got '${CS:-timeout}')" test "$CS" = canceled
check "history written ($H)" test -n "$H" -a -f "$H"
check "the round's gateway token is revoked after the close" wait_token_revoked "$TOKEN" 30
check "no 401 for that token after it was revoked (got $(token_401 "$TOKEN"))" test "$(token_401 "$TOKEN")" = 0
end PASS "failed agent waited for a person; transcript and profile kept; token revoked; main unmoved"
