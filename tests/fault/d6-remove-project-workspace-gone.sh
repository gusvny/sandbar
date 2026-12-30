#!/bin/bash
# D6: a project whose workspace directory was removed while one of its tasks is open.
#   -> DELETE /v1/projects/{id} refuses, says the workspace is gone and offers ?force=true
#      (which closes the tasks as canceled without history and removes the project); force
#      then does exactly that, so a stray project needs no hand steps.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=D6; begin D6 "remove a project whose workspace is gone"
ensure_up >/dev/null
mkws d6gone
T=$(new_task d6gone "D6 probe: document README" "Append a section 'Usage' to README.md with two sentences on how to run the tests. Do not change any other file.")
[ -n "$T" ] || { end BLOCKED "the task was not created"; exit 0; }
for i in $(seq 1 120); do acts_of "$T" | grep -q ' agent ' && break; sleep 0.25; done
say "task $T state: $(state_of "$T"); agent row: $(acts_of "$T" | grep -c ' agent ')"
rm -rf "$WS/d6gone"; say "workspace removed by hand: $WS/d6gone is gone"

RAW=$(curl -s --noproxy '*' -w '\n%{http_code}' -X DELETE "$API/v1/projects/d6gone"); CODE=${RAW##*$'\n'}; BODY=${RAW%$'\n'*}
say "DELETE without force: $CODE $BODY"
check "without force the removal is refused (got $CODE)" test "$CODE" = 409
check "the refusal names the open task" sh -c 'printf %s "$1" | grep -q "$2"' _ "$BODY" "$T"
check "the refusal says the workspace is gone" sh -c 'printf %s "$1" | grep -qi "workspace" && printf %s "$1" | grep -qi "can no longer be loaded"' _ "$BODY"
check "the refusal offers force=true without history" sh -c 'printf %s "$1" | grep -q "force=true" && printf %s "$1" | grep -qi "without history"' _ "$BODY"
check "nothing was removed yet (still registered)" sh -c '"$1" project list | grep -q d6gone' _ "$S"

RAW=$(curl -s --noproxy '*' -w '\n%{http_code}' -X DELETE "$API/v1/projects/d6gone?force=true"); CODE=${RAW##*$'\n'}; BODY=${RAW%$'\n'*}
say "DELETE force=true: $CODE $BODY"
check "force removes the project (got $CODE)" test "$CODE" = 200
check "the response names the task as canceled" python3 -c 'import json,sys; d=json.loads(sys.argv[1]); sys.exit(0 if d.get("removed") is True and d.get("canceled") == [sys.argv[2]] else 1)' "$BODY" "$T"
check "the response says the task closed without history" python3 -c 'import json,sys; d=json.loads(sys.argv[1]); sys.exit(0 if d.get("without_history") == [sys.argv[2]] else 1)' "$BODY" "$T"
check "the task is closed canceled" test "$(close_of "$T")" = canceled
ROW=$(close_row "$T")
check "the close row records no history and why" python3 -c '
import json, sys
res = json.loads(sys.argv[1]).get("result") or {}
ok = res.get("history_path") == "" and "workspace is gone" in (res.get("history_skipped") or "")
sys.exit(0 if ok else 1)
' "$ROW"
check "the project is gone from the API (404)" sh -c '"$1" project show d6gone 2>&1 | grep -q project-not-found' _ "$S"
check "the project is gone from the list" sh -c '! "$1" project list | grep -q d6gone' _ "$S"
end PASS "a project whose workspace is gone is refused by name, then removed by force with its task canceled and no history"
