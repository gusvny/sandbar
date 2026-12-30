#!/bin/bash
# P2: reject while waiting -> canceled, the reason on the task, main unmoved, no task
#   worktree remains.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=P2; begin P2 "reject while waiting"
ensure_up >/dev/null
mkws_approval p2; sleep 2
DIV="In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests."
M0=$(head_of p2)
T=$(new_task p2 "P2: exact quotient" "$DIV")
if [ -z "$T" ]; then end BLOCKED "task new failed"; exit 0; fi
say "task $T; main $(git -C "$WS/p2/app" rev-parse --short main)"
if ! wait_state "$T" awaiting_ruling 150; then
  say "state: $(state_of "$T"); $(tk "$T" | j "d.get('detail','')")"
  curl -s --noproxy '*' -X POST "$API/v1/tasks/$T/cancel" >/dev/null
  end BLOCKED "task never reached awaiting_ruling"
  exit 0
fi
OUT=$("$S" task reject "$T" --reason "not wanted" 2>&1); RC=$?; say "reject (exit $RC): $(echo "$OUT" | tr '\n' '|')"
CS=$(wait_closed "$T" 120); M1=$(head_of p2); R=$(reason_of "$T")
SHOW=$("$S" task show "$T" 2>&1)
check "reject succeeds (exit $RC)" test "$RC" = 0
check "the task is closed canceled (got '${CS:-timeout}')" test "$CS" = canceled
check "the reason is on the task ('${R}')" test "$R" = "not wanted"
check "task show prints the reason" sh -c 'echo "$1" | grep -q "reason not wanted"' _ "$SHOW"
check "main is unmoved (main $M0 -> $M1)" test "$M1" = "$M0"
check "no task worktree remains ($(nworktrees p2) in git worktree list)" test "$(nworktrees p2)" = 0
check "the task's worktree directory is gone" test ! -d "$WS/p2/.sandbar/runs/$T/${T}-app"
end PASS "reject -> canceled with reason 'not wanted'; main unmoved; worktrees gone"
