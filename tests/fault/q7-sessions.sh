#!/bin/bash
# Q7: session titles are generated sea-animal names unique across projects; a taken title is
#   refused with the next free name; PATCH model applies to the next turn; /v1/models lists
#   the configured models.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=Q7; begin Q7 "session titles, model changes and the model list"
ensure_up >/dev/null; mkws q7a; mkws q7b
MODELS=$(api /v1/models)
COUNT=$(echo "$MODELS" | python3 -c 'import json,sys; print(len(json.load(sys.stdin).get("models",[])))')
say "models: $COUNT"
if [ "$COUNT" -lt 2 ]; then end BLOCKED "the gateway lists fewer than two models"; exit 0; fi
check "GET /v1/models lists the configured models" test "$COUNT" -ge 2
check "each model entry has an id and a vision flag" sh -c "echo \"\$1\" | python3 -c 'import json,sys; ms=json.load(sys.stdin)[\"models\"]; assert all(m.get(\"id\") and \"vision\" in m for m in ms), ms' " _ "$MODELS"
S1=$(new_session_with q7a developer)
S2=$(new_session_with q7b developer)
if [ -z "$S1" ] || [ -z "$S2" ]; then
  [ -n "$S1" ] && curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$S1" >/dev/null
  [ -n "$S2" ] && curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$S2" >/dev/null
  end BLOCKED "could not open the two sessions"
  exit 0
fi
T1=$(api "/v1/sessions/$S1" | j "d.get('title','')"); T2=$(api "/v1/sessions/$S2" | j "d.get('title','')")
CUR=$(api "/v1/sessions/$S1" | j "d.get('model','')")
TARGET=$(echo "$MODELS" | python3 -c 'import json,sys; ms=json.load(sys.stdin).get("models",[]); print(next((m["id"] for m in ms if m["id"]!=sys.argv[1]), ""))' "$CUR")
say "titles: '$T1' and '$T2'; session model '$CUR'; patching to '$TARGET'"
if [ -z "$TARGET" ]; then
  for S in "$S1" "$S2"; do curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$S" >/dev/null; done
  end BLOCKED "no model different from the session's current model"
  exit 0
fi
check "both new sessions have a generated title" test -n "$T1" -a -n "$T2"
check "the two sessions in two projects do not share a title" test "$T1" != "$T2"
BODY="$EV/q7-taken.json"
CODE=$(curl -s --noproxy '*' -o "$BODY" -w '%{http_code}' -X PATCH -H 'content-type: application/json' -d "$(python3 -c 'import json,sys; print(json.dumps({"title": sys.argv[1]}))' "$T1")" "$API/v1/sessions/$S2")
say "PATCH to the taken title: HTTP $CODE; $(cat "$BODY" | cut -c1-240)"
check "a taken title is refused with 409 session-title-taken" sh -c "test '$CODE' = 409 && echo \"\$1\" | grep -q 'session-title-taken'" _ "$(cat "$BODY")"
check "the refusal names the next free generated name" sh -c "echo \"\$1\" | grep -q 'next free generated name is'" _ "$(cat "$BODY")"
PATCH=$(curl -s --noproxy '*' -X PATCH -H 'content-type: application/json' -d "$(python3 -c 'import json,sys; print(json.dumps({"model": sys.argv[1]}))' "$TARGET")" "$API/v1/sessions/$S1")
say "PATCH model: $(echo "$PATCH" | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d.get("model"), d.get("error",""), d.get("message",""))' 2>/dev/null | cut -c1-200)"
check "PATCH model succeeds and the session carries the new model" sh -c "echo \"\$1\" | python3 -c 'import json,sys; d=json.load(sys.stdin); assert d.get(\"model\")==sys.argv[1], d' '$TARGET'" _ "$PATCH"
stream_turn "$S1" "[[sandbar:pong]] Reply with exactly the word pong and nothing else." "$EV/q7-turn.sse"
DONE=$(sse_done_status "$EV/q7-turn.sse")
USED=$(api "/v1/sessions/$S1" | python3 -c 'import json,sys; ms=[m for m in json.load(sys.stdin).get("messages",[]) if m.get("role")=="assistant"]; print(ms[-1].get("model","") if ms else "")')
say "turn after PATCH model: done ${DONE:-none}; assistant model '$USED'"
check "the next turn completes (status '${DONE:-none}')" test "$DONE" = done
check "the next turn used the patched model ($TARGET)" test "$USED" = "$TARGET"
TH=$(chat_transcript_path q7a "$S1"); TOKENS=$(transcript_token_ids "$TH")
check "the turn's transcript is under sessions/chat/... ($TH)" test -f "$TH"
for S in "$S1" "$S2"; do curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$S" >/dev/null; done
for T in $TOKENS; do
  if wait_token_revoked "$T" 30; then ok "gateway token $T revoked after the session ended"; else verdict FAIL "gateway token $T is still live after the session ended"; fi
done
end PASS "generated titles unique across projects; taken title refused with the next free name; model PATCH used next turn; transcript kept; $COUNT models listed"
