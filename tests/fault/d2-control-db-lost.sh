#!/bin/bash
# D2: control plane database deleted, Temporal's kept -> `up` starts with an empty database;
#   the old workflow runs finish without crashing serve; a new task completes. Record what a
#   user sees for the lost tasks. The old token is left alone: after this database is lost the
#   plane cannot prove it issued that token (261202-e6aQ: reconcile never revokes a foreign
#   token), so its TTL retires it instead.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=D2; begin D2 "control plane database deleted"
ensure_up >/dev/null
T=$(new_task demo "D2 probe: document README" "[[sandbar:probe-hold]] Append a section 'Usage' to README.md with two sentences on how to run the tests. Do not change any other file.")
TOKEN=$(wait_activity_token "$T" agent 1 60); [ -n "$TOKEN" ] || { end BLOCKED "the agent round never started"; exit 0; }
TH=$(task_transcript_path "$T" agent 1); PROF=$(task_round_profile demo "$T" agent 1)
TH=$(wait_file "$TH" 60); PROF=$(wait_file "$PROF" 60)
check "the round's token is live before the database goes" gw_token_live "$TOKEN"
"$S" down | tail -1 | say
say "control plane files: $(ls "$SANDBAR_HOME" | grep -i 'sandbar.db' | tr '\n' ' ')"; rm -f "$SANDBAR_HOME"/sandbar.db*
"$S" up | say; P=$(pid_of serve)
sleep 150   # the old workflow's heartbeat timeout (60 s) and its close attempts
check "serve still alive after the old workflow ended" kill -0 "$P"
check "API answers" sh -c "\"$S\" status | tail -1 | grep -q 'all green'"
say "what the user sees: task list -> $("$S" task list | tail -1); task show $T -> $("$S" task show "$T" 2>&1 | head -1); run dir on disk: $([ -d "$WS/demo/.sandbar/runs/$T" ] && echo present || echo gone); history file: $([ -f "$WS/demo/.sandbar/history/"*/*"$T".md ] 2>/dev/null && echo present || echo none)"
check "the lost task is gone from the API (404)" sh -c "\"$S\" task show '$T' 2>&1 | grep -q 'task-not-found'"
check "the agent round's transcript is under sessions/tasks/... ($TH)" test -f "$TH"
check "the agent round's Seatbelt profile exists ($PROF)" test -f "$PROF"
# The empty database cannot prove this token is its own, so reconcile never revokes it as a
# foreign token. An old workflow may still close with the ids it carries; either way nothing
# uses the token again, so it must not produce a 401 after the restart.
check "no 401 for the lost round's token (got $(token_401 "$TOKEN"))" test "$(token_401 "$TOKEN")" = 0
mkws demo
T2=$(new_task demo "After control-plane loss: exact quotient" "In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
CS2=$(wait_closed "$T2" 240); check "a new task completes (got '${CS2:-timeout}')" test "$CS2" = completed
grep -i "reconcile\|not found" "$SANDBAR_HOME/log/serve.log" | tail -3 | say
end PASS "empty database, old run ends without crashing serve, new task completes; lost token never took a 401"
