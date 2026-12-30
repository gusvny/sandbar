#!/bin/bash
# M2: a refused landing (the worktree is dirty when the landing runs) leaves ONE ROW PER
#   APPROVAL in the activity table (exactly one row per approval, attempt 1..3; a refusal is never retried; own elapsed_s, status error
#   and reason); an earlier row is never rewritten. The task waits for a person instead of
#   closing. `task show` groups the rows into one line; --attempts lists every row.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=M2; begin M2 "refused landing: one row per attempt, then waits"
ensure_up >/dev/null; mkws_approval m2; M0=$(head_of m2)
T=$(new_task m2 "M2: exact quotient" "In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
if [ -z "$T" ]; then end BLOCKED "task new failed"; exit 0; fi
if ! wait_state "$T" awaiting_ruling 240; then
  say "state: $(state_of "$T"); detail: $(tk "$T" | j "d.get('detail','')")"
  curl -s --noproxy '*' -X POST "$API/v1/tasks/$T/cancel" >/dev/null
  end BLOCKED "task never reached the first approval wait"
  exit 0
fi
WT="$WS/m2/.sandbar/runs/$T/${T}-app"
echo "a stray file keeps the worktree dirty at landing time" > "$WT/landing-blocker.txt"
# Three approvals, each refused by land because the worktree is not clean.
PREV=0
for i in 1 2 3; do
  AO=$("$S" task approve "$T" 2>&1); ARC=$?
  # Back at the wait only when this approval has been decided: while the landing runs the
  # decision reads "approve" and the state still says awaiting_ruling; at the wait it is null.
  for ((j=0; j<300; j++)); do
    [ "$(nland_rows "$T")" -gt "$PREV" ] && [ "$(tk "$T" | j "(d.get('approval') or {}).get('decision')")" = None ] && break
    sleep 0.1
  done
  PREV=$(nland_rows "$T")
  say "approve $i: exit $ARC, $(echo "$AO" | head -1 | cut -c1-120)"
  say "attempt $i: state $(state_of "$T"), land rows $(nland_rows "$T"), reason: $(waiting_reason "$T" | head -1 | cut -c1-160)"
done
CS=$(close_of "$T"); R=$(waiting_reason "$T")
say "close_state: ${CS:-open}; waiting reason: ${R:0:220}"
check "the task is not closed: it waits for a person" test -z "$CS" -a "$(state_of "$T")" = awaiting_ruling
ROWS=$(api "/v1/tasks/$T/activities" | python3 -c "
import json,sys
l=[a for a in json.load(sys.stdin) if a['kind']=='land']
print(json.dumps([{'id':a['id'],'attempt':a.get('attempt'),'status':a['status'],'reason':(a.get('reason') or '')[:90],'elapsed':a.get('elapsed_s')} for a in l]))")
say "land rows: $ROWS"
check "three land rows" test "$(nland_rows "$T")" = 3
check "three approvals leave exactly three rows (attempt 1, 2, 3; one per approval), distinct ids" sh -c "printf %s '$ROWS' | python3 -c \"
import json,sys; l=json.load(sys.stdin)
assert [a['attempt'] for a in l]==[1,2,3], l
assert len({a['id'] for a in l})==3, l
assert all(a['status']=='error' for a in l), l
assert all(a['elapsed'] and a['elapsed']>0 for a in l), l
assert all('not clean' in a['reason'] for a in l), l
\""
check "the waiting reason of every attempt is the refusal (readable cause chain)" sh -c "grep -q 'workspace is not clean' <<<'$R'"
# `task show` default: one line for land with the count and the total time
SHOW=$("$S" task show "$T"); LLINES=$(echo "$SHOW" | grep -E '^\s+[0-9]+\s+land\s'); LLINE=$(echo "$LLINES" | head -1)
say "task show land line: $LLINE"
# each approval is its own round, so task show prints one land line per approval (no retries inside a round)
check "task show shows one land line per approval (3)" test "$(echo "$SHOW" | grep -cE '^\s+[0-9]+\s+land\s')" = 3
check "every land line carries exactly one attempt" test "$(echo "$LLINES" | grep -cE '\s+1\s+-\s*$')" = 3
check "task show --attempts lists three land rows with their reasons" sh -c "\"$S\" task show '$T' --attempts | grep -cE '^\s+[0-9]+\s+land\s' | grep -qx 3 && \"$S\" task show '$T' --attempts | grep -E '^\s+[0-9]+\s+land\s' | grep -c 'not clean' | grep -qx 3"
TOTAL=$(echo "$ROWS" | python3 -c "import json,sys; print(round(sum(a['elapsed'] for a in json.load(sys.stdin)),2))")
say "sum of the three elapsed_s: $TOTAL; the grouped line's s column: $(echo "$LLINE" | awk '{print $5}')"
# Each line shows its own row's elapsed (two decimals), never the sum over the three attempts;
# the three attempts may legitimately take the same rounded time, so compare against the rows.
TIMES_OK=$(python3 - "$ROWS" "$(echo "$LLINES" | awk '{print $5}' | tr '\n' ' ')" <<'PYEOF'
import json, sys
rows = json.loads(sys.argv[1]); shown = sys.argv[2].split()
print("ok" if len(shown) == len(rows) and all(s == "%.2f" % r["elapsed"] for s, r in zip(shown, rows)) else "mismatch %s vs %s" % (shown, ["%.2f" % r["elapsed"] for r in rows]))
PYEOF
)
check "each land line's time is its own row's elapsed, not the sum ($TIMES_OK)" test "$TIMES_OK" = ok
check "main is unmoved; nothing of the ticket landed" test "$(head_of m2)" = "$M0"
"$S" task reject "$T" --reason "the dirty worktree was not fixed" >/dev/null 2>&1
wait_closed "$T" 60 >/dev/null
end PASS "three refused land attempts: three rows with their own reasons and times; the task waits, not closes; task show groups and --attempts expands"
