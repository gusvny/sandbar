#!/bin/bash
# C3: ten tasks at once on ten fresh demo repos -> all definite; record concurrency, wall time,
# per-task time, and whether the gateway or container limits were a bottleneck.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=C3; begin C3 "ten tasks at once"
ensure_up >/dev/null; rm -f "$EV"/c3-*
for i in 1 2 3 4 5 6 7 8 9 10; do mkws "load$i"; done
CONC="$EV/c3-concurrency.txt"; : > "$CONC"
( while true; do echo "$(date +%s) $(nverifications)"; sleep 1; done ) > "$CONC" & SAMPLER=$!
START=$(date +%s); PIDS=()
for i in 1 2 3 4 5 6 7 8 9 10; do
  ( "$S" task new --project "load$i" --title "C3 load $i: exact quotient" --desc "In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests." | grep -o 'task [0-9]\{6\}-[0-9A-Za-z]\{4\}' | cut -d' ' -f2 > "$EV/c3-task$i.id" ) & PIDS+=($!)
done
wait "${PIDS[@]}"; OPENED=$(date +%s)
say "opened in $((OPENED-START)) s"
for i in 1 2 3 4 5 6 7 8 9 10; do ( id=$(cat "$EV/c3-task$i.id"); c=$(wait_closed "$id" 900); e=$(date +%s); echo "$i $id ${c:-TIMEOUT} $((e-START))" >> "$EV/c3-done.txt" ) & done
while [ ! -s "$EV/c3-done.txt" ] || [ "$(wc -l < "$EV/c3-done.txt")" -lt 10 ]; do sleep 2; done; END=$(date +%s)
kill "$SAMPLER" 2>/dev/null
sort -n "$EV/c3-done.txt" | say
COMPLETED=$(awk '$3=="completed"' "$EV/c3-done.txt" | wc -l | tr -d ' ')
MAXC=$(awk '{if ($2>m) m=$2} END {print m+0}' "$CONC")
TIMES=$(awk '{print $4}' "$EV/c3-done.txt" | sort -n | tr '\n' ' ')
say "wall $((END-START)) s; completed $COMPLETED/10; max concurrent verification runs $MAXC; per-task close times (s since open): $TIMES"
say "serve/gateway/temporal logs: errors $(grep -ci 'error\|panic\|throttl\|429\|rate limit' "$SANDBAR_HOME/log/serve.log" "$SANDBAR_HOME/log/gateway.log" "$SANDBAR_HOME/log/temporal.log" | tr '\n' ' ')"
check "all ten definite" test "$(grep -vc TIMEOUT "$EV/c3-done.txt")" = 10
check "serve alive" kill -0 "$(pid_of serve)"
for i in 1 2 3 4 5 6 7 8 9 10; do id=$(cat "$EV/c3-task$i.id"); [ "$(close_of "$id")" = completed ] || say "load$i $id: $(reason_of "$id" | cut -c1-160)"; done
check "all ten completed" test "$COMPLETED" = 10
end PASS "10/10 definite, completed $COMPLETED, max $MAXC concurrent verification runs, wall $((END-START)) s"
