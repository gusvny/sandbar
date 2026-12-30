#!/bin/bash
# Q8: GET /v1/projects/{id}/knowledge lists entries with their front matter; a completed
#   task's history starts with the front matter keys; `sandbar history backfill` adds it to a
#   file without it and leaves a file that has it untouched.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=Q8; begin Q8 "knowledge entries, history front matter and backfill"
ensure_up >/dev/null; mkws_know q8
# A knowledge entry under the app repository, with complete front matter.
mkdir -p "$WS/q8/app/docs"
cat > "$WS/q8/app/docs/q8-note.md" <<'MD'
---
title: "Q8 knowledge note"
category: note
status: final
updated: 2026-12-01
tags: [q8, knowledge]
---

# Q8 knowledge note

A note listed by the knowledge endpoint.
MD
printf '\n[[knowledges]]\nid = "docs"\npath = "docs"\n' >> "$WS/q8/app/sandbar.project"
git -C "$WS/q8/app" add -A && git -C "$WS/q8/app" -c user.name=demo -c user.email=demo@example.invalid commit -qm "q8: docs knowledge path and a note"
# The canned model does the skeleton ticket's fix; landing and history writing are real.
ENTRIES=$(api /v1/projects/q8/knowledge)
say "knowledge entries: $(echo "$ENTRIES" | python3 -c 'import json,sys; print([(e.get("path"),e.get("category"),e.get("title")) for e in json.load(sys.stdin).get("entries",[])])')"
check "GET knowledge lists the note with its front matter" sh -c "echo \"\$1\" | python3 -c 'import json,sys; es=json.load(sys.stdin)[\"entries\"]; e=next(x for x in es if x[\"path\"].endswith(\"q8-note.md\")); assert e[\"title\"]==\"Q8 knowledge note\" and e[\"category\"]==\"note\" and e[\"status\"]==\"final\" and e[\"updated\"]==\"2026-12-01\" and e[\"tags\"]==[\"q8\",\"knowledge\"], e' " _ "$ENTRIES"
T=$(new_task q8 "Q8: exact quotient" "[[sandbar:agent-done]] In calc.py, make div return the exact quotient as a float instead of truncating. Do not change the tests.")
if [ -z "$T" ]; then end BLOCKED "task new failed"; exit 0; fi
CS=$(wait_closed "$T" 300); H=$(history_of "$T")
say "task $T close_state ${CS:-TIMEOUT}; history '$H'"
check "the task completed" test "$CS" = completed
check "the history file exists ($H)" test -f "$H"
check "the history file starts with the front matter delimiter" test "$(head -1 "$H")" = "---"
check "its front matter carries the document keys and task facts" sh -c "grep -q '^title:' '$H' && grep -q '^category: history$' '$H' && grep -q '^status: completed$' '$H' && grep -q '^updated:' '$H' && grep -q '^tags:' '$H' && grep -q '^task: $T$' '$H' && grep -q '^project: q8$' '$H' && grep -q '^closed_at:' '$H'"
# Backfill: one old file without front matter, one that already has it.
HIST="$WS/q8/knowledge/history/202611"; mkdir -p "$HIST"
printf '# An old history note\n\nWritten before front matter existed.\n' > "$HIST/old-note.md"
cat > "$HIST/keep-note.md" <<'MD'
---
title: "Already has front matter"
category: history
status: completed
updated: 2026-11-30
tags: []
task: keep-note
---

# Already has front matter

This file must not be touched.
MD
OLD0=$(cat "$HIST/old-note.md"); KEEP0=$(cat "$HIST/keep-note.md")
OUT=$("$S" history backfill q8 2>&1); RC=$?; say "backfill (exit $RC): $(echo "$OUT" | tail -3 | tr '\n' '|')"
check "backfill succeeds (exit $RC)" test "$RC" = 0
check "the file without front matter now starts with it" test "$(head -1 "$HIST/old-note.md")" = "---"
check "the added front matter carries a title and category history" sh -c "grep -q '^title:' '$HIST/old-note.md' && grep -q '^category: history$' '$HIST/old-note.md' && grep -q '^updated:' '$HIST/old-note.md'"
check "the file that already had front matter is untouched" test "$(cat "$HIST/keep-note.md")" = "$KEEP0"
check "the old body is kept under the added front matter" sh -c "grep -q 'Written before front matter existed' '$HIST/old-note.md'"
check "backfill reports what it changed" sh -c "grep -q 'file(s) changed; nothing committed' <<<'$OUT'"
end PASS "knowledge lists the note's front matter; history starts with its keys; backfill added one and left one untouched"
