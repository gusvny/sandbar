#!/bin/bash
# S1: SIGKILL serve while a session turn is streaming, restart with `up`.
#   -> the turn's transcript under sessions/chat/... remains readable, no sandbar.session
#      container exists, the session is no longer busy, GET still answers, and a new turn on
#      the same session completes. The killed turn's message has no assistant reply (the
#      documented behaviour); that fact is recorded, not asserted.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=S1; begin S1 "kill serve during a session turn"
ensure_up >/dev/null
mkws s1
SESS=$(new_session s1 developer)
if [ -z "$SESS" ]; then end BLOCKED "could not open a session"; exit 0; fi
say "session $SESS"
TH=$(chat_transcript_path s1 "$SESS"); say "turn transcript: $TH"
: > "$EV/s1-stream.txt"
( stream_turn "$SESS" "[[sandbar:probe-hold]] List every file in the repository, one per line. Then read each one and summarize it in a sentence. Then run ./gate.sh and report. Take your time and be thorough." "$EV/s1-stream.txt" ) & SP=$!
# The transcript file exists from session creation; wait until the turn owns it (the lock
# beside it appears) so the kill lands inside the turn rather than before it starts.
for i in $(seq 1 600); do [ -f "$TH.lock" ] && break; [ "$(session_busy "$SESS")" = true ] && sleep 1 && break; sleep 0.1; done
if [ ! -f "$TH" ]; then
  kill "$SP" 2>/dev/null; wait "$SP" 2>/dev/null
  curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$SESS" >/dev/null
  end BLOCKED "no turn transcript appeared"
  exit 0
fi
say "transcript $(wc -c < "$TH" | tr -d ' ') bytes before the kill"
kill9 "$(pid_of serve)" | say
# Let curl notice the dead stream, but never wait on it forever.
for i in $(seq 1 100); do kill -0 "$SP" 2>/dev/null || break; sleep 0.1; done
kill "$SP" 2>/dev/null; wait "$SP" 2>/dev/null
restart_serve | say
"$S" status | tail -1 | say
KILLED=$(session_roles "$SESS"); say "messages after the kill and restart: ${KILLED:-none}"
check "the killed turn's transcript is under sessions/chat/... ($TH)" test -f "$TH"
check "the transcript carries the person's message" grep -q "List every file in the repository" "$TH"
PROFILE="$SANDBAR_HOME/sessions/$SESS/control/sandbox.sb"
check "the session's Seatbelt profile was written ($PROFILE)" test -f "$PROFILE"
BUSY=$(session_busy "$SESS"); check "the session is no longer busy (busy=$BUSY)" test "$BUSY" = false
CODE=$(api_code "$API/v1/sessions/$SESS"); check "GET /v1/sessions/$SESS still answers (got $CODE)" test "$CODE" = 200
stream_turn "$SESS" "[[sandbar:pong]] Reply with exactly the word pong and nothing else." "$EV/s1-turn2.txt"
DONE=$(sse_done_status "$EV/s1-turn2.txt"); say "new turn done status: ${DONE:-none}"
say "new turn result: $(grep -E '^data: \{"status' "$EV/s1-turn2.txt" | tail -1 | cut -c1-240)"
check "a new turn on the same session completes (status '${DONE:-none}')" test "$DONE" = done
AFTER=$(session_roles "$SESS"); say "messages after the new turn: $AFTER"
KILLED_REPLY=no; case ",$KILLED," in *",assistant,"*) KILLED_REPLY=yes;; esac
TOKENS=$(transcript_token_ids "$TH")
# Cleanup: end the session; its transcript directory goes, its gateway tokens must not.
curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$SESS" >/dev/null
for T in $TOKENS; do
  if wait_token_revoked "$T" 30; then ok "gateway token $T revoked after the session ended"; else verdict FAIL "gateway token $T is still live after the session ended"; fi
done
end PASS "killed turn had an assistant reply: $KILLED_REPLY; transcript kept, session not busy, GET 200, new turn $DONE"
