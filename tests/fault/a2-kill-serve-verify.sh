#!/bin/bash
# A2: SIGKILL serve during a verification step (slow gate: 15 s), restart with `up`.
#   -> completed after a fresh green row, canceled, or (when the lost verification is red)
#      waiting for a person; the agent round's transcript is kept, its Seatbelt profile was
#      written while the round ran (close removes the round's pi state, and the close row
#      says so), no container is left, and the agent round's token is revoked after the
#      task closes.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=A2; begin A2 "kill serve during the verification step"
ensure_up >/dev/null; mkws_slow slow
T=$(new_task slow "Kill probe A2: exact quotient" "In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
TOKEN=$(wait_activity_token "$T" agent 1 60); say "task $T, agent token: ${TOKEN:-none}"
TH=$(task_transcript_path "$T" agent 1)
TH=$(wait_file "$TH" 60)
# The round's control directory goes with the pi state when the task closes, so the
# profile is asserted here, while the round that wrote it is still running;
# wait_round_profile gives up within about a second of the task closing, instead of
# waiting out the file timeout.
PROF=$(wait_round_profile slow "$T" agent 1 60)
check "the agent round's Seatbelt profile exists while the round runs ($PROF)" test -f "$PROF"
V=$(wait_activity_open "$T" verify:tests 200); say "verification step: ${V:-not started}"
[ -n "$V" ] || { end BLOCKED "the verification step never opened"; exit 0; }
M0=$(head_of slow)
kill9 "$(pid_of serve)" | say
restart_serve | say
CS=$(wait_closed "$T" 150); say "close_state after restart: ${CS:-TIMEOUT}"
if [ -z "$CS" ] && wait_state "$T" awaiting_ruling 120; then
  R=$(waiting_reason "$T"); say "state awaiting_ruling; reason: ${R:0:220}"
  check "the lost verification left the task waiting for a person" test "$(state_of "$T")" = awaiting_ruling
  check "the waiting reason is named" test -n "$R"
  check "main is unmoved while waiting" test "$(head_of slow)" = "$M0"
  "$S" task reject "$T" --reason "the killed verification did not finish" >/dev/null 2>&1
  CS=$(wait_closed "$T" 120)
fi
if [ "$CS" = completed ]; then
  # allowed only when a NEW verification row went green on the landed commit's tree before landing
  say "main log since base:"; git -C "$WS/slow/app" log --format='  %h %s' "$M0..$(head_of slow)" | say
  NV=$(api "/v1/tasks/$T/activities" | j "sum(1 for a in d if a['kind']=='verify:tests' and a['status']=='green')")
  check "completed: a fresh green verification row exists (rows $NV) and main is the agent's commit" test "$NV" -ge 1 -a "$(head_of slow)" = "$(tk "$T" | j "d['worktrees'][0]['commit']")"
  check "main moved by exactly one commit" test "$(git -C "$WS/slow/app" rev-list --count "$M0..$(head_of slow)")" = 1
else
  check "task ends canceled after the lost verification (got '${CS:-timeout}')" test "$CS" = canceled
fi
acts_of "$T" | say; R=$(reason_of "$T"); [ "$CS" = canceled ] && check "close row has a reason ('${R:0:100}')" test -n "$R"
H=$(history_of "$T"); check "history written ($H)" test -n "$H" -a -f "$H"
check "the agent round's transcript is under sessions/tasks/... ($TH)" test -f "$TH"
CL=$(cleanup_of "$T"); check "the close row records that the round's pi state (with its profile) went" sh -c "grep -qx 'pi state removed' <<<'$CL'"
if [ -n "$TOKEN" ]; then
  check "the agent round's gateway token is revoked after the close" wait_token_revoked "$TOKEN" 30
  check "no 401 for that token after it was revoked (got $(token_401 "$TOKEN"))" test "$(token_401 "$TOKEN")" = 0
fi
[ "$CS" = canceled ] && check "main unmoved" test "$(head_of slow)" = "$M0"
end PASS "task $CS after the kill (verification attempt retried), transcript kept, token revoked"
