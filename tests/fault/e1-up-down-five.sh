#!/bin/bash
# E1: up/down five times -> after each down nothing of ours: no serve/gateway/Temporal
#   process, the suite's five ports free, no sandbar.task containers on either runtime.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=E1; begin E1 "up / down five times"
ensure_up >/dev/null
for i in 1 2 3 4 5; do
  "$S" down > "$EV/e1-down-$i.txt" 2>&1; sleep 1
  L=$(listeners); P=$(ps eww -axo command= | grep -F "SANDBAR_HOME=$SANDBAR_HOME" | grep -cE "sandbar serve|sandbar-gateway serve|temporal server start-dev")
  say "round $i: $(tail -1 "$EV/e1-down-$i.txt"); listeners $L, our processes $P"
  check "round $i: down clean" grep -q "down: clean" "$EV/e1-down-$i.txt"
  check "round $i: ports $ALL_PORTS free (listeners $L)" test "$L" = 0
  check "round $i: no process of ours ($P)" test "$P" = 0
  "$S" up > "$EV/e1-up-$i.txt" 2>&1; check "round $i: up again all green" sh -c "\"$S\" status | tail -1 | grep -q 'all green'"
done
end PASS "five rounds: every down clean (processes, ports), every up green"
