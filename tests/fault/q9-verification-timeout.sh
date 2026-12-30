#!/bin/bash
# Q9: an item with timeout = 2 whose command sleeps 10 -> the row says timeout after 2 s,
#   not a failing test.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=Q9; begin Q9 "verification timeout is reported as a timeout"
ensure_up >/dev/null
mkws q9 '
rework_limit = 0

[[verifications]]
id = "slow"
repo = "app"
run = "sleep 10"
timeout = 2'
M0=$(head_of q9)
T=$(new_task q9 "Q9: a slow check" "[[sandbar:agent-done]] Write AGENT.md. Do not change the tests.")
if [ -z "$T" ]; then end BLOCKED "task new failed"; exit 0; fi
say "task $T; main $(git -C "$WS/q9/app" rev-parse --short main)"
if ! wait_state "$T" awaiting_ruling 120; then
  say "state: $(state_of "$T"); detail: $(tk "$T" | j "d.get('detail','')")"
  curl -s --noproxy '*' -X POST "$API/v1/tasks/$T/cancel" >/dev/null
  end FAIL "the task did not stop at the timeout limit (control printed no timeout row)"
  exit 0
fi
ROW=$(api "/v1/tasks/$T/activities" | python3 -c '
import json,sys
rows=[a for a in json.load(sys.stdin) if a["kind"]=="verify:slow"]
print(json.dumps(rows[-1] if rows else {}))')
R=$(waiting_reason "$T")
say "verify row: ${ROW:0:400}"; say "waiting reason: ${R:0:240}"
check "a slow verification row exists" sh -c "echo \"\$1\" | python3 -c 'import json,sys; a=json.load(sys.stdin); assert a.get(\"kind\")==\"verify:slow\", a' " _ "$ROW"
check "the row is red" sh -c "echo \"\$1\" | python3 -c 'import json,sys; a=json.load(sys.stdin); assert a.get(\"status\")==\"red\", a' " _ "$ROW"
check "the row says timeout after 2 s" sh -c "echo \"\$1\" | grep -q '<timeout after 2 s>'" _ "$ROW"
check "the row does not present a failing test" sh -c "! echo \"\$1\" | grep -q 'red ('" _ "$ROW"
check "the waiting reason names the timed-out item and the seconds" sh -c "grep -q 'slow' <<<'$R' && grep -q '<timeout after 2 s>' <<<'$R'"
check "nothing landed (main unmoved)" test "$(head_of q9)" = "$M0"
check "no land row" test "$(nland_rows "$T")" = 0
check "the worktree is kept" test -d "$WS/q9/.sandbar/runs/$T/${T}-app"
"$S" task reject "$T" --reason "the timeout is the expected result" >/dev/null 2>&1
wait_closed "$T" 60 >/dev/null
end PASS "timeout = 2 against sleep 10: the row and reason say <timeout after 2 s>, not a failing test"
