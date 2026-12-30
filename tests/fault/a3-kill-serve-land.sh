#!/bin/bash
# A3: SIGKILL serve the moment the task starts landing (landing runs on the host), restart with `up`.
#   -> the branch is unmoved or moved exactly once; the task is completed, or waits for a
#      person after the lost land (then rejecting closes it). Landing is guarded (CAS /
#      already-landed), never a blind second move.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=A3; begin A3 "kill serve during land"
ensure_up >/dev/null; mkws a3
T=$(new_task a3 "Kill probe A3: exact quotient" "In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
M0=$(head_of a3)
# Landing runs on the host in the control plane (no container since 261202-xs6L): the
# moment to kill is when the task enters the landing state.
wait_state "$T" landed 200; L=$?; say "task $T reached the landing state (rc $L)"
[ "$L" = 0 ] || { end BLOCKED "landing state never seen (too fast to hit)"; exit 0; }
kill9 "$(pid_of serve)" | say
restart_serve | say
CS=$(wait_closed "$T" 420); M1=$(head_of a3)
if [ -z "$CS" ] && wait_state "$T" awaiting_ruling 180; then
  R=$(waiting_reason "$T"); say "state awaiting_ruling; reason: ${R:0:200}"
  check "the lost landing waits for a person" test "$(state_of "$T")" = awaiting_ruling
  check "when waiting, main is unmoved" test "$M1" = "$M0"
  "$S" task reject "$T" --reason "the lost landing is retried later" >/dev/null 2>&1
  CS=$(wait_closed "$T" 120)
fi
say "close_state: ${CS:-TIMEOUT}; main $(git -C "$WS/a3/app" rev-parse --short $M0) -> $(git -C "$WS/a3/app" rev-parse --short $M1)"
say "land rows:"; acts_of "$T" | grep -E " land " | say
say "main log since base:"; git -C "$WS/a3/app" log --format='  %h %s' "$M0..$M1" | say
MOVED=$(git -C "$WS/a3/app" rev-list --count "$M0..$M1")
check "branch unmoved or moved exactly once (commits since base: $MOVED)" test "$MOVED" = 0 -o "$MOVED" = 1
check "task not left open (got '${CS:-timeout}')" test -n "$CS"
N=$(git -C "$WS/a3/app" log --format=%B "$M0..$M1" | grep -c "$T" || true)
check "at most one commit on main names the ticket ($N)" test "$N" -le 1
if [ "$MOVED" = 1 ]; then
  check "when moved: task completed and the worktree commit equals main" test "$CS" = completed -a "$(tk "$T" | j "d['worktrees'][0]['commit']")" = "$M1"
else
  check "when unmoved: task canceled after the wait" test "$CS" = canceled
fi
end PASS "land is atomic under a kill: $([ "$MOVED" = 1 ] && echo "moved once" || echo "unmoved"), task $CS"
