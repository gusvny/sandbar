#!/bin/bash
# Q6: image attachments end to end: upload, a vision turn completes, a non-vision model is
#   refused by name, another session's attachment is refused, deleting an unsent one works.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=Q6; begin Q6 "session image attachments"
ensure_up >/dev/null; mkws q6
MODELS=$(api /v1/models)
VISION=$(echo "$MODELS" | python3 -c 'import json,sys; ms=json.load(sys.stdin).get("models",[]); print(next((m["id"] for m in ms if m.get("vision")), ""))')
TEXT=$(echo "$MODELS" | python3 -c 'import json,sys; ms=json.load(sys.stdin).get("models",[]); print(next((m["id"] for m in ms if not m.get("vision")), ""))')
say "vision model: ${VISION:-none}; text-only model: ${TEXT:-none}"
if [ -z "$VISION" ] || [ -z "$TEXT" ]; then end BLOCKED "the gateway catalogue has no vision and/or text-only model"; exit 0; fi
PNG=$(python3 - <<'PY'
import base64, struct, zlib
w = h = 4
raw = b''.join(b'\x00' + bytes([220, 20, 20, 255]) * w for _ in range(h))
def chunk(t, d):
    return struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d) & 0xffffffff)
png = b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 6, 0, 0, 0)) + chunk(b'IDAT', zlib.compress(raw)) + chunk(b'IEND', b'')
print(base64.b64encode(png).decode())
PY
)
S1=$(new_session_with q6 developer "$VISION")
S2=$(new_session_with q6 developer "$TEXT")
S3=$(new_session_with q6 developer "$VISION")
if [ -z "$S1" ] || [ -z "$S2" ] || [ -z "$S3" ]; then
  [ -n "$S1" ] && curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$S1" >/dev/null
  [ -n "$S2" ] && curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$S2" >/dev/null
  [ -n "$S3" ] && curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$S3" >/dev/null
  end BLOCKED "could not open the three sessions"
  exit 0
fi
say "sessions: vision $S1, text-only $S2, other $S3"
A1=$(upload_attachment "$S1" dot.png image/png "$PNG")
A2=$(upload_attachment "$S2" dot.png image/png "$PNG")
A3=$(upload_attachment "$S1" unused.png image/png "$PNG")
check "the PNG upload returns an attachment id" test -n "$A1" -a -n "$A2" -a -n "$A3"
CODE=$(stream_turn_attachments "$S1" "[[sandbar:pong]] What colour is this image? Answer in one word." "$EV/q6-vision.sse" "$A1")
DONE=$(sse_done_status "$EV/q6-vision.sse")
say "vision turn: HTTP $CODE, done status ${DONE:-none}"
check "the vision turn completes (HTTP $CODE, status '${DONE:-none}')" test "$CODE" = 200 -a "$DONE" = done
CODE2=$(stream_turn_attachments "$S2" "What colour is this image?" "$EV/q6-text-only.sse" "$A2")
BODY2=$(cat "$EV/q6-text-only.sse")
say "text-only turn: HTTP $CODE2; $(echo "$BODY2" | head -1 | cut -c1-200)"
check "the non-vision model is refused by name (HTTP $CODE2)" sh -c "test '$CODE2' = 400 && echo \"\$1\" | grep -q 'model-cannot-see-images' && echo \"\$1\" | grep -q '$VISION'" _ "$BODY2"
CODE3=$(stream_turn_attachments "$S3" "Use this image." "$EV/q6-other-session.sse" "$A1")
BODY3=$(cat "$EV/q6-other-session.sse")
say "other session's attachment: HTTP $CODE3; $(echo "$BODY3" | head -1 | cut -c1-200)"
check "another session's attachment is refused (HTTP $CODE3)" sh -c "test '$CODE3' = 400 && echo \"\$1\" | grep -q 'attachment-refused' && echo \"\$1\" | grep -q 'does not belong to session $S3'" _ "$BODY3"
DEL=$(api_code -X DELETE "$API/v1/sessions/$S1/attachments/$A3")
LEFT=$(api "/v1/sessions/$S1" | python3 -c "import json,sys; d=json.load(sys.stdin); print(sum(1 for a in d.get('attachments',[]) if a.get('id')=='$A3'))")
CODE4=$(stream_turn_attachments "$S1" "Use the deleted image." "$EV/q6-deleted.sse" "$A3")
BODY4=$(cat "$EV/q6-deleted.sse")
say "delete unsent: HTTP $DEL; still listed: $LEFT; sending it: HTTP $CODE4"
check "deleting an unsent attachment works (HTTP $DEL, listed $LEFT)" test "$DEL" = 200 -a "$LEFT" = 0
check "the deleted attachment can no longer be sent (HTTP $CODE4)" sh -c "test '$CODE4' = 400 && echo \"\$1\" | grep -q 'attachment-refused'" _ "$BODY4"
TH=$(chat_transcript_path q6 "$S1"); TOKENS=$(transcript_token_ids "$TH")
check "the vision turn's transcript is under sessions/chat/... ($TH)" test -f "$TH"
for S in "$S1" "$S2" "$S3"; do curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$S" >/dev/null; done
for T in $TOKENS; do
  if wait_token_revoked "$T" 30; then ok "gateway token $T revoked after the session ended"; else verdict FAIL "gateway token $T is still live after the session ended"; fi
done
end PASS "vision turn done; transcript kept; text-only refused by name ($VISION); other session's image refused; unsent attachment deleted"
