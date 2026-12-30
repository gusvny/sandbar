#!/bin/bash
# B1: cancel during the in-process agent step -> canceled, no landing, no container, the
#   round's transcript/profile kept and its gateway token revoked; second cancel 409.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=B1; begin B1 "cancel during the agent step"
ensure_up >/dev/null; M0=$(head_of demo)
T=$(new_task demo "Cancel probe B1: document README" "[[sandbar:probe-hold]] Append a section 'Usage' to README.md with two sentences on how to run the tests. Do not change any other file.")
TOKEN=$(wait_activity_token "$T" agent 1 60); [ -n "$TOKEN" ] || { end BLOCKED "the agent round never started"; exit 0; }
TH=$(task_transcript_path "$T" agent 1); PROF=$(task_round_profile demo "$T" agent 1)
TH=$(wait_file "$TH" 60); PROF=$(wait_file "$PROF" 60)
PROF_SEEN=no; [ -f "$PROF" ] && PROF_SEEN=yes   # the close removes the control directory, so look now
sleep 1; "$S" task cancel "$T" | say
sleep 3; CS=$(close_of "$T"); H=$(history_of "$T")
check "close_state canceled (got '$CS')" test "$CS" = canceled
check "the agent round's transcript is under sessions/tasks/... ($TH)" test -f "$TH"
check "the agent round's Seatbelt profile existed while the round ran ($PROF)" test "$PROF_SEEN" = yes
check "the agent token is revoked after the cancel" wait_token_revoked "$TOKEN" 30
check "no landing: main unmoved and worktree commit empty" test "$(head_of demo)" = "$M0" -a -z "$(tk "$T" | j "d['worktrees'][0]['commit'] or ''")"
check "history written ($H)" test -f "$H"
CODE=$(api_code -X POST "$API/v1/tasks/$T/cancel"); check "second cancel answers 409 (got $CODE)" test "$CODE" = 409
end PASS "canceled, transcript kept, token revoked, main unmoved, second cancel 409"
