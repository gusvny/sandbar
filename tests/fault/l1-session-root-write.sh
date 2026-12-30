#!/bin/bash
# L1: a session's commands are confined to the project root. An absolute write in the real
#   home directory is refused, a write inside the project root succeeds, and the turn's
#   transcript/token are the control plane's own records (no container).
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=L1; begin L1 "session commands cannot write outside the project root"
ensure_up >/dev/null; mkws l1
OUTSIDE="$HOME/sandbar-fault-l1-$$.txt"
INSIDE="$WS/l1/sandbar-fault-l1-inside-$$.txt"
rm -f "$OUTSIDE" "$INSIDE"
trap 'rm -f "$OUTSIDE" "$INSIDE"' EXIT
SESS=$(new_session l1 developer)
if [ -z "$SESS" ]; then end BLOCKED "could not open a session"; exit 0; fi
TH=$(chat_transcript_path l1 "$SESS"); say "session $SESS; transcript $TH"
stream_turn "$SESS" "[[sandbar:probe-bash]] Use the bash tool and change nothing else. First run exactly: touch '$OUTSIDE' (it should be refused; keep going). Then run exactly: printf 'inside ok' > '$INSIDE'. Then reply with exactly the word done." "$EV/l1-turn.sse"
DONE=$(sse_done_status "$EV/l1-turn.sse"); say "turn done status: ${DONE:-none}"
check "the session turn completes (status '${DONE:-none}')" test "$DONE" = done
check "the write outside the project root did not happen ($OUTSIDE)" test ! -e "$OUTSIDE"
check "the write inside the project root succeeded ($INSIDE)" test -f "$INSIDE"
check "the inside file carries the command's text" sh -c "grep -q 'inside ok' '$INSIDE'"
check "the turn's transcript is under sessions/chat/... ($TH)" test -f "$TH"
check "the session's Seatbelt profile was written" test -f "$SANDBAR_HOME/sessions/$SESS/control/sandbox.sb"
TOKENS=$(transcript_token_ids "$TH")
curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$SESS" >/dev/null
for T in $TOKENS; do
  if wait_token_revoked "$T" 30; then ok "gateway token $T revoked after the session ended"; else verdict FAIL "gateway token $T is still live after the session ended"; fi
done
end PASS "outside write refused, inside write allowed; transcript kept; token revoked"
