#!/bin/bash
# D1: Temporal's database deleted while everything is stopped; the control plane database kept.
#   -> on `up`, reconciliation closes the orphaned open task as canceled with the reason; a new
#      task completes. The round's profile was asserted while the round ran: the close removes
#      the round's pi state.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=D1; begin D1 "Temporal database deleted"
ensure_up >/dev/null
T=$(new_task demo "D1 probe: document README" "[[sandbar:probe-hold]] Append a section 'Usage' to README.md with two sentences on how to run the tests. Do not change any other file.")
TOKEN=$(wait_activity_token "$T" agent 1 60); [ -n "$TOKEN" ] || { end BLOCKED "the agent round never started"; exit 0; }
TH=$(task_transcript_path "$T" agent 1)
TH=$(wait_file "$TH" 60)
# The profile is asserted while the round is still open: the close after the restart takes
# the round's pi state (and the profile with it). wait_round_profile gives up within about a
# second of the task closing, instead of waiting out the file timeout.
PROF=$(wait_round_profile demo "$T" agent 1 60)
check "the agent round's Seatbelt profile exists while the round runs ($PROF)" test -f "$PROF"
"$S" down | tail -1 | say
say "temporal files: $(ls "$SANDBAR_HOME" | grep -i temporal | tr '\n' ' ')"; rm -f "$SANDBAR_HOME"/temporal.db*
"$S" up | say
CS=$(wait_closed "$T" 90); R=$(reason_of "$T"); H=$(history_of "$T")
say "close_state: ${CS:-TIMEOUT}; reason: ${R:0:200}"
check "orphaned open task closed as canceled (got '${CS:-timeout}')" test "$CS" = canceled
check "reason says the workflow is gone" sh -c "grep -q 'gone' <<<'$R'"
check "history written ($H)" test -f "$H"
check "the agent round's transcript is under sessions/tasks/... ($TH)" test -f "$TH"
CL=$(cleanup_of "$T"); check "the close row records that the round's pi state (with its profile) went" sh -c "grep -qx 'pi state removed' <<<'$CL'"
mkws demo
T2=$(new_task demo "After Temporal loss: exact quotient" "In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
CS2=$(wait_closed "$T2" 240); check "a new task completes (got '${CS2:-timeout}')" test "$CS2" = completed
end PASS "orphan closed as canceled with reason, history written, new task completes"
