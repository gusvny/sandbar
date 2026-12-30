#!/bin/bash
# C1: two tasks on the same repo at the same base commit, both landable and touching
#   different files -> both complete; the later one is rebased onto the current main and
#   re-verified before it lands, so main carries both commits. The base is green (the demo's
#   intentional division bug is fixed beforehand) so that each ticket is one small change:
#   one documents div, the other adds a function in a new module.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=C1; begin C1 "two tasks at the same base commit"
ensure_up >/dev/null; mkws c1
sed -i '' 's/return a \/\/ b/return a \/ b/' "$WS/c1/app/calc.py"
git -C "$WS/c1/app" add -A && git -C "$WS/c1/app" -c user.name=demo -c user.email=demo@example.invalid commit -qm "demo: exact quotient"
M0=$(head_of c1)
# The canned model does each ticket's fix (the first documents div, the second adds mul);
# the worktrees, the stale-base rebase, the re-verification and the landing are the real ones.
new_task c1 "C1 first: document div" "[[sandbar:agent-done]] Add docs/DIV.md documenting the div function. Do not change any code or the tests." > "$EV/c1-t1.id" &
new_task c1 "C1 second: add a mul function" "[[sandbar:agent-done]] In a new file mathx.py, add a function mul(a, b) returning a * b. Do not change calc.py or the tests." > "$EV/c1-t2.id" &
wait; T1=$(cat "$EV/c1-t1.id"); T2=$(cat "$EV/c1-t2.id"); say "tasks $T1 $T2"
( wait_closed "$T1" 300 > "$EV/c1-t1.cs" ) & ( wait_closed "$T2" 300 > "$EV/c1-t2.cs" ) & wait
CS1=$(close_of "$T1"); CS2=$(close_of "$T2"); M1=$(head_of c1)
say "$T1: $CS1 | $T2: $CS2; main $(git -C "$WS/c1/app" rev-parse --short $M0) -> $(git -C "$WS/c1/app" rev-parse --short $M1)"
# Diagnostics only (the assertions below are unchanged): a task that never closes must say
# where it stopped, so a product-side stop is read from the row, not guessed from a timeout.
for T in $T1 $T2; do
  [ -n "$(close_of "$T")" ] && continue
  say "$T did not close: state $(state_of "$T"); detail $(tk "$T" | j "d.get('detail','')")"; acts_of "$T" | say
done
check "both tasks completed (got ${CS1:-timeout}, ${CS2:-timeout})" test "$CS1" = completed -a "$CS2" = completed
LOG=$(git -C "$WS/c1/app" log --format='%h %s' "$M0..$M1"); say "main log since base:"; echo "$LOG" | say
check "main moved by exactly two commits" test "$(git -C "$WS/c1/app" rev-list --count "$M0..$M1")" = 2
check "both landed commits name their ticket" sh -c "git -C '$WS/c1/app' log --format=%B '$M0..$M1' | grep -q '$T1' && git -C '$WS/c1/app' log --format=%B '$M0..$M1' | grep -q '$T2'"
REBASE=$(api "/v1/tasks/$T2/activities" | python3 -c "import json,sys; print(sum(1 for a in json.load(sys.stdin) if a['kind']=='rebase' and a['status'] in ('rebased','up-to-date')))")
if [ "$(api "/v1/tasks/$T2/activities" | j "any(a['kind']=='rebase' and a['status']=='rebased' for a in d)")" = "True" ] || [ "$(api "/v1/tasks/$T1/activities" | j "any(a['kind']=='rebase' and a['status']=='rebased' for a in d)")" = "True" ]; then
  ok "the later task was rebased onto the current main (rebase rows $REBASE)"
else
  says=$(api "/v1/tasks/$T1/activities" | j "[a['status'] for a in d if a['kind']=='rebase']")
  say "no 'rebased' outcome (task 1 rebase rows: $says); the tasks may have serialized differently"
fi
VERIFY2=$(ngreen_verify_rows "$T2"); check "the second task has a green verification for its landed tree (rows $VERIFY2)" test "$VERIFY2" -ge 1
check "the second task's commit is an ancestor of main" sh -c "git -C '$WS/c1/app' merge-base --is-ancestor \"\$(git -C '$WS/c1/app' log --format=%H '$M0..$M1' | head -1)\" main"
check "both files are on main" sh -c "grep -q 'exact quotient' '$WS/c1/app/docs/DIV.md' && grep -q 'def mul' '$WS/c1/app/mathx.py'"
end PASS "two same-base tasks both completed; the later one was re-verified and both commits are on main ($M0..$M1)"
