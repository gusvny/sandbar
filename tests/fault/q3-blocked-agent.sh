#!/bin/bash
# Q3: an agent that ends blocked with two open questions -> awaiting_ruling, the reason lists
#   the questions, and the uncommitted work is kept on sandbar/<task-id>. The agent round is
#   in process: its transcript and sandbox profile are on disk and no container exists.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=Q3; begin Q3 "agent ends blocked with open questions"
ensure_up >/dev/null
mkws q3
M0=$(head_of q3)
DESC="[[sandbar:agent-blocked]] Do not implement anything. Create notes/blocked.txt containing exactly the line 'must be kept'. Then end with final_report status blocked and exactly these two open questions: 'Should the new mode be opt-in or the default for every project?' and 'May the change touch the existing public function names?' Do not change any other file."
T=$(new_task q3 "Q3: decide the new mode" "$DESC")
if [ -z "$T" ]; then end BLOCKED "task new failed"; exit 0; fi
TOKEN=""
say "task $T; main $(git -C "$WS/q3/app" rev-parse --short main)"
if ! wait_state "$T" awaiting_ruling 240; then
  say "state: $(state_of "$T"); detail: $(tk "$T" | j "d.get('detail','')")"
  curl -s --noproxy '*' -X POST "$API/v1/tasks/$T/cancel" >/dev/null
  end BLOCKED "blocked agent never reached the ruling wait"
  exit 0
fi
TOKEN=$(activity_token "$T" agent 1)
R=$(waiting_reason "$T"); say "reason: ${R:0:300}"
TH=$(task_transcript_path "$T" agent 1); PROF=$(task_round_profile q3 "$T" agent 1)
say "transcript $TH; profile $PROF"
check "the task is awaiting_ruling, not closed" test "$(state_of "$T")" = awaiting_ruling
check "the reason starts with the blocked agent report" sh -c "grep -q 'run_agent ended with status \"blocked\"' <<<'$R'"
check "the reason lists the first open question as a bullet" sh -c "grep -q '^- Should the new mode be opt-in or the default for every project?$' <<<'$R'"
check "the reason lists the second open question as a bullet" sh -c "grep -q '^- May the change touch the existing public function names?$' <<<'$R'"
check "main is unmoved" test "$(head_of q3)" = "$M0"
BR="sandbar/$T"
check "the kept branch $BR exists" sh -c "git -C '$WS/q3/app' rev-parse --verify --quiet 'refs/heads/$BR' >/dev/null"
check "the uncommitted file is kept on $BR" sh -c "git -C '$WS/q3/app' show '$BR:notes/blocked.txt' | grep -q 'must be kept'"
check "the worktree is still present" test -d "$WS/q3/.sandbar/runs/$T/${T}-app"
check "the agent round's transcript is under sessions/tasks/... ($TH)" test -f "$TH"
check "the agent round's Seatbelt profile exists ($PROF)" test -f "$PROF"
if [ -n "$TOKEN" ]; then
  check "the agent round's gateway token is revoked while the task waits" wait_token_revoked "$TOKEN" 30
  check "no 401 for that token after it was revoked (got $(token_401 "$TOKEN"))" test "$(token_401 "$TOKEN")" = 0
fi
"$S" task reject "$T" --reason "the questions are answered elsewhere" >/dev/null 2>&1
wait_closed "$T" 60 >/dev/null
end PASS "blocked agent waited with both questions; transcript and profile kept; work kept on $BR"
