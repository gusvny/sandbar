#!/bin/bash
# E3: a port that `up` needs is already taken by an unrelated process
#   -> `up` refuses with a named reason and leaves nothing behind.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=E3; begin E3 "port taken by a stranger"
"$S" down | tail -1 | say
env -u SANDBAR_HOME python3 -m http.server "$PORT_API" --bind 127.0.0.1 >/dev/null 2>&1 & STRANGER=$!; sleep 1
OUT=$("$S" up 2>&1); RC=$?; say "up (exit $RC): $(echo "$OUT" | tr '\n' '|')"
check "up refuses (non-zero exit)" test "$RC" -ne 0
check "reason names the port and that it is not sandbar's" sh -c "echo \"\$1\" | grep -q 'port $PORT_API' && echo \"\$1\" | grep -qi 'not started by sandbar'" _ "$OUT"
sleep 1; P=$(ps eww -axo command= | grep -F "SANDBAR_HOME=$SANDBAR_HOME" | grep -cE "sandbar serve|sandbar-gateway serve|temporal server start-dev"); L=$(listeners)
say "after the refusal: our processes $P, listeners $L (1 is the stranger), records: $(ls "$SANDBAR_HOME/run" 2>/dev/null | tr '\n' ' ')"
check "leaves nothing behind (no process of ours; only the stranger listening)" test "$P" = 0 -a "$L" = 1
kill "$STRANGER" 2>/dev/null; sleep 0.5
"$S" down | tail -1 | say; ensure_up | say
end PASS "up refuses by name and leaves nothing behind"
