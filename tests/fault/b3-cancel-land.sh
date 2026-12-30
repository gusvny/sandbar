#!/bin/bash
# B3: cancel during land. Land lasts well under a second, so the cancel is sent the moment the
# land container appears; if the task is already closed by then, record that and the guarantees.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=B3; begin B3 "cancel during land"
ensure_up >/dev/null; mkws b3; M0=$(head_of b3)
T=$(new_task b3 "Cancel probe B3: exact quotient" "In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
wait_state "$T" landed 200 || { end BLOCKED "landing state never seen"; exit 0; }   # landing runs on the host
OUT=$("$S" task cancel "$T" 2>&1); RC=$?; M1=$(head_of b3); CS=$(close_of "$T")
say "cancel output (exit $RC): $(echo "$OUT" | head -2 | tr '\n' '|')"
say "main $(git -C "$WS/b3/app" rev-parse --short $M0) -> $(git -C "$WS/b3/app" rev-parse --short $M1); close_state: $CS; reason: $(reason_of "$T")"
if [ "$M1" != "$M0" ]; then
  # The landing had already taken effect before the cancel: a cancel after that point must not
  # say the task was canceled while main moved under the ticket's name.
  say "land rows:"; acts_of "$T" | grep -E " land | close " | say
  if [ "$CS" = canceled ]; then verdict FAIL "main moved ($T names a commit on main) but the task is canceled: a landing after/with the cancel is not refused"; else ok "land completed before the cancel took effect; task $CS"; fi
else
  ok "main unmoved; task $CS"
fi
H=$(history_of "$T"); check "history written ($H)" test -f "$H"
end PASS "land vs cancel: $([ "$M1" != "$M0" ] && echo "land had taken effect first, task $CS" || echo "canceled before any move")"
