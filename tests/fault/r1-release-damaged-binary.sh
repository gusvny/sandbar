#!/bin/bash
# R1: a selected release whose bin/sandbar does not match its manifest -> `up` refuses with
#   a named reason before starting anything: no process and no listener on the ports.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=R1; begin R1 "selected release with a damaged binary"
"$S" down | tail -1 | say
REL="$SANDBAR_HOME/releases/0.0.1"
rm -rf "$REL" "$SANDBAR_HOME/releases/current"
mkdir -p "$REL/bin"
printf '#!/bin/sh\nexit 0\n' > "$REL/bin/sandbar"; chmod +x "$REL/bin/sandbar"
python3 - "$REL" <<'PY'
import json, os, sys
root = sys.argv[1]
m = {
    "version": "0.0.1",
    "sandbar_commit": "damaged-test",
    "gateway_commit": "damaged-test",
    "built_at": "2026-01-01T00:00:00Z",
    "runner_image_tag": "sandbar-runner:pi-gw-s12",
    "project_file_format": 1,
    "files": {"bin/sandbar": "0" * 64},
}
with open(os.path.join(root, "MANIFEST.json"), "w") as f:
    json.dump(m, f, indent=2)
PY
printf '0.0.1\n' > "$SANDBAR_HOME/releases/current"
OUT=$("$S" up 2>&1); RC=$?
say "up with the damaged selected release (exit $RC): $(echo "$OUT" | tr '\n' '|')"
P=$(ps eww -axo command= | grep -F "SANDBAR_HOME=$SANDBAR_HOME" | grep -cE "sandbar serve|sandbar-gateway serve|temporal server start-dev" || true)
L=$(listeners)
REC=$(ls "$SANDBAR_HOME/run" 2>/dev/null | grep -cE '^(serve|gateway|temporal)\.json$' || true)
check "up refuses (non-zero exit)" test "$RC" -ne 0
check "the reason is named: release-hash-mismatch for bin/sandbar" sh -c 'echo "$1" | grep -q "release-hash-mismatch" && echo "$1" | grep -q "bin/sandbar"' _ "$OUT"
check "nothing started: no process of ours (got $P)" test "$P" = 0
check "nothing listening on the ports (got $L)" test "$L" = 0
check "no process record was written (got $REC)" test "$REC" = 0
rm -rf "$REL" "$SANDBAR_HOME/releases/current"
"$S" up | tail -1 | say
"$S" status | tail -1 | say
check "removing the selection restores the development start (all green)" sh -c '"$1" status | tail -1 | grep -q "all green"' _ "$S"
end PASS "damaged selected release refused by release-hash-mismatch; no process, no listener; selection removed and up green"
