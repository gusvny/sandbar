#!/bin/bash
# M1: a two-repository project; the agent changes one repository (app) -> the task completes,
#   app lands, lib (unchanged) needs no landing; history and landing rows are right.
#   Then a red verification -> one rework round, then it waits for a person at the limit;
#   nothing lands.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=M1; begin M1 "two repositories, agent changes one"
ensure_up >/dev/null; mkws_two m1; A0=$(head_of m1); L0=$(head_of_lib m1)
# The canned model does the ticket's fix in the app worktree only; verification, landing and
# history are the real ones. The red variant's agent changes BOTH repositories, so the red lib
# gate runs on every round; the rework round changes both again and the gate is still red.
T=$(new_task m1 "M1: exact quotient" "[[sandbar:agent-done]] In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
CS=$(wait_closed "$T" 240); R=$(reason_of "$T"); A1=$(head_of m1); L1=$(head_of_lib m1)
say "close_state: ${CS:-TIMEOUT}; reason: ${R:0:160}"; say "app $A0 -> $A1; lib $L0 -> $L1"; acts_of "$T" | say
check "task completed (got '${CS:-timeout}')" test "$CS" = completed
check "app landed exactly one commit on main" test "$(git -C "$WS/m1/app" rev-list --count "$A0..$A1")" = 1
check "the landed app commit names the ticket" sh -c "git -C '$WS/m1/app' log -1 --format=%B main | grep -q '$T'"
check "lib (unchanged) not landed and main unmoved" test "$L0" = "$L1" -a -z "$(tk "$T" | j "d['worktrees'][1]['commit'] or ''")"
check "worktree commit recorded for app only" test -n "$(tk "$T" | j "d['worktrees'][0]['commit'] or ''")"
LANDS=$(api "/v1/tasks/$T/activities" | python3 -c "import json,sys; l=[a for a in json.load(sys.stdin) if a['kind']=='land']; print(len(l), (l[0].get('result') or {}).get('repo','') if l else '')")
check "one land row, for app (got: $LANDS)" test "$LANDS" = "1 app"
VROWS=$(api "/v1/tasks/$T/activities" | python3 -c "import json,sys; print(','.join(a['kind']+':'+a['status'] for a in json.load(sys.stdin) if a['kind'].startswith('verify')))")
check "the changed repository's verification is green (rows: $VROWS)" test "$(ngreen_verify_rows "$T")" = 1
check "the unchanged repository is not re-verified (no lib-tests row)" test "${VROWS/lib-tests/}" = "$VROWS"
H=$(history_of "$T"); check "history written: app landed, lib not landed ($H)" sh -c "test -f '$H' && grep -q 'landed' '$H' && grep -q '\`lib\`.*not landed' '$H'"
# --- red variant: a verification is red -> a rework round, then the limit waits for a person
mkws_two m1b '
rework_limit = 1'; red_gate_two m1b; A0=$(head_of m1b); L0=$(head_of_lib m1b)
T2=$(new_task m1b "M1b: exact quotient" "[[sandbar:agent-multi]] In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
if ! wait_state "$T2" awaiting_ruling 300; then
  say "red variant: state $(state_of "$T2"), detail $(tk "$T2" | j "d.get('detail','')")"
  curl -s --noproxy '*' -X POST "$API/v1/tasks/$T2/cancel" >/dev/null
  end BLOCKED "red verification never reached the ruling wait"
  exit 0
fi
R2=$(waiting_reason "$T2"); A1=$(head_of m1b); L1=$(head_of_lib m1b)
say "red variant: state awaiting_ruling; reason: ${R2:0:240}"; acts_of "$T2" | say
check "red verification waits for a person, not canceled" test "$(state_of "$T2")" = awaiting_ruling
check "the reason names the red item and the rework round" sh -c "grep -q 'verification still red after 1 rounds' <<<'$R2' && grep -q 'lib-tests' <<<'$R2'"
check "one rework agent row ran" test "$(api "/v1/tasks/$T2/activities" | j "sum(1 for a in d if a['kind']=='agent' and a['round']==2 and (a.get('result') or {}).get('rework') is True)")" = 1
check "nothing landed: app and lib main unmoved" test "$A0" = "$A1" -a "$L0" = "$L1"
check "no land row (got $(nland_rows "$T2"))" test "$(nland_rows "$T2")" = 0
check "the worktree is kept" test -d "$WS/m1b/.sandbar/runs/$T2/${T2}-app"
"$S" task reject "$T2" --reason "the lib gate is still red" >/dev/null 2>&1
wait_closed "$T2" 60 >/dev/null
end PASS "two repos, one changed: completed, app landed, lib untouched; red verification: one rework then waits at the limit, nothing landed"
