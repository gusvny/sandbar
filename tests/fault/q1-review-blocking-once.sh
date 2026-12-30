#!/bin/bash
# Q1: a quickdev task whose reviewer finds one blocking finding, then has none.
#   -> one rework round, review.rounds = 2, the finding carries its disposition, approve
#      lands it.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=Q1; begin Q1 "review: one blocking finding, then none"
ensure_up >/dev/null
mkws q1 '
approve = "landing"
rework_limit = 5

[roles.reviewer]
agent = "pi"
model = "deepseek-v4-flash"
permission = "read-only"'
M0=$(head_of q1)
T=$(new_task q1 "Q1: add a Usage section" "Append a Usage section to README.md. [[sandbar:review-blocks-once]] Do not change the tests.")
if [ -z "$T" ]; then end BLOCKED "task new failed"; exit 0; fi
say "task $T; main $(git -C "$WS/q1/app" rev-parse --short main)"
if ! wait_state "$T" awaiting_ruling 300; then
  say "state: $(state_of "$T"); detail: $(tk "$T" | j "d.get('detail','')")"
  curl -s --noproxy '*' -X POST "$API/v1/tasks/$T/cancel" >/dev/null
  end BLOCKED "task never reached the approval wait"
  exit 0
fi
REV=$(tk "$T" | j "json.dumps(d.get('review') or {})")
say "review: $REV"
check "review.rounds is 2" sh -c "python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert d[\"rounds\"]==2, d' \"\$1\"" _ "$REV"
check "the first finding is blocking and was answered fixed" sh -c "python3 -c 'import json,sys; d=json.loads(sys.argv[1]); f=d[\"findings\"][0]; assert f[\"blocking\"] is True and f[\"title\"] and f[\"disposition\"]==\"fixed\", d' \"\$1\"" _ "$REV"
check "the latest review has no blocking finding" sh -c "python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert d[\"blocking_now\"]==0, d' \"\$1\"" _ "$REV"
check "one rework agent row (round 2)" test "$(api "/v1/tasks/$T/activities" | j "sum(1 for a in d if a['kind']=='agent' and a['round']==2 and (a.get('result') or {}).get('rework') is True)")" = 1
check "the task waits for approval with review required" test "$(tk "$T" | j "str(d['approval']['required'])+'/'+str(d['approval']['waiting'])")" = True/True
OUT=$("$S" task approve "$T" 2>&1); RC=$?; say "approve (exit $RC): $(echo "$OUT" | tr '\n' '|')"
CS=$(wait_closed "$T" 180); M1=$(head_of q1)
check "approve succeeds (exit $RC)" test "$RC" = 0
check "approved task completes (got '${CS:-timeout}')" test "$CS" = completed
check "main moved by exactly the two agent rounds (one commit each; got $(git -C "$WS/q1/app" rev-list --count "$M0..$M1"))" test "$(git -C "$WS/q1/app" rev-list --count "$M0..$M1")" = 2
check "every landed commit names the ticket" sh -c "git -C '$WS/q1/app' log --format=%B '$M0..$M1' | grep -c 'ticket $T' | grep -qx 2"
check "the landed README carries the rework's Usage section" sh -c "git -C '$WS/q1/app' show main:README.md | grep -q '## Usage'"
check "no worktree of the task remains" test "$(nworktrees q1)" = 0
end PASS "one blocking finding -> one rework -> review.rounds 2 with disposition fixed; approve landed it"
