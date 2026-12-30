#!/bin/bash
# D4: the project file edited to invalid TOML while no task is open
#   -> `project show` refuses with a named reason; opening a task refuses.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=D4; begin D4 "invalid project file"
ensure_up >/dev/null
cp "$WS/demo/app/sandbar.project" "$EV/d4-sandbar.project.bak"
printf '\nthis is = not valid toml [[[\n' >> "$WS/demo/app/sandbar.project"
OUT=$("$S" project show demo 2>&1); RC=$?; say "project show (exit $RC): $(echo "$OUT" | head -1 | cut -c1-200)"
check "project show refuses (non-zero exit)" test "$RC" -ne 0
check "reason names the project file and the parse problem" sh -c "echo \"\$1\" | grep -qi 'project file' && echo \"\$1\" | grep -qi 'parse\|toml\|line'" _ "$OUT"
OUT2=$("$S" task new --project demo --title "D4 probe" --desc "Append a section Usage to README.md with two sentences on how to run the tests." 2>&1); RC2=$?; say "task new (exit $RC2): $(echo "$OUT2" | head -1 | cut -c1-200)"
check "opening a task refuses (non-zero exit, no task id)" test "$RC2" -ne 0 -a -z "$(echo "$OUT2" | grep -o 'task [0-9]\{6\}-')"
cp "$EV/d4-sandbar.project.bak" "$WS/demo/app/sandbar.project"
check "restored: project show works again" "$S" project show demo
end PASS "project show and task new refuse with a named parse reason"
