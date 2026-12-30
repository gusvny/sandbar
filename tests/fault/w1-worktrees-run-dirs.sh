#!/bin/bash
# W1: close removes the task's worktrees (every repository, every outcome) and its Pi state,
#   keeps the run directory; a dirty main checkout is left alone by the post-landing refresh
#   and the landing row says so; `up` prunes run directories older than 7 days.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=W1; begin W1 "worktrees and run directories"
ensure_up >/dev/null; mkws_two w1
# --- completed task, with a DIRTY main checkout in app: the landing must not touch it
echo "uncommitted note" >> "$WS/w1/app/README.md"; git -C "$WS/w1/app" status --porcelain | say
T=$(new_task w1 "W1: exact quotient" "[[sandbar:agent-done]] In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
CS=$(wait_closed "$T" 240); R=$(reason_of "$T")
say "close_state: ${CS:-TIMEOUT}; reason: ${R:0:160}"
check "task completed (got '${CS:-timeout}')" test "$CS" = completed
NOTE=$(api "/v1/tasks/$T/activities" | python3 -c "import json,sys; l=[a for a in json.load(sys.stdin) if a['kind']=='land']; print(((l[-1].get('result') or {}).get('main_checkout')) if l else '')")
say "land row main_checkout: ${NOTE:0:200}"
check "the landing row records that the dirty checkout was left alone" sh -c "grep -q 'left alone: the checkout has uncommitted work' <<<'$NOTE'"
check "the dirty checkout kept its uncommitted change" sh -c "grep -q 'uncommitted note' '$WS/w1/app/README.md' && [ -n \"\$(git -C '$WS/w1/app' status --porcelain)\" ]"
check "task show prints the main checkout note" sh -c "\"$S\" task show '$T' | grep -q 'main checkout app .*left alone'"
check "no worktree of the task remains in app (got $(git -C "$WS/w1/app" worktree list | grep -c "$T" ))" test "$(git -C "$WS/w1/app" worktree list | grep -c "$T")" = 0
check "no worktree of the task remains in lib" test "$(git -C "$WS/w1/lib" worktree list | grep -c "$T")" = 0
check "only the main checkout is registered in each repository" test "$(git -C "$WS/w1/app" worktree list | wc -l | tr -d ' ')" = 1 -a "$(git -C "$WS/w1/lib" worktree list | wc -l | tr -d ' ')" = 1
check "worktree directories gone" test ! -e "$WS/w1/.sandbar/runs/$T/${T}-app" -a ! -e "$WS/w1/.sandbar/runs/$T/${T}-lib"
check "run directory kept for diagnosis" test -f "$WS/w1/.sandbar/runs/$T/run/run_agent.stdout.json"
check "pi state removed" test ! -e "$WS/w1/.sandbar/runs/$T/run/state"
CLEAN=$(api "/v1/tasks/$T/activities" | python3 -c "import json,sys; c=[a for a in json.load(sys.stdin) if a['kind']=='close']; print((c[-1].get('result') or {}).get('cleanup'))")
say "close row cleanup: $CLEAN"
check "close row lists two worktrees removed and the pi state" test "$CLEAN" = "['worktree app removed, pruned', 'worktree lib removed, pruned', 'pi state removed']"
check "task show --attempts lists every row with its attempt" sh -c "\"$S\" task show '$T' --attempts | grep -q 'one line per attempt'"
# --- a canceled task (cancel during the agent step) leaves no worktree either
T2=$(new_task w1 "W1b: cancel me" "[[sandbar:probe-hold]] Append a section 'Usage' to README.md with two sentences on how to run the tests. Do not change any other file.")
TOKEN2=$(wait_activity_token "$T2" agent 1 60); [ -n "$TOKEN2" ] && { "$S" task cancel "$T2" >/dev/null; }
CS2=$(wait_closed "$T2" 60)
# Diagnostics only (the assertions below are unchanged): a cancel that did not close the task
# says where the task stopped, so a product-side stop is read from the row.
if [ -z "$CS2" ]; then say "$T2 did not close after cancel: state $(state_of "$T2"); detail $(tk "$T2" | j "d.get('detail','')")"; acts_of "$T2" | say; fi
check "second task canceled (got '${CS2:-timeout}')" test "$CS2" = canceled
check "no worktree of the canceled task remains in app or lib" test "$(git -C "$WS/w1/app" worktree list | grep -c "$T2")" = 0 -a "$(git -C "$WS/w1/lib" worktree list | grep -c "$T2")" = 0
# --- prune: an 8-day-old run directory goes, the fresh one stays
touch -t "$(date -v-8d +%Y%m%d%H%M)" "$WS/w1/.sandbar/runs/$T" "$WS/w1/.sandbar/runs/$T/run" 2>/dev/null
"$S" up | grep -i "run dirs" | say
check "the old run dir is gone and the fresh one remains" test ! -e "$WS/w1/.sandbar/runs/$T" -a -e "$WS/w1/.sandbar/runs/$T2/run"
check "up printed how much it pruned" sh -c "\"$S\" up | grep -q 'run dirs     pruned'"
# --- project remove: refused by name while a task is open; --force cancels then removes
T3=$(new_task w1 "W1c: cancel me via project remove" "[[sandbar:probe-hold]] Append a section 'Usage' to README.md with two sentences on how to run the tests. Do not change any other file.")
TOKEN3=$(wait_activity_token "$T3" agent 1 60); [ -n "$TOKEN3" ] || { end BLOCKED "the third agent round never started"; exit 0; }
OUT=$("$S" project remove w1 2>&1); say "project remove (open task): ${OUT:0:200}"
check "remove refused while a task is open, naming the task" sh -c "grep -q 'project-has-open-tasks' <<<'$OUT' && grep -q '$T3' <<<'$OUT' && grep -q -- '--force' <<<'$OUT'"
check "the project is still there" sh -c "\"$S\" project show w1 | grep -q '^project w1'"
OUT2=$("$S" project remove w1 --force 2>&1); say "project remove --force: ${OUT2:0:200}"
check "--force canceled the task and removed the project" sh -c "grep -q 'removed' <<<'$OUT2' && grep -q '$T3' <<<'$OUT2'"
check "the task is closed canceled" test "$(close_of "$T3")" = canceled
check "the project is gone (404)" sh -c "\"$S\" project show w1 2>&1 | grep -q 'project-not-found'"
end PASS "close removes worktrees and pi state, keeps the run dir; dirty checkout left alone and recorded; old run dirs pruned; project remove refuses by name, --force cancels then removes"
