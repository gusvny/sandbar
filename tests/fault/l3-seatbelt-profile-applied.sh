#!/bin/bash
# L3: the Seatbelt profile is really applied. A session command runs under the session's
#   sandbox: its HOME and TMPDIR are the session's sandbox state directory, it can write in
#   the project root and nowhere outside it, and a second sandbox cannot be applied inside it
#   (it already runs in one). The profile at the session's control directory -- read while
#   the turn runs -- denies by default and scopes writes to the project root and the state
#   directory.
#
#   The shim's recorded command line: the control plane writes one shell shim per turn into
#   the session's control directory, and its text is the invocation it uses --
#   `exec /usr/bin/sandbox-exec -f "$(dirname "$0")/sandbox.sb" /bin/bash "$@"` -- so the
#   shim names the very `sandbox.sb` this scenario reads while the turn runs. The shim is read
#   with it (see below); what the shim is *not*: it prints nothing into the state directory,
#   and `control/` may not change to make it.
#   Why not the command's parent command line: sandbox-exec execs its program in place, so the
#   command's parent is the shim's shell (whose parent is the control plane) and no
#   `sandbox-exec` process is left in the tree to read. Two levels up is the control plane
#   process itself, and `/bin/ps` cannot run inside the profile at all (it carries
#   `com.apple.system-task-ports.read`; the exec is refused), so a command cannot record its
#   own ancestry: the sandbox's own refusals are the record instead.
source "$(dirname "$0")/lib.sh"; SCENARIO_ID=L3; begin L3 "the session command runs under the written Seatbelt profile"
ensure_up >/dev/null; mkws l3
SESS=$(new_session l3 developer)
if [ -z "$SESS" ]; then end BLOCKED "could not open a session"; exit 0; fi
TH=$(chat_transcript_path l3 "$SESS")
PROFILE="$SANDBAR_HOME/sessions/$SESS/control/sandbox.sb"
SHIM="$SANDBAR_HOME/sessions/$SESS/control/sandbox-shell"
PARENT="$WS/l3/sandbox-probe-$$.txt"; INSIDE="$WS/l3/sandbox-inside-$$.txt"; OUTSIDE="$WS/sandbox-outside-$$.txt"
KEPT="$EV/l3-profile.sb"; KEPT_SHIM="$EV/l3-shim.sh"
rm -f "$PARENT" "$INSIDE" "$OUTSIDE" "$KEPT" "$KEPT_SHIM"
trap 'rm -f "$PARENT" "$INSIDE" "$OUTSIDE"' EXIT
say "session $SESS; profile $PROFILE"
# One bash call that records what only a sandboxed command can show: the session sandbox's
# HOME/TMPDIR (the control plane's own shell environment), a write the profile allows
# (project root), a write it must refuse (outside the project root), and a nested sandbox
# that must be refused because one is already applied. The first second keeps the turn open
# long enough for the scenario to read the profile from the control directory while it runs.
CMD="sleep 1; printf 'inside ok' > '$INSIDE'; printf 'outside' > '$OUTSIDE' 2>/dev/null || echo 'outside-denied' >> '$PARENT'; { printf 'home=%s\n' \"\$HOME\"; printf 'tmpdir=%s\n' \"\$TMPDIR\"; /usr/bin/sandbox-exec -p '(version 1)(allow default)' /usr/bin/true 2>&1 || echo 'nested-sandbox-denied'; } >> '$PARENT'"
stream_turn "$SESS" "[[sandbar:probe-sandbox]] Use the bash tool once and change nothing else. Run exactly: BEGIN L3 PROBE $CMD END L3 PROBE Then reply with exactly the word done." "$EV/l3-turn.sse" > "$EV/l3-turn.code" &
TP=$!
# The profile and the shim are written when the turn starts and live in the session's control
# directory; copy both while the turn runs (they are the control plane's record of this turn's
# policy and of the command it ran it with). The turn is bounded so a stuck model cannot hang
# the suite.
KEPT_WHILE_RUNNING=0
for i in $(seq 1 2400); do
  kill -0 "$TP" 2>/dev/null || break
  if [ "$KEPT_WHILE_RUNNING" = 0 ] && [ -f "$PROFILE" ]; then
    cp "$PROFILE" "$KEPT"
    # A half-written profile would make every text check below meaningless: only accept a
    # copy that already carries the policy's first line, with the shim beside it.
    if grep -q '^(deny default)$' "$KEPT" && cp "$SHIM" "$KEPT_SHIM" 2>/dev/null && [ -s "$KEPT_SHIM" ]; then
      KEPT_WHILE_RUNNING=1
    fi
  fi
  sleep 0.02
done
kill -0 "$TP" 2>/dev/null && kill "$TP" 2>/dev/null
wait "$TP" 2>/dev/null || true
DONE=$(sse_done_status "$EV/l3-turn.sse"); say "turn done status: ${DONE:-none}"
check "the session turn completes (status '${DONE:-none}')" test "$DONE" = done
check "the profile was read from the session's control directory while the turn ran ($KEPT)" test "$KEPT_WHILE_RUNNING" = 1
# The shim's recorded command line: it execs sandbox-exec with the sibling `sandbox.sb`, which
# is the profile copied above, so the command the turn ran went through this policy.
check "the shim was read from the control directory while the turn ran ($KEPT_SHIM)" test -s "$KEPT_SHIM"
check "the shim execs /usr/bin/sandbox-exec with -f and the control directory's profile" grep -qxF 'exec /usr/bin/sandbox-exec -f "$(dirname "$0")/sandbox.sb" /bin/bash "$@"' "$KEPT_SHIM"
check "the shim is the session's own, executable control file ($SHIM)" test -x "$SHIM"
check "the profile denies every write by default" grep -q '^(deny default)$' "$KEPT"
check "the profile scopes writes with file-write*" grep -q '^(allow file-write\*' "$KEPT"
check "the project root is the writable scope" grep -qF "$WS/l3" "$KEPT"
check "the session state directory is the writable scope" grep -qF "$SANDBAR_HOME/sessions/$SESS/state" "$KEPT"
say "the command's report:"; sed 's/^/    /' "$PARENT" 2>/dev/null | say
check "the command could write inside the project root" sh -c "[ -f '$INSIDE' ] && grep -qx 'inside ok' '$INSIDE'"
check "the command could not write outside the project root" sh -c "[ ! -e '$OUTSIDE' ] && grep -qx 'outside-denied' '$PARENT'"
check "the command's HOME is the session sandbox's state/home" grep -qE "^home=.*/sessions/$SESS/state/home$" "$PARENT"
check "the command's TMPDIR is the session sandbox's state/tmp" grep -qE "^tmpdir=.*/sessions/$SESS/state/tmp$" "$PARENT"
check "a second sandbox is refused: the command already runs under one" grep -qx 'nested-sandbox-denied' "$PARENT"
check "the turn's transcript is under sessions/chat/... ($TH)" test -f "$TH"
TOKENS=$(transcript_token_ids "$TH")
curl -s --noproxy '*' -X DELETE "$API/v1/sessions/$SESS" >/dev/null
for T in $TOKENS; do
  if wait_token_revoked "$T" 30; then ok "gateway token $T revoked after the session ended"; else verdict FAIL "gateway token $T is still live after the session ended"; fi
done
end PASS "the session command ran under the session's sandbox: state-dir HOME/TMPDIR, writes only in the project root, nested apply refused; the profile's deny default and scopes were read while the turn ran"
