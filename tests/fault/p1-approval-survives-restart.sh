#!/bin/bash
# P1: a task waiting for approval survives `sandbar down` / `up`, then `task approve`
#   lands it and the task completes.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=P1; begin P1 "approval wait survives a restart"
ensure_up >/dev/null
mkws_approval p1; sleep 2
DIV="In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests."
M0=$(head_of p1)
T=$(new_task p1 "P1: exact quotient" "$DIV")
if [ -z "$T" ]; then end BLOCKED "task new failed"; exit 0; fi
say "task $T; main $(git -C "$WS/p1/app" rev-parse --short main)"
if ! wait_state "$T" awaiting_ruling 150; then
  say "state: $(state_of "$T"); $(tk "$T" | j "d.get('detail','')")"
  curl -s --noproxy '*' -X POST "$API/v1/tasks/$T/cancel" >/dev/null
  end BLOCKED "task never reached awaiting_ruling"
  exit 0
fi
A=$(tk "$T" | j "str(d['approval']['required'])+'/'+str(d['approval']['waiting'])")
say "approval required/waiting: $A"
check "the task waits for approval (required/waiting $A)" test "$A" = True/True
check "main is unmoved while waiting" test "$(head_of p1)" = "$M0"
"$S" down | tail -1 | say; sleep 1
"$S" up | tail -1 | say; refresh_plane_urls
"$S" status | tail -1 | say
STATE=$(state_of "$T"); say "state after down/up: ${STATE:-none}"
check "the task is still waiting after the restart (got '${STATE:-none}')" test "$STATE" = awaiting_ruling
check "main is still unmoved after the restart" test "$(head_of p1)" = "$M0"
OUT=$("$S" task approve "$T" 2>&1); RC=$?; say "approve (exit $RC): $(echo "$OUT" | tr '\n' '|')"
CS=$(wait_closed "$T" 120); M1=$(head_of p1)
check "approve succeeds (exit $RC)" test "$RC" = 0
check "approve lands it: completed (got '${CS:-timeout}')" test "$CS" = completed
check "main moved after the approval" test "$M1" != "$M0"
check "no task worktree remains ($(nworktrees p1) in git worktree list)" test "$(nworktrees p1)" = 0
end PASS "wait survived down/up; approve -> completed; main $(git -C "$WS/p1/app" rev-parse --short $M1), worktrees gone"
