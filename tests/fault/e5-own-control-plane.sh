#!/bin/bash
# E5: the suite talks only to the control plane it started itself.
#   -> the API and gateway URLs are the scratch run records' (never a default), and the API
#      listener is the pid the record names; a listener that is not this scratch instance on
#      one of the suite's ports is refused by name before a scenario starts; PORTSET picks
#      the port set and the suite writes it into the scratch data directory. Run the suite
#      with PORTSET=1 to exercise a non-default set end to end.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=E5; begin E5 "the suite talks only to its own control plane"
ensure_up >/dev/null

# (a) the live suite: every URL is the run record's, and the API listener is the recorded pid.
SERVE_PID=$(pid_of serve)
check "the API URL is the port the scratch run record names ($API)" test -n "$API" -a "$API" = "http://127.0.0.1:$(record_value serve api_port)"
check "that port is this run's port set ($PORT_API)" test "$(record_value serve api_port)" = "$PORT_API"
check "the gateway proxy URL is the gateway record's ($GW)" test "$GW" = "http://$(record_value gateway proxy)"
check "the gateway admin URL is the gateway record's ($GWA)" test "$GWA" = "http://127.0.0.1:$(record_value gateway port)"
check "the API listener is the pid the record names ($SERVE_PID)" test "$(listener_pids "$PORT_API" | tr '\n' ' ')" = "$SERVE_PID "

# (b) a listener this scratch home did not start, on a port set of its own, is refused.
#     Pick the first whole port set whose five ports are free (and that is not this suite's
#     own set): a real leftover stack may hold the set this scenario used to hard-code.
GHOME="$SCRATCH/guard-home"; rm -rf "$GHOME"; mkdir -p "$GHOME"
set_stranger_ports() {
  GSET=$1
  GAPI=$((8790 + GSET * 100)); GPROXY=$((GAPI + 3)); GADMIN=$((GAPI + 4))
  GTEMPORAL=$((GSET * 100 + 7234)); GTUI=$((GSET * 100 + 8234))
}
stranger_ports_free() {
  local p
  for p in "$GAPI" "$GPROXY" "$GADMIN" "$GTEMPORAL" "$GTUI"; do
    [ -z "$(listener_pids "$p")" ] || return 1
  done
  return 0
}
GSET=0
while :; do
  set_stranger_ports "$GSET"
  if [ "$GSET" -ne "$PORTSET" ] && stranger_ports_free; then break; fi
  GSET=$((GSET + 1))
  if [ "$GSET" -gt 100 ]; then end BLOCKED "no free port set for the stranger"; exit 0; fi
done
env -u SANDBAR_HOME python3 -m http.server "$GAPI" --bind 127.0.0.1 >/dev/null 2>&1 & STRANGER=$!; sleep 1
say "a stranger holds the API port of port set $GSET ($GAPI)"
OUT=$( env SANDBAR_HOME="$GHOME" PORTSET="$GSET" bash -c '. "$1/lib.sh"; begin E5x "guard probe"' _ "$FAULT_DIR" 2>&1 ); RC=$?
say "begin (exit $RC): $(echo "$OUT" | tr '\n' '|')"
check "begin refuses while a foreign listener holds the port set (exit $RC)" test "$RC" -ne 0
check "the refusal names the held port" sh -c 'printf %s "$1" | grep -q "ports $2 are held"' _ "$OUT" "$GAPI"
check "the refusal says why and the way out" sh -c 'printf %s "$1" | grep -q "are held by another instance; stop it or use a different port set"' _ "$OUT"
check "the refusal names the port set it would use ($GSET)" sh -c 'printf %s "$2" | grep -q "PORTSET=$1"' _ "$GSET" "$OUT"
check "the refused run wrote no ports.json" test ! -e "$GHOME/ports.json"
kill "$STRANGER" 2>/dev/null; wait "$STRANGER" 2>/dev/null; sleep 0.5

# (c) with the port free the same scratch home is accepted, the port set is written where the
#     control plane reads it, and the API URL stays empty until an instance exists -- the
#     suite never falls back to a default port.
OUT=$( env SANDBAR_HOME="$GHOME" PORTSET="$GSET" bash -c '. "$1/lib.sh"; begin E5y "port set probe"; printf "api=%s\n" "$API"' _ "$FAULT_DIR" 2>&1 ); RC=$?
say "begin (exit $RC): $(echo "$OUT" | tr '\n' '|')"
check "with the port free, begin accepts the scratch home (exit $RC)" test "$RC" = 0
check "no instance yet: the API URL is empty, not a default" sh -c 'printf %s "$1" | grep -qx "api="' _ "$OUT"
check "ports.json holds the port set ($GAPI/$GPROXY/$GADMIN/$GTEMPORAL/$GTUI)" python3 -c '
import json, sys
got = json.load(open(sys.argv[1]))
want = {"api_port": int(sys.argv[2]), "gateway_proxy_port": int(sys.argv[3]), "gateway_admin_port": int(sys.argv[4]),
        "temporal_port": int(sys.argv[5]), "temporal_ui_port": int(sys.argv[6])}
sys.exit(0 if got == want else 1)
' "$GHOME/ports.json" "$GAPI" "$GPROXY" "$GADMIN" "$GTEMPORAL" "$GTUI"
check "the control plane reads that port set from the data directory" sh -c 'env SANDBAR_HOME="$2" "$1" status 2>/dev/null | grep -q "api_port $3"' _ "$S" "$GHOME" "$GAPI"

say "suite port set $PORTSET: api $PORT_API, gateway $PORT_GW_PROXY/$PORT_GW_ADMIN, temporal $PORT_TEMPORAL/$PORT_TEMPORAL_UI"
end PASS "the suite refuses a port set another instance holds and takes every URL from its own run records"
