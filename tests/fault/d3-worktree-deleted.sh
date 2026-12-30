#!/bin/bash
# D3: the worktree directory of an open task deleted by hand (during the slow verification)
#   -> the step fails with a named error, the red verification opens the rework path, and the
#      failed rework waits for a person; main stays unmoved.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=D3; begin D3 "worktree deleted by hand"
ensure_up >/dev/null; mkws_slow slow
T=$(new_task slow "D3 probe: exact quotient" "In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
V=$(wait_activity_open "$T" verify:tests 200); [ -n "$V" ] || { end BLOCKED "the verification step never opened"; exit 0; }
rm -rf "$WS/slow/.sandbar/runs/$T/${T}-app"; say "worktree removed while the gate ran"
if ! wait_state "$T" awaiting_ruling 180; then
  say "state: $(state_of "$T"); detail: $(tk "$T" | j "d.get('detail','')")"
  curl -s --noproxy '*' -X POST "$API/v1/tasks/$T/cancel" >/dev/null
  end BLOCKED "the missing worktree never reached the ruling wait"
  exit 0
fi
R=$(waiting_reason "$T"); say "state awaiting_ruling; reason: ${R:0:260}"
check "the task waits for a person after the worktree loss" test "$(state_of "$T")" = awaiting_ruling
check "the reason names the failing step or the missing worktree" sh -c "grep -qi 'verify\|mount\|worktree\|rework' <<<'$R'"
check "main unmoved" test -z "$(tk "$T" | j "d['worktrees'][0]['commit'] or ''")"
"$S" task reject "$T" --reason "the worktree was deleted by hand" >/dev/null 2>&1
wait_closed "$T" 60 >/dev/null
end PASS "missing worktree: step fails, the task waits for a person; main unmoved"
