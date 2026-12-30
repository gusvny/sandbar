#!/bin/bash
# P3: approve and reject fired at once -> exactly one 200, the other 409, and the end state
#   matches the winner. Two independent attempts are recorded.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=P3; begin P3 "approve and reject race"
ensure_up >/dev/null
DIV="In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests."
RACE_SUMMARY=""; RACE_OK=1; ATTEMPTS=2
for A in $(seq 1 "$ATTEMPTS"); do
  P="p3r$A"; mkws_approval "$P"; sleep 3
  M0=$(head_of "$P")
  T=$(new_task "$P" "P3 race attempt $A: exact quotient" "$DIV")
  if [ -z "$T" ]; then say "attempt $A: task new failed"; RACE_SUMMARY="$RACE_SUMMARY attempt$A=no-task;"; RACE_OK=0; continue; fi
  if ! wait_state "$T" awaiting_ruling 120; then
    say "attempt $A: task $T never waited ($(state_of "$T"))"
    curl -s --noproxy '*' -X POST "$API/v1/tasks/$T/cancel" >/dev/null
    RACE_SUMMARY="$RACE_SUMMARY attempt$A=never-waited;"; RACE_OK=0; continue
  fi
  ( curl -s --noproxy '*' --max-time 240 -o /dev/null -w '%{http_code}' -X POST "$API/v1/tasks/$T/approve" > "$EV/p3-a${A}-approve.code" ) & PA=$!
  ( curl -s --noproxy '*' --max-time 240 -o /dev/null -w '%{http_code}' -X POST -H 'content-type: application/json' -d '{"reason":"not wanted in the race"}' "$API/v1/tasks/$T/reject" > "$EV/p3-a${A}-reject.code" ) & PR=$!
  wait "$PA" "$PR"
  AC=$(cat "$EV/p3-a${A}-approve.code"); RC=$(cat "$EV/p3-a${A}-reject.code")
  CS=$(wait_closed "$T" 120); END=$(close_of "$T"); M1=$(head_of "$P")
  # approve answers 200, or 202 when the landing runs on after the answer; both mean accepted.
  if [ "$AC" = 200 ] || [ "$AC" = 202 ]; then W=approve; elif [ "$RC" = 200 ]; then W=reject; else W=none; fi
  ONE=$(printf '%s\n%s\n' "$AC" "$RC" | grep -cE '^(200|202)$' || true)
  N409=$(printf '%s\n%s\n' "$AC" "$RC" | grep -c '^409$' || true)
  MATCH=0
  if [ "$W" = approve ] && [ "$END" = completed ] && [ "$M1" != "$M0" ]; then MATCH=1; fi
  if [ "$W" = reject ] && [ "$END" = canceled ] && [ "$M1" = "$M0" ]; then MATCH=1; fi
  say "attempt $A: approve -> $AC, reject -> $RC; winner ${W:-none}; end ${END:-timeout}; main $([ "$M1" = "$M0" ] && echo unmoved || echo moved)"
  RACE_SUMMARY="$RACE_SUMMARY attempt$A approve=$AC reject=$RC end=${END:-timeout} winner=${W:-none};"
  if [ "$ONE" != 1 ] || [ "$N409" != 1 ] || [ "$MATCH" != 1 ]; then RACE_OK=0; fi
done
check "both races: exactly one 200 and one 409, and the end state matches the winner" test "$RACE_OK" = 1
end PASS "two attempts recorded:$RACE_SUMMARY"
