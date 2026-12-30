#!/bin/bash
# Q2: the reviewer always blocks -> after rework_limit rounds the task waits for a person
#   with the named reason; nothing lands and the worktree is kept.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=Q2; begin Q2 "review: blocking findings at the rework limit"
ensure_up >/dev/null
mkws q2 '
rework_limit = 1

[roles.reviewer]
agent = "pi"
model = "deepseek-v4-flash"
permission = "read-only"'
M0=$(head_of q2)
T=$(new_task q2 "Q2: add a Usage section" "Append a Usage section to README.md. [[sandbar:review-blocks]] The Usage section is still missing. Do not change the tests.")
if [ -z "$T" ]; then end BLOCKED "task new failed"; exit 0; fi
say "task $T; main $(git -C "$WS/q2/app" rev-parse --short main)"
if ! wait_state "$T" awaiting_ruling 300; then
  say "state: $(state_of "$T"); detail: $(tk "$T" | j "d.get('detail','')")"
  curl -s --noproxy '*' -X POST "$API/v1/tasks/$T/cancel" >/dev/null
  end BLOCKED "task never reached the approval wait"
  exit 0
fi
R=$(waiting_reason "$T"); REV=$(tk "$T" | j "json.dumps(d.get('review') or {})")
say "reason: ${R:0:240}"; say "review: $REV"; acts_of "$T" | say
check "the reason is the rework-limit sentence" sh -c "grep -q 'review still has blocking findings after 1 rounds' <<<'$R'"
check "the reason carries the blocking finding" sh -c "grep -q 'still missing the Usage section' <<<'$R'"
check "two review rounds ran, the latest still blocks" sh -c "python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert d[\"rounds\"]==2 and d[\"blocking_now\"]==1, d' \"\$1\"" _ "$REV"
check "one rework agent row" test "$(api "/v1/tasks/$T/activities" | j "sum(1 for a in d if a['kind']=='agent' and a['round']==2 and (a.get('result') or {}).get('rework') is True)")" = 1
check "nothing landed (main unmoved)" test "$(head_of q2)" = "$M0"
check "no land row" test "$(nland_rows "$T")" = 0
WT="$WS/q2/.sandbar/runs/$T/${T}-app"
check "the worktree is kept while waiting ($WT)" test -d "$WT"
"$S" task reject "$T" --reason "not wanted after the limit" >/dev/null 2>&1
wait_closed "$T" 60 >/dev/null
end PASS "reviewer always blocks: after 1 rework round the task waits with the limit reason and keeps its worktree"
