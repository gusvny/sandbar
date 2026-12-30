#!/bin/bash
# E2: up twice without down -> the second reports already running for every component and
#   starts nothing.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=E2; begin E2 "up twice"
ensure_up >/dev/null; P1="$(pid_of serve) $(pid_of gateway) $(pid_of temporal)"
OUT=$("$S" up); P2="$(pid_of serve) $(pid_of gateway) $(pid_of temporal)"
say "$OUT"
check "three lines, all already running" test "$(grep -c "already running" <<<"$OUT")" = 3
check "nothing started: pids unchanged" test "$P1" = "$P2"
check "one serve, one gateway, one temporal process" test "$(ps eww -axo command= | grep -F "SANDBAR_HOME=$SANDBAR_HOME" | grep -cE "sandbar serve|sandbar-gateway serve|temporal server start-dev")" = 3
end PASS "second up: already running x3, pids unchanged"
