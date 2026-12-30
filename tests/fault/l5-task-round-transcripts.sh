#!/bin/bash
# L5: a completed task has a transcript for its agent round and its review round under
#   sessions/tasks/..., both sandbox profiles were written under the run state while their
#   round ran (close removes the round's pi state, and the close row says so), and
#   `task show` says nothing about containers for either round.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=L5; begin L5 "agent and review round transcripts, no container rows"
ensure_up >/dev/null
mkws l5 '

review_timeout = 120

[roles.reviewer]
agent = "pi"
model = "deepseek-v4-pro"
permission = "read-only"'
T=$(new_task l5 "L5: add a Usage section" "[[sandbar:agent-done]] [[sandbar:review-clean]] Append a Usage section to README.md with one sentence on how to run the tests. Do not change any test.")
if [ -z "$T" ]; then end BLOCKED "task new failed"; exit 0; fi
say "task $T; main $(git -C "$WS/l5/app" rev-parse --short main)"
A_TH=$(task_transcript_path "$T" agent 1); R_TH=$(task_transcript_path "$T" review 1)
A_PROF=$(task_round_profile l5 "$T" agent 1); R_PROF=$(task_round_profile l5 "$T" review 1)
# Each round's control directory lives under <run>/state and goes with the pi state when the
# task closes, so each profile is asserted while its round runs. The transcripts stay under
# sessions/tasks/... after the close.
A_PROF=$(wait_round_profile l5 "$T" agent 1 120)
check "the agent round's Seatbelt profile exists while the agent round runs ($A_PROF)" test -f "$A_PROF"
R_PROF=$(wait_round_profile l5 "$T" review 1 300)
check "the review round's Seatbelt profile exists while the review round runs ($R_PROF)" test -f "$R_PROF"
# Wait for the review transcript itself: a review that fails still writes its round file, so
# this is about the record, not about the verdict.
for i in $(seq 1 600); do [ -f "$A_TH" ] && [ -f "$R_TH" ] && break; [ -n "$(close_of "$T")" ] && break; sleep 0.5; done
CS=$(wait_closed "$T" 300); say "close_state: ${CS:-timeout}"
check "the agent round's transcript is under sessions/tasks/... ($A_TH)" test -f "$A_TH"
check "the review round's transcript is under sessions/tasks/... ($R_TH)" test -f "$R_TH"
CL=$(cleanup_of "$T"); check "the close row records that both rounds' pi state (with their profiles) went" sh -c "grep -qx 'pi state removed' <<<'$CL'"
check "the review round is recorded on the task" test "$(tk "$T" | j "int((d.get('review') or {}).get('rounds') or 0)")" -ge 1
SHOW=$("$S" task show "$T" 2>&1)
say "task show: $(echo "$SHOW" | grep -Ei 'container|sandbar-.*(run_agent|review)' || echo 'no container lines')"
check "task show prints nothing about run_agent/review containers" sh -c '! echo "$1" | grep -Eqi "sandbar-.*(run_agent|review)|container"' _ "$SHOW"
for kind in agent review; do
  TOKEN=$(activity_token "$T" "$kind" 1)
  if [ -n "$TOKEN" ]; then
    if wait_token_revoked "$TOKEN" 30; then ok "$kind round token $TOKEN revoked"; else verdict FAIL "$kind round token $TOKEN is still live"; fi
    check "no 401 for the $kind round's token (got $(token_401 "$TOKEN"))" test "$(token_401 "$TOKEN")" = 0
  fi
done
end PASS "agent-1 and review-1 transcripts kept; both profiles written while their round ran; task show has no container lines; tokens revoked"
