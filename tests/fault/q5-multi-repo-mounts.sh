#!/bin/bash
# Q5: a task on a two-repository demo project changes BOTH repositories -> both commits land
#   on both mains.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=Q5; begin Q5 "multi-repository task changes both repositories"
ensure_up >/dev/null; mkws_two q5
# The canned model changes every worktree of the task; the workflow, verification and
# landing are the real ones.
A0=$(head_of q5); L0=$(head_of_lib q5)
DESC="[[sandbar:agent-multi]] This task changes both repositories. In the app repository (mounted at /work/repo and /work/app), append a line 'Q5 multi-repository change' to README.md. In the lib repository (mounted at /work/lib), create README.md containing 'Q5 multi-repository change'. Do not change any test."
T=$(new_task q5 "Q5: change both repositories" "$DESC")
if [ -z "$T" ]; then end BLOCKED "task new failed"; exit 0; fi
say "task $T; app $(git -C "$WS/q5/app" rev-parse --short main), lib $(git -C "$WS/q5/lib" rev-parse --short main)"
CS=$(wait_closed "$T" 300); A1=$(head_of q5); L1=$(head_of_lib q5)
say "close_state: ${CS:-TIMEOUT}; reason: $(reason_of "$T" | cut -c1-200)"
say "app $A0 -> $A1; lib $L0 -> $L1"
check "task completed (got '${CS:-timeout}')" test "$CS" = completed
check "app landed exactly one commit" test "$(git -C "$WS/q5/app" rev-list --count "$A0..$A1")" = 1
check "lib landed exactly one commit" test "$(git -C "$WS/q5/lib" rev-list --count "$L0..$L1")" = 1
check "both landed commits name the ticket" sh -c "git -C '$WS/q5/app' log -1 --format=%B main | grep -q '$T' && git -C '$WS/q5/lib' log -1 --format=%B main | grep -q '$T'"
check "the task records a commit for both repositories" test -n "$(tk "$T" | j "d['worktrees'][0]['commit'] or ''")" -a -n "$(tk "$T" | j "d['worktrees'][1]['commit'] or ''")"
check "both land rows are green (got $(api "/v1/tasks/$T/activities" | j "sum(1 for a in d if a['kind']=='land' and a['status']=='green')"))" test "$(api "/v1/tasks/$T/activities" | j "sum(1 for a in d if a['kind']=='land' and a['status']=='green')")" = 2
check "both main checkouts have the new line" sh -c "grep -q 'Q5 multi-repository change' '$WS/q5/app/README.md' && grep -q 'Q5 multi-repository change' '$WS/q5/lib/README.md'"
check "no worktree of the task remains" test "$(git -C "$WS/q5/app" worktree list | grep -c "$T")" = 0 -a "$(git -C "$WS/q5/lib" worktree list | grep -c "$T")" = 0
end PASS "both repositories changed and landed: app $A0->$A1, lib $L0->$L1"
