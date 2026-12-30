#!/bin/bash
# C4: 200 tasks opened in a loop, each cancelled right away -> 200 distinct ids, no error from
# the id generation path surfaces to the caller, every task closed, no container left.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=C4; begin C4 "200 ids"
ensure_up >/dev/null; rm -f "$EV"/c4-*
IDS="$EV/c4-ids.txt"; : > "$IDS"; OUT="$EV/c4-responses.txt"; : > "$OUT"
START=$(date +%s); PIDS=()
for i in $(seq 1 200); do
  R=$(curl -s --noproxy '*' -X POST "$API/v1/tasks" -H 'content-type: application/json' -d '{"project":"demo","title":"C4 id probe '"$i"'","desc":"Append a section Usage to README.md with two sentences on how to run the tests. Do not change any other file."}' 2>&1)
  id=$(echo "$R" | j "d.get('id','')" 2>/dev/null)
  if [ -z "$id" ]; then echo "$R" >> "$OUT"; else echo "$id" >> "$IDS"; ( echo "$(api_code -X POST "$API/v1/tasks/$id/cancel")" >> "$OUT" ) & PIDS+=($!); fi
  while [ "${#PIDS[@]}" -ge 6 ]; do wait "${PIDS[0]}"; PIDS=("${PIDS[@]:1}"); done
done
for p in ${PIDS[@]+"${PIDS[@]}"}; do wait "$p"; done; OPENED=$(date +%s)
say "opened and cancelled 200 in $((OPENED-START)) s"
DISTINCT=$(sort -u "$IDS" | wc -l | tr -d ' '); BAD=$(grep -vcE '^[0-9]{6}-[0-9A-Za-z]{4}$' "$IDS" || true)
check "200 ids, all distinct (got $DISTINCT distinct of $(wc -l < "$IDS" | tr -d ' '))" test "$DISTINCT" = 200
check "every id has the declared shape (bad $BAD)" test "$BAD" = 0
check "no id-generation or store error surfaced to the caller" test "$(grep -ci 'draw\|store\|temporal\|error' "$OUT" || true)" = 0
CODES=$(sort "$OUT" | tr '\n' ' '); say "cancel answers: $CODES"
BADN=$(grep -vcE '^(200|409)$' "$OUT" || true); check "every cancel answered 200 or 409 (other: $BADN)" test "$BADN" = 0
for i in $(seq 1 120); do OPEN=$(api "/v1/tasks?project=demo&limit=1000" | j "sum(1 for t in d if not t.get('close_state'))"); [ "$OPEN" = 0 ] && break; sleep 1; done
say "open tasks after $i s: $OPEN; distinct run dirs: $(ls "$WS/demo/.sandbar/runs" | sort -u | wc -l | tr -d ' ')"
# Diagnostics only (the assertion below is unchanged): name a few tasks that stayed open and
# the state each is in, so a product-side stop is read from the task, not guessed.
if [ "$OPEN" != 0 ]; then
  LEFT_OPEN=$(api "/v1/tasks?project=demo&limit=1000" | j "','.join(t['id']+':'+str(t.get('state')) for t in d if not t.get('close_state'))")
  say "still open: ${LEFT_OPEN:0:400}"
fi
check "every task closed" test "$OPEN" = 0
end PASS "200 distinct well-formed ids, no error surfaced, all closed"
