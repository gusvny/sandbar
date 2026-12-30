#!/bin/bash
# B2: cancel during a verification step (slow gate) -> same expectations as B1.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=B2; begin B2 "cancel during the verification step"
ensure_up >/dev/null; mkws_slow slow; M0=$(head_of slow)
T=$(new_task slow "Cancel probe B2: exact quotient" "In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
V=$(wait_activity_open "$T" verify:tests 200); [ -n "$V" ] || { end BLOCKED "the verification step never opened"; exit 0; }
"$S" task cancel "$T" | say
sleep 3; CS=$(close_of "$T"); H=$(history_of "$T")
check "close_state canceled (got '$CS')" test "$CS" = canceled
check "no landing: main unmoved and worktree commit empty" test "$(head_of slow)" = "$M0" -a -z "$(tk "$T" | j "d['worktrees'][0]['commit'] or ''")"
check "history written ($H)" test -f "$H"
CODE=$(api_code -X POST "$API/v1/tasks/$T/cancel"); check "second cancel answers 409 (got $CODE)" test "$CODE" = 409
end PASS "canceled during verification, second cancel 409"
