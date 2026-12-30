#!/bin/bash
# L2: kill serve during a session turn -> after `up` the transcript's lock sidecar is gone
#   and the next turn on the same session works. The transcript is under sessions/chat/...
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=L2; begin L2 "kill serve during a session turn leaves no transcript lock"
ensure_up >/dev/null; mkws l2
SESS=$(new_session l2 developer)
if [ -z "$SESS" ]; then end BLOCKED "could not open a session"; exit 0; fi
TH=$(chat_transcript_path l2 "$SESS"); LOCK="$TH.lock"; say "session $SESS; transcript $TH"
: > "$EV/l2-stream.txt"
( stream_turn "$SESS" "[[sandbar:probe-sleep]] Run the bash command 'sleep 60' once, then reply with exactly the word done." "$EV/l2-stream.txt" ) & SP=$!
GOT_LOCK=no
for i in $(seq 1 300); do [ -f "$LOCK" ] && { GOT_LOCK=yes; break; }; sleep 0.1; done
say "transcript lock while the turn runs: $GOT_LOCK"
if [ "$GOT_LOCK" != yes ]; then
  kill "$SP" 2>/dev/null; wait "$SP" 2>/dev/null
  curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$SESS" >/dev/null
  end BLOCKED "the turn never took the transcript lock"
  exit 0
fi
# SIGTERM is the ordinary kill: serve stops the turn and releases the writer. (S1 covers the
# SIGKILL crash path; this scenario is the lock sidecar's normal cleanup.)
SERVE_PID=$(pid_of serve); kill "$SERVE_PID" 2>/dev/null; say "serve killed during the turn"
for i in $(seq 1 150); do kill -0 "$SERVE_PID" 2>/dev/null || break; sleep 0.1; done
for i in $(seq 1 150); do kill -0 "$SP" 2>/dev/null || break; sleep 0.1; done
kill "$SP" 2>/dev/null; wait "$SP" 2>/dev/null
restart_serve | say
"$S" status | tail -1 | say
for i in $(seq 1 50); do [ -e "$LOCK" ] || break; sleep 0.1; done
check "no transcript lock sidecar remains after up ($LOCK)" test ! -e "$LOCK"
check "the killed turn's transcript is still under sessions/chat/... ($TH)" test -f "$TH"
stream_turn "$SESS" "[[sandbar:pong]] Reply with exactly the word pong and nothing else." "$EV/l2-turn2.sse"
DONE=$(sse_done_status "$EV/l2-turn2.sse"); say "next turn done status: ${DONE:-none}"
check "the next turn on the same session works (status '${DONE:-none}')" test "$DONE" = done
check "the next turn released its transcript lock too" test ! -e "$LOCK"
TOKENS=$(transcript_token_ids "$TH")
curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$SESS" >/dev/null
for T in $TOKENS; do
  if wait_token_revoked "$T" 30; then ok "gateway token $T revoked after the session ended"; else verdict FAIL "gateway token $T is still live after the session ended"; fi
done
end PASS "kill during a turn: no transcript lock after up, next turn $DONE"
