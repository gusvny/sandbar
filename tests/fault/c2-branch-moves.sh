#!/bin/bash
# C2: a human commit changes the same line on main while the agent works -> after approval the
#   stale change is rebased, the conflict waits for a person with the conflicting file named;
#   main keeps the human commit and nothing of the ticket lands.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=C2; begin C2 "main moves under a task: rebase conflict waits"
ensure_up >/dev/null; mkws c2; M0=$(head_of c2)
T=$(new_task c2 "C2: exact quotient" "[[sandbar:probe-slow]] In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
TOKEN=$(wait_activity_token "$T" agent 1 60); [ -n "$TOKEN" ] || { end BLOCKED "the agent round never started"; exit 0; }
TH=$(task_transcript_path "$T" agent 1); PROF=$(task_round_profile c2 "$T" agent 1)
TH=$(wait_file "$TH" 60); PROF=$(wait_file "$PROF" 60)
python3 - "$WS/c2/app/calc.py" <<'PY'
import sys
p = sys.argv[1]
text = open(p).read().replace("    return a // b\n", "    return a / b  # kept by a human on main\n")
open(p, "w").write(text)
PY
git -C "$WS/c2/app" -c user.name=human -c user.email=human@example.invalid commit -qam "human: exact quotient on main"
HM=$(head_of c2); say "human commit on main: $(git -C "$WS/c2/app" rev-parse --short $HM); task base: $(tk "$T" | j "d['worktrees'][0]['base_commit'][:7]")"
if ! wait_state "$T" awaiting_ruling 300; then
  say "state: $(state_of "$T"); detail: $(tk "$T" | j "d.get('detail','')")"
  curl -s --noproxy '*' -X POST "$API/v1/tasks/$T/cancel" >/dev/null
  end BLOCKED "task never reached the ruling wait after the rebase"
  exit 0
fi
R=$(waiting_reason "$T"); M1=$(head_of c2)
say "state awaiting_ruling; reason: ${R:0:300}"; acts_of "$T" | say
check "the task is not canceled: it waits for a person" test "$(state_of "$T")" = awaiting_ruling
check "the reason says rebase conflict and names calc.py" sh -c "grep -q 'rebase conflict on main' <<<'$R' && grep -q 'calc.py' <<<'$R'"
check "main keeps the human commit as its tip" test "$M1" = "$HM"
check "no commit of the ticket on main" test "$(git -C "$WS/c2/app" log --format=%B "$M0..$M1" | grep -c "$T" || true)" = 0
check "the worktree is kept for the person" test -d "$WS/c2/.sandbar/runs/$T/${T}-app"
check "the agent round's transcript is under sessions/tasks/... ($TH)" test -f "$TH"
check "the agent round's Seatbelt profile exists ($PROF)" test -f "$PROF"
check "no land row" test "$(nland_rows "$T")" = 0
"$S" task reject "$T" --reason "the human line on main wins" >/dev/null 2>&1
wait_closed "$T" 60 >/dev/null
end PASS "stale base conflict waits with calc.py named; human commit kept; nothing landed"
