#!/bin/bash
# A6: kill serve three times in a row on the same task (within its heartbeat window).
#   -> a definite state (the failed agent waits for a person); the activity table has no
#      duplicate rows for the same step; rejecting closes it once with history, revokes the
#      agent token and leaves no container. The round's profile is asserted while the round
#      runs: close removes the round's pi state (the close row says so).
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=A6; begin A6 "kill serve three times on one task"
ensure_up >/dev/null
T=$(new_task demo "Kill probe A6: document README" "[[sandbar:probe-hold]] Append a section 'Usage' to README.md with two sentences on how to run the tests. Do not change any other file.")
TOKEN=$(wait_activity_token "$T" agent 1 60); [ -n "$TOKEN" ] || { end BLOCKED "the agent round never started"; exit 0; }
TH=$(task_transcript_path "$T" agent 1)
TH=$(wait_file "$TH" 60)
# The round's control directory goes with the pi state when the task closes, so the
# profile is asserted here, while the round that wrote it is still running;
# wait_round_profile gives up within about a second of the task closing, instead of
# waiting out the file timeout.
PROF=$(wait_round_profile demo "$T" agent 1 60)
check "the agent round's Seatbelt profile exists while the round runs ($PROF)" test -f "$PROF"
M0=$(head_of demo)
for i in 1 2 3; do kill9 "$(pid_of serve)" >/dev/null; sleep 2; restart_serve | say; done
if ! wait_state "$T" awaiting_ruling 240; then
  CS=$(wait_closed "$T" 60)
  say "state: $(state_of "$T") close_state: ${CS:-none}"
  check "a definite end state (waiting or closed)" test -n "$(state_of "$T")"
else
  R=$(waiting_reason "$T"); say "state awaiting_ruling; reason: ${R:0:200}"
  check "three kills leave a definite waiting state" test "$(state_of "$T")" = awaiting_ruling
  say "activity rows:"; acts_of "$T" | say
  NA=$(acts_of "$T" | grep -c " agent "); check "one agent row (got $NA)" test "$NA" = 1
  check "no two rows of the same kind and round" test "$(acts_of "$T" | awk '{print $2, $4}' | sort | uniq -d | wc -l | tr -d ' ')" = 0
  check "no close row while waiting" test "$(acts_of "$T" | grep -c ' close ')" = 0
  check "main unmoved" test "$(head_of demo)" = "$M0"
  "$S" task reject "$T" --reason "the three kills ended the agent" >/dev/null 2>&1
  CS=$(wait_closed "$T" 120)
fi
NC=$(acts_of "$T" | grep -c " close "); NA=$(acts_of "$T" | grep -c " agent ")
check "one close row (got $NC)" test "$NC" = 1; check "one agent row (got $NA)" test "$NA" = 1
check "no two rows of the same kind and round" test "$(acts_of "$T" | awk '{print $2, $4}' | sort | uniq -d | wc -l | tr -d ' ')" = 0
H=$(history_of "$T"); check "history written once ($H)" test -f "$H"
check "exactly one serve process" test "$(ps eww -axo command= | grep -F "SANDBAR_HOME=$SANDBAR_HOME" | grep -c "sandbar serve")" = 1
check "main unmoved" test "$(head_of demo)" = "$M0"
check "the agent round's transcript is under sessions/tasks/... ($TH)" test -f "$TH"
CL=$(cleanup_of "$T"); check "the close row records that the round's pi state (with its profile) went" sh -c "grep -qx 'pi state removed' <<<'$CL'"
check "the agent token is revoked after the close" wait_token_revoked "$TOKEN" 30
check "no 401 for that token after it was revoked (got $(token_401 "$TOKEN"))" test "$(token_401 "$TOKEN")" = 0
end PASS "three kills: one definite wait, no duplicate rows; reject closed once with history, token revoked"
