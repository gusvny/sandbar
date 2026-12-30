#!/bin/bash
# Fault-injection suite (skeleton 1 · 08-fault; M1 M2 W1 added by 10-fixes). Runs every scenario from a clean
# state and prints a table: scenario, PASS/FAIL/BLOCKED, seconds, one-line finding.
#
#   tests/fault/run_all.sh              # everything (~40 min; several scenarios wait ~60 s
#                                       # for the worker heartbeat timeout, reconciliation 30 s)
#   ONLY="A1 B1" tests/fault/run_all.sh # a subset (same clean setup and teardown)
#   ONLY="Q1 Q2 Q3 Q4 Q5 Q6 Q7 Q8 Q9" tests/fault/run_all.sh # the review/rework, blocked agent,
#                                       # no-secrets, multi-repo, attachment, session, knowledge
#                                       # and verification-timeout scenarios added by this task;
#   ONLY="L1 L2 L3 L4 L5" tests/fault/run_all.sh # the in-process control-plane scenarios:
#                                       # session write confinement, transcript lock after a
#                                       # kill, the applied Seatbelt profile, two planes on one
#                                       # gateway, and task round transcripts
#   tests/fault/run_all.sh              # the whole suite: the gate before the next release
#
# Clean state: its own scratch SANDBAR_HOME (tests/fault/.scratch/home), its own demo
# workspaces, `sandbar down` at the end, Kiri as found, scratch removed. The provider key is
# read once from ~/.dsh/.credentials.yaml through a 600 copy deleted right after `setup`;
# it is never printed, never an argument, never logged. Ports: the set PORTSET names (0, the
# default: 7234/8234 Temporal, 8790 API, 8793/8794 gateway, plus 8795 for the canned model);
# PORTSET=1 moves every port 100 up (7334/8334/8890/8893/8894; the canned model 8895), so
# the suite can run beside the host's own instance. Never 3099, 7233, 8233. The suite refuses
# to run when its own port set is held by another instance; it never talks to whatever
# answers on a port.
#
# The canned model (tests/fault/fixtures/fake_model.py) starts before `up`; every in-process
# agent, review and session round posts there because SANDBAR_FAKE_MODEL_URL is exported into
# the scratch serve. The scenarios choose an answer with a [[sandbar:<marker>]] in the spec or
# session message, so no scenario reaches a real model.
source "$(dirname "$0")/lib.sh"
mkdir -p "$EV"; : > "$RESULTS"
exec > >(tee "$EV/transcript.txt") 2>&1
ALL="A1 A2 A3 A4 A6 B1 B2 B3 C1 C2 C3 C4 D1 D2 D3 D4 D5 D6 E1 E2 E3 E4 E5 M1 M2 W1 S1 S3 P1 P2 P3 R1 Q1 Q2 Q3 Q4 Q5 Q6 Q7 Q8 Q9 L1 L2 L3 L4 L5"
SCENARIOS=${ONLY:-$ALL}
trap teardown EXIT
# One scratch directory per run; the scenario scripts source lib.sh in their own shell,
# so the run id travels in the environment rather than $$.
export SANDBAR_FAULT_RUN_ID=$$
STRANGERS=$(listeners)

teardown() {
  echo; echo "=== $(date +%T) teardown"
  "$S" down 2>&1 | tail -2
  stop_fake_model
  sleep 1
  L=$(listeners); P=$(ps eww -axo command= | grep -F "SANDBAR_HOME=$SANDBAR_HOME" | grep -cE "sandbar serve|sandbar-gateway serve|temporal server start-dev")
  echo "after down: listeners $L, our processes $P"
  CHAT=$(awk '/\/v1\/chat\/completions/{n++} END{print n+0}' "$SANDBAR_HOME/log/gateway.log" 2>/dev/null)
  [ -n "$CHAT" ] || CHAT=0
  echo "gateway chat completions: $CHAT (must be 0: every model step went to the canned server)"
  # secret scan: counts only. The key is read from the gateway configuration into a shell
  # variable and used for nothing but grep -F; it is never echoed.
  # The key goes into a 600 file under the scratch home and is used only with grep -f, so no
  # command line carries it; the file goes with the scratch directory.
  KF="$SCRATCH/.keyscan"; ( umask 077; sed -n 's/^api_key = "\(.*\)"$/\1/p' "$SANDBAR_HOME/secrets/model-gateway.toml" 2>/dev/null | head -n 1 > "$KF" )
  if [ -s "$KF" ]; then
    R1=$(cd "$REPO" && git grep -l -F -f "$KF" | wc -l | tr -d ' '); R2=$(git -C "$REPO/../sandbar-gateway" grep -l -F -f "$KF" 2>/dev/null | wc -l | tr -d ' ')
    S1=$(grep -rlF -f "$KF" "$SCRATCH" 2>/dev/null | grep -vc keyscan)
    E1L=$(ps eww -axo pid=,comm=,command= | grep -F -f "$KF" | awk '{print $1":"$2}' | tr '\n' ' '); E1=$(wc -w <<<"$E1L" | tr -d ' ')
  else R1=?; R2=?; S1=?; E1=?; E1L=""; fi
  rm -rf "$SCRATCH" "$SANDBAR_HOME/.tok.hdr"
  S2=$(grep -rlF -f "$KF" "$FAULT_DIR" 2>/dev/null | wc -l | tr -d ' ')
  PAT=$(grep -rlE "sk-[A-Za-z0-9]{16,}|sbt-[A-Za-z0-9]{8,}" "$EV" 2>/dev/null | wc -l | tr -d ' ')
  echo "secret scan: key in tracked files sandbar $R1, sandbar-gateway $R2; in the scratch home before removal $S1 file(s) (the gateway's own 600 configuration); under tests/fault after removal $S2; in any process command line or environment $E1 ($E1L); sk-/sbt- patterns in evidence $PAT"
  echo "scratch removed: $([ -e "$SCRATCH" ] && echo NO || echo yes); key present"
}

echo "=== $(date +%T) setup: binaries, clean state, scratch home"
[ -x "$S" ] || (cd "$REPO/control" && cargo build --release 2>&1 | tail -1)
echo "sandbar $("$S" --version); temporal $(temporal --version 2>/dev/null); listeners on our five ports at start: $STRANGERS"
"$S" down >/dev/null 2>&1; rm -rf "$SANDBAR_HOME" "$EV/c3-*" "$EV/c4-*" "$EV/e1-*" "$EV/s1-*" "$EV/s3-*" "$EV/p3-*"
mkdir -p "$SCRATCH" "$WS"
# The port set goes into the scratch data directory before anything starts, and the suite
# refuses to run when a listener it did not start holds one of those ports.
write_ports_file
guard_own_plane || exit 1
# The canned model's own tests first: a scenario that hangs on it would otherwise spend
# its whole timeout to report a transport error (S1 after the kill).
python3 -m unittest discover -s "$FAULT_DIR/fixtures" -p 'test_*.py' > "$SCRATCH/fake-model-test.log" 2>&1 \
  || { cat "$SCRATCH/fake-model-test.log"; echo "the canned model's own tests failed (fake_model.py); not running the suite" >&2; exit 1; }
tail -1 "$SCRATCH/fake-model-test.log" | sed 's/^/  fake model tests: /'
start_fake_model || { echo "cannot start the canned model; not running the suite" >&2; exit 1; }
( umask 077; sed -n 's/^[[:space:]]*DEEPSEEK_API_KEY:[[:space:]]*//p' "$HOME/.dsh/.credentials.yaml" | head -n 1 | tr -d '"'"'"' \r' > "$SCRATCH/key.copy" )
"$S" setup --key-file "$SCRATCH/key.copy" | grep -E "key file|gateway" | sed 's/^/  /'; rm -f "$SCRATCH/key.copy"
"$S" up | sed 's/^/  /'; refresh_plane_urls; "$S" status | tail -1 | sed 's/^/  /'
mkws demo; echo "demo project registered: $("$S" project show demo | head -1 | cut -c1-80)"

for sc in $SCENARIOS; do
  f=$(ls "$FAULT_DIR"/$(echo "$sc" | tr 'A-Z' 'a-z')-*.sh 2>/dev/null | head -1)
  if [ -z "$f" ]; then printf 'RESULT\t%s\tBLOCKED\t0\tno script\n' "$sc" >> "$RESULTS"; continue; fi
  ( "$f" ) || { grep -q "^RESULT	$sc	" "$RESULTS" || printf 'RESULT\t%s\tFAIL\t0\tscript exited early (%s)\n' "$sc" "$?" >> "$RESULTS"; }
done

echo; echo "=== results ($(date +%T))"
printf '%-4s %-8s %6s  %s\n' id result secs finding
while IFS=$'\t' read -r _ id st secs finding; do printf '%-4s %-8s %6s  %s\n' "$id" "$st" "$secs" "$finding"; done < "$RESULTS"
echo "PASS=$(grep -c '	PASS	' "$RESULTS") FAIL=$(grep -c '	FAIL	' "$RESULTS") BLOCKED=$(grep -c '	BLOCKED	' "$RESULTS")"
grep -q '	FAIL	' "$RESULTS" && exit 1
exit 0
