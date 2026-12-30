#!/bin/bash
# Q4: a diff that adds a fake api_key -> the no-secrets row is red with a finding naming the
#   file and rule; a rework round runs; with rework_limit = 1 the task waits with the reason.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=Q4; begin Q4 "no-secrets red opens a rework, then waits at the limit"
ensure_up >/dev/null
mkws q4 '
rework_limit = 1

[[verifications]]
id = "no-secrets"
repo = "*"
tool = "builtin.no-secrets"'
M0=$(head_of q4)
T=$(new_task q4 "Q4: add configuration" "[[sandbar:agent-secret]] Add config.py with the api_key value from the spec. Do not change the tests.")
if [ -z "$T" ]; then end BLOCKED "task new failed"; exit 0; fi
say "task $T; main $(git -C "$WS/q4/app" rev-parse --short main)"
if ! wait_state "$T" awaiting_ruling 240; then
  say "state: $(state_of "$T"); detail: $(tk "$T" | j "d.get('detail','')")"
  curl -s --noproxy '*' -X POST "$API/v1/tasks/$T/cancel" >/dev/null
  end BLOCKED "task never reached the ruling wait after the red verification"
  exit 0
fi
R=$(waiting_reason "$T"); say "reason: ${R:0:300}"; acts_of "$T" | say
ROW=$(api "/v1/tasks/$T/activities" | python3 -c '
import json,sys
rows=[a for a in json.load(sys.stdin) if a["kind"]=="verify:no-secrets"]
print(json.dumps(rows[-1] if rows else {}))')
say "latest no-secrets row: ${ROW:0:400}"
check "at least two no-secrets rows ran (the rework re-verified)" test "$(api "/v1/tasks/$T/activities" | j "sum(1 for a in d if a['kind']=='verify:no-secrets')")" -ge 2
check "the latest no-secrets row is red" sh -c "echo \"\$1\" | python3 -c 'import json,sys; a=json.load(sys.stdin); assert a.get(\"status\")==\"red\", a' " _ "$ROW"
check "its finding names config.py and a rule" sh -c "echo \"\$1\" | python3 -c 'import json,sys; a=json.load(sys.stdin); f=(a.get(\"result\") or {}).get(\"findings\") or []; assert any(x.get(\"file\")==\"config.py\" and x.get(\"rule\") for x in f), a' " _ "$ROW"
check "the waiting reason names the red no-secrets item and the round count" sh -c "grep -q 'verification still red after 1 rounds' <<<'$R' && grep -q 'no-secrets' <<<'$R'"
check "the waiting reason carries the file and rule" sh -c "grep -q 'config.py' <<<'$R'"
check "one rework agent row ran" test "$(api "/v1/tasks/$T/activities" | j "sum(1 for a in d if a['kind']=='agent' and a['round']==2 and (a.get('result') or {}).get('rework') is True)")" = 1
check "nothing landed (main unmoved)" test "$(head_of q4)" = "$M0"
check "no land row" test "$(nland_rows "$T")" = 0
check "the worktree is kept" test -d "$WS/q4/.sandbar/runs/$T/${T}-app"
"$S" task reject "$T" --reason "the secret must not be committed" >/dev/null 2>&1
wait_closed "$T" 60 >/dev/null
end PASS "no-secrets red named config.py and its rule; one rework; the task waits with the red item and round count"
