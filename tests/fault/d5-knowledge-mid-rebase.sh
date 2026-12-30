#!/bin/bash
# D5: knowledge repository left in the middle of a rebase with a conflict
#   -> history is written but not committed, and the task's status says why.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=D5; begin D5 "knowledge repository mid-rebase"
ensure_up >/dev/null; mkws_know know; K="$WS/know/knowledge"
# two conflicting edits of the same line; rebase of `feat` onto main stops on the conflict
git -C "$K" checkout -q -b feat main; echo "# knowledge (feat)" > "$K/README.md"; git -C "$K" -c user.name=demo -c user.email=demo@example.invalid commit -qam "feat readme"
git -C "$K" checkout -q main; echo "# knowledge (main)" > "$K/README.md"; git -C "$K" -c user.name=demo -c user.email=demo@example.invalid commit -qam "main readme"
git -C "$K" checkout -q feat; git -C "$K" -c user.name=demo -c user.email=demo@example.invalid rebase main >/dev/null 2>&1
say "rebase in progress: $([ -d "$K/.git/rebase-merge" ] && echo yes || echo NO)"
N0=$(git -C "$K" log --oneline | wc -l | tr -d ' ')
T=$(new_task know "D5: exact quotient" "In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
CS=$(wait_closed "$T" 240); SK=$(acts_of "$T" | grep " close " | awk '{print $5, $6, $7, $8, $9, $10, $11, $12}')
H=$(history_of "$T"); N1=$(git -C "$K" log --oneline | wc -l | tr -d ' ')
say "close_state: ${CS:-TIMEOUT}; close row says: $SK"
check "task completes (got '${CS:-timeout}')" test "$CS" = completed
check "history file written ($H)" test -f "$H"
check "history not committed (commits $N0 -> $N1)" test "$N0" = "$N1"
check "the close row says mid-rebase" sh -c "grep -qi 'rebase' <<<'$SK'"
check "task show says history not committed: mid-rebase" sh -c "\"$S\" task show '$T' | grep -qi 'history not committed: repository is mid-rebase'"
check "rebase still in progress (sandbar did not touch it)" test -d "$K/.git/rebase-merge"
git -C "$K" rebase --abort
end PASS "history written, not committed; task show: repository is mid-rebase"
