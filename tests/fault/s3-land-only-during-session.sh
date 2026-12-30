#!/bin/bash
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=S3; begin S3 "land-only while a session turn runs"
ensure_up >/dev/null
mkws_landonly s3; sleep 2
M0=$(head_of s3)
SESS=$(new_session s3 developer)
if [ -z "$SESS" ]; then end BLOCKED "could not open a session"; exit 0; fi
TH=$(chat_transcript_path s3 "$SESS"); say "session $SESS; transcript $TH; main $(git -C "$WS/s3/app" rev-parse --short main)"
: > "$EV/s3-stream.txt"
( stream_turn "$SESS" "[[sandbar:probe-hold]] List every file in the repository, one per line. Then read each one and summarize it in a sentence. Take your time and be thorough." "$EV/s3-stream.txt" ) & SP=$!
for i in $(seq 1 600); do [ -f "$TH.lock" ] && break; [ "$(session_busy "$SESS")" = true ] && sleep 1 && break; sleep 0.1; done
if [ ! -f "$TH" ]; then
  kill "$SP" 2>/dev/null; wait "$SP" 2>/dev/null
  curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$SESS" >/dev/null
  end BLOCKED "no turn transcript appeared"
  exit 0
fi
say "transcript $(wc -c < "$TH" | tr -d ' ') bytes; busy $(session_busy "$SESS")"
sleep 1
BEFORE=$(api "/v1/tasks?project=s3&limit=1000" | j "len(d)")
CODE=$(curl -s --noproxy '*' -o "$EV/s3-landonly.json" -w '%{http_code}' -X POST -H 'content-type: application/json' \
  -d '{"project":"s3","workflow":"record","title":"Land only while a session turn runs","desc":"Opened while the turn runs: the land step waits for it, then commits the tree as it is then."}' "$API/v1/tasks")
BODY=$(cat "$EV/s3-landonly.json")
AFTER=$(api "/v1/tasks?project=s3&limit=1000" | j "len(d)")
T=$(echo "$BODY" | j "d.get('id','')")
M1=$(head_of s3)
say "POST land-only while the turn runs -> $CODE $BODY"
check "land-only while a turn runs is accepted (got $CODE)" test "$CODE" = 200
check "a task row was created (tasks $BEFORE -> $AFTER)" test "$AFTER" = "$((BEFORE + 1))"
check "nothing is committed while the turn runs (main $M0 -> $M1)" test "$M1" = "$M0"
DETAIL=$(tk "$T" | j "d.get('detail','')")
if wait_detail "$T" "waiting for the running turn to end" 30; then ok "the task says it waits: $(tk "$T" | j "d.get('detail','')")"; else verdict FAIL "the task never said it waits for the running turn (detail: $DETAIL)"; fi
check "the wait names the busy session" sh -c 'echo "$1" | grep -q "session '"$SESS"'"' _ "$(tk "$T" | j "d.get('detail','')")"
check "the land row is open and carries the wait's reason" sh -c 'echo "$1" | grep -q "\"kind\": *\"land\".*\"reason\": *\"waiting for the running turn to end"' _ "$(api "/v1/tasks/$T/activities")"
check "the turn's transcript is under sessions/chat/... ($TH)" test -f "$TH"
echo "hand-made during the wait" > "$WS/s3/app/during-the-wait.txt"
sleep 6
M1b=$(head_of s3)
check "still nothing committed one poll later (main $M1 -> $M1b)" test "$M1b" = "$M1"
# Cleanup: end the session (this stops its turn) and wait for the stream to finish.
TOKENS=$(transcript_token_ids "$TH")
curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$SESS" >/dev/null
for i in $(seq 1 100); do kill -0 "$SP" 2>/dev/null || break; sleep 0.1; done
kill "$SP" 2>/dev/null; wait "$SP" 2>/dev/null
CS=$(wait_closed "$T" 120)
M2=$(head_of s3)
say "close_state: ${CS:-TIMEOUT}; main $(git -C "$WS/s3/app" rev-parse --short "$M0") -> $(git -C "$WS/s3/app" rev-parse --short "$M2"); land rows:"; acts_of "$T" | grep -E " land " | say
check "the task closed completed once the turn ended (got '${CS:-timeout}')" test "$CS" = completed
check "main moved exactly once after the turn (main $M1 -> $M2)" sh -c 'test "$2" != "$1" -a "$(git -C "$3" rev-list --count "$1..$2")" = 1' _ "$M1" "$M2" "$WS/s3/app"
check "what landed is the tree as it was when the wait ended: the file written during the wait is in the commit" sh -c 'test -n "$(git -C "$1" ls-tree --name-only main during-the-wait.txt)"' _ "$WS/s3/app"
check "the land row records how long it waited (result.waited_for_turn_s)" sh -c 'echo "$1" | grep -q "waited_for_turn_s"' _ "$(api "/v1/tasks/$T/activities")"
check "the checkout is clean after the landing" sh -c 'test -z "$(git -C "$1" status --porcelain)"' _ "$WS/s3/app"
for TK in $TOKENS; do
  if wait_token_revoked "$TK" 30; then ok "gateway token $TK revoked after the session ended"; else verdict FAIL "gateway token $TK is still live after the session ended"; fi
done
end PASS "land-only while session $SESS ran: accepted, waited for the turn, main unmoved while it ran, committed the tree as it was when it ended; task $CS"
