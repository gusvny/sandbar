#!/bin/sh
# sandbar's declared verification (`control-tests` in sandbar.project): the tests of the
# repository's Cargo workspace, from the repository root. The members are the control plane
# (`control`), the agent runtime it calls in process (`agent`) and the platform-independent
# front-end logic (`ui/core`); the front-end's own crate (`ui`) is a separate workspace and
# depends on GPUI, which cannot build on Linux, so its logic lives in `ui/core` and is tested
# here instead. Exit status is cargo's: non-zero when a test fails or a crate does not build.
#
# It runs wherever the project's gate runs: on a developer's machine and in the sandbar
# runner container (rust image, user `runner`, no cargo registry and no build cache). There
# the crates come from crates.io through the proxy the environment names; cargo reads
# HTTPS_PROXY / HTTP_PROXY itself, so nothing is set here.
#
# One tree is compiled once. A release profile that is already built — the release cut's
# persistent cache hands it over in CARGO_TARGET_DIR / SANDBAR_UI_TARGET_DIR, or a `cargo
# build --release` left one in this worktree — is the profile the tests are built in too, so
# the release build's dependencies are reused instead of compiled a second time in debug.
# With no release profile anywhere (the runner container, a fresh worktree) the gate builds
# and tests debug exactly as it always has.
set -eu
cd "$(dirname "$0")"
if [ "${1:-}" = --layout ]; then
    sh ./verify-layout.sh
    exit $?
fi
find_toolchain() {
    if command -v cargo >/dev/null 2>&1; then
        return 0
    fi
    cargo_home=${CARGO_HOME:-${HOME:+$HOME/.cargo}}
    for dir in "${cargo_home:+$cargo_home/bin}" /opt/homebrew/bin /usr/local/bin; do
        [ -n "$dir" ] || continue
        if [ -x "$dir/cargo" ]; then
            PATH="${PATH:+$PATH:}$dir"
            export PATH
            printf '%s\n' "verify: cargo is not on the PATH; this run takes $dir/cargo (the first of $cargo_home/bin, /opt/homebrew/bin and /usr/local/bin that has one)"
            return 0
        fi
    done
    printf '%s\n' "verify: cargo is neither on the PATH nor in ${cargo_home:-\$HOME/.cargo}/bin, /opt/homebrew/bin and /usr/local/bin; the gate cannot build here" >&2
    return 1
}
find_toolchain || true
open_files=$(ulimit -n 2>/dev/null || printf '%s\n' unlimited)
case "$open_files" in
    ''|*[!0-9]*) ;;
    *)
        for wanted in 4096 2048 1024; do
            if [ "$wanted" -le "$open_files" ]; then
                break
            fi
            if ulimit -S -n "$wanted" 2>/dev/null; then
                printf '%s\n' "verify: this run may open $wanted files at once; it started with $open_files, and the workspace's test binaries run their tests side by side, each test with its own store, gateway and git worktree, which can take more than that"
                break
            fi
        done
        ;;
esac
if [ "$(uname -s 2>/dev/null)" = "Darwin" ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null)" = 1 ]; then
    printf '%s\n' "verify: this run's shell runs under Rosetta, so every linker cargo starts in it runs translated too; the app or shell that started this run is set to open using Rosetta, and the linker crashes this gate has seen on the Mac were translated linkers"
fi
# `target/` lands in the worktree; it is git-ignored, so the landing's clean-tree check holds.
CARGO_TERM_COLOR=never
export CARGO_TERM_COLOR
root_target=${CARGO_TARGET_DIR:-$PWD/target}
# The front-end is a workspace of its own: its target directory is named separately, so the
# two workspaces never share one (the cut's cache passes both).
ui_target=${SANDBAR_UI_TARGET_DIR:-$PWD/ui/target}
linker_said='clang: error: linker command failed due to signal'
collector_said='collect2: error: ld terminated with signal'
linker_log=$root_target/.verify-linker.$$.log
linker_status=$root_target/.verify-linker.$$.status
housekeeping=$PWD/target/.verify-housekeeping
housekeeping_runs=$housekeeping/runs
housekeeping_clean=$housekeeping/clean
housekeeping_mine=
cleaned=
housekeeping_start() {
    if ! mkdir -p "$housekeeping_runs" 2>/dev/null; then
        return 0
    fi
    mine=$(mktemp -d "$housekeeping_runs/run.XXXXXXXX" 2>/dev/null) || mine=
    if [ -z "$mine" ]; then
        return 0
    fi
    housekeeping_mine=$mine
    waited=0
    while [ -d "$housekeeping_clean" ]; do
        if [ "$waited" -ge 600 ]; then
            rm -rf "$housekeeping_clean" 2>/dev/null || true
            break
        fi
        sleep 0.1
        waited=$((waited + 1))
    done
    return 0
}
housekeeping_finish() {
    if [ -z "$housekeeping_mine" ]; then
        return 0
    fi
    rm -rf "$housekeeping_mine" 2>/dev/null || true
    housekeeping_mine=
    attempts=0
    steals=0
    while ! mkdir "$housekeeping_clean" 2>/dev/null; do
        attempts=$((attempts + 1))
        if [ "$attempts" -ge 600 ]; then
            if [ "$steals" -ge 2 ]; then
                return 0
            fi
            steals=$((steals + 1))
            attempts=0
            rm -rf "$housekeeping_clean" 2>/dev/null || true
        fi
        sleep 0.1
    done
    last=1
    for entry in "$housekeeping_runs"/*; do
        if [ -e "$entry" ]; then
            last=
            break
        fi
    done
    if [ -n "$last" ]; then
        for t in "$root_target" "$ui_target"; do
            case "$t" in
                "$PWD"/*) ;;
                *) continue ;;
            esac
            if [ ! -d "$t/debug" ]; then
                continue
            fi
            printf '%s\n' "verify: removing $t/debug (the build output the receipt does not need)"
            trash=$(mktemp -d "$PWD/target/.verify-trash.XXXXXXXX" 2>/dev/null) || trash=
            if [ -z "$trash" ] || ! mv "$t/debug" "$trash/debug" 2>/dev/null; then
                rm -rf "$t/debug" 2>/dev/null || true
            fi
        done
    fi
    rmdir "$housekeeping_clean" 2>/dev/null || rm -rf "$housekeeping_clean" 2>/dev/null || true
    for leftover in "$PWD"/target/.verify-trash.*; do
        if [ -d "$leftover" ]; then
            rm -rf "$leftover" 2>/dev/null || true
        fi
    done
    return 0
}
cleanup_debug() {
    status=$?
    if [ -z "$cleaned" ]; then
        cleaned=1
        rm -f "$linker_log" "$linker_status" 2>/dev/null || true
        housekeeping_finish || true
    fi
    return "$status"
}
trap cleanup_debug EXIT
trap 'exit 130' INT TERM HUP
housekeeping_start
socket_listens() {
    if command -v perl >/dev/null 2>&1; then
        socket_said=$(perl -MIO::Socket::UNIX -e 'my $s = IO::Socket::UNIX->new(Type => SOCK_STREAM, Peer => shift); print $s ? "yes" : "no"' "$1" 2>/dev/null) || true
        case "$socket_said" in
            yes) return 0 ;;
            no) return 1 ;;
        esac
    fi
    if command -v python3 >/dev/null 2>&1; then
        socket_said=$(python3 -c 'import socket,sys; s = socket.socket(socket.AF_UNIX); print("yes" if s.connect_ex(sys.argv[1]) == 0 else "no")' "$1" 2>/dev/null) || true
        case "$socket_said" in
            yes) return 0 ;;
            no) return 1 ;;
        esac
    fi
    return 2
}
sccache_status=
sccache_within() {
    TMPDIR=$sccache_tmp SCCACHE_DIR=$cache_root SCCACHE_CACHE_SIZE=30G SCCACHE_IDLE_TIMEOUT=900 SCCACHE_SERVER_UDS=$sccache_socket "$wrapper" "$1" >/dev/null 2>&1 &
    sccache_probe_pid=$!
    sccache_probe_waited=0
    while [ "$sccache_probe_waited" -lt 50 ]; do
        if ! kill -0 "$sccache_probe_pid" 2>/dev/null; then
            sccache_status=1
            wait "$sccache_probe_pid" && sccache_status=0
            return 0
        fi
        sleep 0.1
        sccache_probe_waited=$((sccache_probe_waited + 1))
    done
    kill -9 "$sccache_probe_pid" 2>/dev/null || true
    if ! kill -0 "$sccache_probe_pid" 2>/dev/null; then
        wait "$sccache_probe_pid" 2>/dev/null || true
    fi
    sccache_status=2
    return 0
}
cache_root=
case "${SANDBAR_SCCACHE_DIR:-}" in
    ?*) cache_root=$SANDBAR_SCCACHE_DIR ;;
esac
if [ -z "$cache_root" ]; then
    case "${SCCACHE_DIR:-}" in
        ?*) cache_root=$SCCACHE_DIR ;;
    esac
fi
if [ -z "$cache_root" ] && [ -n "${SANDBAR_HOME:-}" ]; then
    cache_root=$SANDBAR_HOME/cache/sccache
fi
if [ -z "$cache_root" ]; then
    probe=$PWD
    while [ -n "$probe" ] && [ "$probe" != "/" ]; do
        if [ -d "$probe/.sandbar" ]; then
            cache_root=$probe/.sandbar/cache/sccache
            break
        fi
        probe=$(dirname "$probe")
    done
fi
use_wrapper=
if [ -n "${CARGO_TARGET_DIR:-}" ] || [ -n "${SANDBAR_UI_TARGET_DIR:-}" ]; then
    printf '%s\n' "verify: a shared target directory is named; the release cache builds as before, with plain rustc"
elif [ -n "${SANDBAR_NO_BUILD_CACHE:-}" ]; then
    printf '%s\n' "verify: the verifier found no usable sccache server; the cache was skipped and the build uses plain rustc ($cache_root)"
elif [ -n "${SANDBAR_SCCACHE_ATTACHED:-}" ]; then
    wrapper=${SANDBAR_SCCACHE:-${RUSTC_WRAPPER:-}}
    sccache_socket=${SCCACHE_SERVER_UDS:-$cache_root/server.sock}
    sccache_tmp=$cache_root/tmp
    if [ -z "$wrapper" ] || [ ! -x "$wrapper" ]; then
        printf '%s\n' "verify: the verifier handed over no sccache to attach to; the cache was skipped and the build uses plain rustc ($cache_root)"
    elif [ ! -S "$sccache_socket" ]; then
        printf '%s\n' "verify: the control plane's sccache daemon is not on $sccache_socket; the cache was skipped and the build uses plain rustc"
    else
        sccache_reason="attached to the daemon the control plane owns; this run starts none"
        use_wrapper=1
    fi
elif [ -z "$cache_root" ]; then
    printf '%s\n' "verify: no data directory for a shared sccache; building with plain rustc"
else
    wrapper=${SANDBAR_SCCACHE:-${RUSTC_WRAPPER:-}}
    if [ -z "$wrapper" ]; then
        wrapper=$(command -v sccache 2>/dev/null || true)
    fi
    if [ -z "$wrapper" ] || [ ! -x "$wrapper" ]; then
        printf '%s\n' "verify: sccache is not on this host; building with plain rustc and no shared cache (the cache would be $cache_root)"
    else
        mkdir -p "$cache_root" 2>/dev/null || true
        sccache_socket=$cache_root/server.sock
        case "${SCCACHE_SERVER_UDS:-}" in
            ?*) sccache_socket=$SCCACHE_SERVER_UDS ;;
        esac
        sccache_tmp=$cache_root/tmp
        mkdir -p "$sccache_tmp" 2>/dev/null || true
        sccache_state=$cache_root/server.state
        sccache_reason=
        sccache_replaced=
        state_pinned=
        sccache_answers=
        sccache_unanswered=
        if [ -S "$sccache_socket" ]; then
            socket_code=0
            socket_listens "$sccache_socket" || socket_code=$?
            case "$socket_code" in
                0)
                    sccache_within --show-stats
                    if [ "$sccache_status" -eq 0 ]; then
                        sccache_answers=1
                    else
                        sccache_unanswered="a socket that takes the connection but did not answer --show-stats within 5 s"
                    fi
                    ;;
                2) sccache_unanswered="a socket this gate cannot probe, having no perl or python3 that connects for it" ;;
                *) sccache_unanswered="a socket that nothing answers on" ;;
            esac
        elif [ -e "$sccache_socket" ]; then
            sccache_unanswered="a file in the server socket's place that is not a socket"
        fi
        if [ -n "$sccache_answers" ] && [ -f "$sccache_state" ]; then
            state_socket=$(sed -n 's/^socket=//p' "$sccache_state" | head -n 1)
            state_inode=$(sed -n 's/^inode=//p' "$sccache_state" | head -n 1)
            state_home=$(sed -n 's/^home=//p' "$sccache_state" | head -n 1)
            state_pinned=$(sed -n 's/^pinned=//p' "$sccache_state" | head -n 1)
            live_inode=$(ls -di "$sccache_socket" 2>/dev/null | awk '{print $1}')
            if [ -n "$state_inode" ] && [ "$state_inode" = "$live_inode" ] && [ "$state_socket" = "$sccache_socket" ] && [ "$state_home" = "${HOME:-unset}" ] && [ "$state_pinned" = "$sccache_tmp" ]; then
                sccache_reason="reused the server this cache started"
                use_wrapper=1
            fi
        fi
        if [ -z "$use_wrapper" ] && [ -n "$sccache_answers" ]; then
            if [ -n "$state_pinned" ] && [ ! -d "$state_pinned" ]; then
                sccache_answers=
                sccache_replaced="replaced a server whose temporary directory $state_pinned is gone"
            else
                sccache_reason="kept the answering server on $sccache_socket (its record did not attest it to this run; a server that answers is never stopped under the builds attached to it)"
                use_wrapper=1
            fi
        fi
        if [ -z "$use_wrapper" ]; then
            if [ -e "$sccache_socket" ]; then
                sccache_within --stop-server
                if ! rm -f "$sccache_socket" 2>/dev/null; then
                    printf '%s\n' "verify: the socket $sccache_socket of a server this cache did not start cannot be removed from where this gate runs; the cache was skipped and the build uses plain rustc ($cache_root)"
                    wrapper=
                else
                    sccache_replaced=${sccache_replaced:-"replaced $sccache_unanswered"}
                fi
            fi
            if [ -n "$wrapper" ]; then
                TMPDIR=$sccache_tmp SCCACHE_DIR=$cache_root SCCACHE_CACHE_SIZE=30G SCCACHE_IDLE_TIMEOUT=900 SCCACHE_SERVER_UDS=$sccache_socket "$wrapper" --start-server >/dev/null 2>&1 &
                sccache_pid=$!
                sccache_waited=0
                sccache_ok=
                while [ "$sccache_waited" -lt 50 ]; do
                    if ! kill -0 "$sccache_pid" 2>/dev/null; then
                        if wait "$sccache_pid"; then
                            sccache_ok=1
                        fi
                        break
                    fi
                    sleep 0.1
                    sccache_waited=$((sccache_waited + 1))
                done
                if [ -z "$sccache_ok" ]; then
                    kill "$sccache_pid" 2>/dev/null || true
                    wait "$sccache_pid" 2>/dev/null || true
                    if [ -e "$sccache_socket" ]; then
                        sccache_ok=1
                    fi
                fi
            fi
            if [ -z "${sccache_ok:-}" ]; then
                printf '%s\n' "verify: no sccache server was started for $sccache_socket; the cache was skipped and the build uses plain rustc ($cache_root)"
            else
                state_staging=$sccache_state.$$
                if {
                    printf 'socket=%s\n' "$sccache_socket"
                    printf 'inode=%s\n' "$(ls -di "$sccache_socket" 2>/dev/null | awk '{print $1}')"
                    printf 'tmpdir=%s\n' "${TMPDIR:-unset}"
                    printf 'home=%s\n' "${HOME:-unset}"
                    printf 'pinned=%s\n' "$sccache_tmp"
                } > "$state_staging" 2>/dev/null; then
                    mv "$state_staging" "$sccache_state" 2>/dev/null || rm -f "$state_staging"
                fi
                sccache_reason=${sccache_replaced:-started a fresh server}
                use_wrapper=1
            fi
        fi
    fi
fi
if [ -n "$use_wrapper" ]; then
    RUSTC_WRAPPER=$wrapper
    SCCACHE_DIR=$cache_root
    SCCACHE_CACHE_SIZE=30G
    SCCACHE_IDLE_TIMEOUT=900
    SCCACHE_SERVER_UDS=$sccache_socket
    SCCACHE_IGNORE_SERVER_IO_ERROR=1
    CARGO_INCREMENTAL=0
    basedir=${SANDBAR_SCCACHE_BASEDIR:-${SCCACHE_BASEDIRS:-$root_target:$ui_target}}
    export RUSTC_WRAPPER SCCACHE_DIR SCCACHE_CACHE_SIZE SCCACHE_IDLE_TIMEOUT SCCACHE_SERVER_UDS SCCACHE_IGNORE_SERVER_IO_ERROR CARGO_INCREMENTAL
    if [ -n "$basedir" ]; then
        SCCACHE_BASEDIRS=$basedir
        export SCCACHE_BASEDIRS
        printf '%s\n' "verify: sccache $wrapper, cache $cache_root, server $sccache_socket ($sccache_reason), daemon TMPDIR $sccache_tmp, base $basedir (30G cap, 900 s idle, CARGO_INCREMENTAL=0)"
    else
        printf '%s\n' "verify: sccache $wrapper, cache $cache_root, server $sccache_socket ($sccache_reason), daemon TMPDIR $sccache_tmp (30G cap, 900 s idle, CARGO_INCREMENTAL=0)"
    fi
fi
profile=
if [ -x "$root_target/release/sandbar" ]; then
    profile=--release
    printf '%s\n' "verify: a release profile is built in $root_target; the workspace tests run in release (cargo test --release)"
fi
per_job_kib=$((4 * 1024 * 1024))
budget_kib=$(awk '/^MemTotal:/ {print $2}' /proc/meminfo 2>/dev/null || true)
case "$budget_kib" in
    ''|*[!0-9]*)
        bytes=$(sysctl -n hw.memsize 2>/dev/null || true)
        case "$bytes" in ''|*[!0-9]*) budget_kib= ;; *) budget_kib=$((bytes / 1024)) ;; esac
        ;;
esac
lesser_kib() {
    case "${1:-}" in ''|*[!0-9]*) return 0 ;; esac
    if [ -z "$budget_kib" ] || [ "$1" -lt "$budget_kib" ]; then budget_kib=$1; fi
    return 0
}
lesser_kib "$(awk '/^MemAvailable:/ {print $2}' /proc/meminfo 2>/dev/null || true)"
for limit in $(cat /sys/fs/cgroup/memory.max /sys/fs/cgroup/memory/memory.limit_in_bytes 2>/dev/null || true); do
    case "$limit" in
        ''|*[!0-9]*|?????????????????*) ;;
        *) lesser_kib $((limit / 1024)) ;;
    esac
done
cpus=$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 0)
case "$cpus" in ''|*[!0-9]*) cpus=0 ;; esac
jobs=
case "$budget_kib" in ''|*[!0-9]*) ;; *) jobs=$((budget_kib / per_job_kib)) ;; esac
if [ -n "$jobs" ]; then
    [ "$jobs" -ge 1 ] || jobs=1
    if [ "$cpus" -ge 1 ] && [ "$jobs" -gt "$cpus" ]; then jobs=$cpus; fi
    printf '%s\n' "verify: cargo runs at most $jobs job(s) at once: one per 4 GiB of the memory this run may use (the least of what the machine has, what is free now and the container's limit), never more than the CPUs, because each link of the test binaries takes about 2 GiB and the OOM killer must not lose one"
    CARGO_BUILD_JOBS=$jobs
    export CARGO_BUILD_JOBS
fi
process_table_wait_test=cli::lifecycle::wait_tests::up_waits_for_a_process_of_this_data_directory_to_leave_its_port_and_refuses_a_stranger_at_once
process_table_tests="
cli::procs::tests::the_sweep_stops_a_process_with_a_home_under_the_task_and_leaves_another_alone
cli::procs::tests::the_sweep_stops_an_orphaned_yes_child_of_a_scratch_script
cli::procs::tests::the_sweep_stops_a_process_whose_command_line_names_the_worktree
cli::procs::tests::the_sweep_stops_a_child_through_its_parent_chain
cli::procs::tests::the_sweep_leaves_a_process_under_the_release_home_alone
cli::procs::tests::the_reconcile_sweep_spares_a_running_task_and_stops_a_closed_one
cli::procs::tests::the_status_line_names_a_leftover_under_a_task_directory
activities::close_tests::a_close_stops_a_scratch_process_under_the_task_directory_and_records_it
$process_table_wait_test
"
host_gate_tests="
host_gate::tests::a_green_command_writes_its_output_and_a_write_outside_the_roots_is_denied
host_gate::tests::a_command_that_outlives_its_budget_is_killed_with_its_process_group
host_gate::tests::the_sandbox_shell_runs_the_structural_search_tool_from_the_path_it_inherits
"
process_table_count=0
for t in $process_table_tests; do
    process_table_count=$((process_table_count + 1))
done
host_gate_count=0
for t in $host_gate_tests; do
    host_gate_count=$((host_gate_count + 1))
done
host_gate_list=$(echo $host_gate_tests)
linker_ended_by_a_signal() {
    grep -q -F -e "$linker_said" -e "$collector_said" "$1" 2>/dev/null
}
cargo_once() {
    rm -f "$linker_status" 2>/dev/null || true
    { ( set +e; "$@"; printf '%s\n' "$?" > "$linker_status" ) 2>&1 1>&3 3>&- | tee "$linker_log" 1>&2; } 3>&1 || true
    linker_code=$(cat "$linker_status" 2>/dev/null) || true
    case "$linker_code" in ''|*[!0-9]*) linker_code=1 ;; esac
}
cargo_run() {
    mkdir -p "$root_target" 2>/dev/null || true
    if ! command -v tee >/dev/null 2>&1 || ! : 2>/dev/null > "$linker_log"; then
        "$@"
        return $?
    fi
    cargo_once "$@"
    if [ "$linker_code" -eq 0 ] || ! linker_ended_by_a_signal "$linker_log"; then
        rm -f "$linker_log" "$linker_status" 2>/dev/null || true
        return "$linker_code"
    fi
    printf '%s\n' "verify: the linker ended by a signal on the first run of this cargo command, which is the host's doing and not the code's; the same command runs once more" "    $*"
    grep -E '(clang|collect2): error:' "$linker_log" | sed 's/^[[:space:]]*/    /' | sort -u || true
    cargo_once "$@"
    if [ "$linker_code" -ne 0 ] && linker_ended_by_a_signal "$linker_log"; then
        printf '%s\n' "verify: the linker ended by a signal on the second run too; the red stands"
    fi
    rm -f "$linker_log" "$linker_status" 2>/dev/null || true
    return "$linker_code"
}
process_table_only=
if [ "${1:-}" = --process-table ]; then
    process_table_only=1
    shift
fi
host_gate_only=
if [ "${1:-}" = --host-gate ]; then
    host_gate_only=1
    shift
fi
process_table_here=
if command -v ps >/dev/null 2>&1 && ps -o pid= -p $$ >/dev/null 2>&1; then
    process_table_here=1
fi
host_gate_here=
host_os=$(uname -s 2>/dev/null || printf '%s' unknown)
host_gate_absent="the host-gate tests are compiled on the Mac only and run their commands under /usr/bin/sandbox-exec (this host is $host_os)"
if [ "$host_os" = "Darwin" ]; then
    if [ -f /usr/bin/sandbox-exec ] && /usr/bin/sandbox-exec -p '(version 1)(allow default)' /usr/bin/true >/dev/null 2>&1; then
        host_gate_here=1
    else
        host_gate_absent="this host has no working /usr/bin/sandbox-exec, and the host-gate tests run their commands under it"
    fi
fi
process_table_absent="this host has no working ps, and the process-table tests read the process table with it ($process_table_count tests)"
if [ -n "$process_table_only" ]; then
    if [ -z "$process_table_here" ]; then
        printf '%s\n' "process-table: not run: $process_table_absent"
        exit 1
    fi
    if [ "${1:-}" = -- ]; then
        shift
    fi
    log=${SANDBAR_SUITE_LOG:-${TMPDIR:-/tmp}/sandbar-verify-process-table.$$.log}
    status=0
    cargo_run cargo test --locked -p sandbar-ctl --lib $profile -- --exact $process_table_tests --nocapture "$@" > "$log" 2>&1 || status=$?
    cat "$log"
    ran=$(grep -c '\.\.\. ok$' "$log" || true)
    if [ -z "${SANDBAR_SUITE_LOG:-}" ]; then
        rm -f "$log"
    fi
    if [ "$status" -eq 0 ] && [ "$ran" -ne "$process_table_count" ]; then
        printf '%s\n' "process-table: $ran of $process_table_count listed tests ran; a name in this script's list matches no test" >&2
        exit 1
    fi
    printf '%s\n' "process-table: $ran of $process_table_count listed tests ran with ps"
    exit "$status"
fi
if [ -n "$host_gate_only" ]; then
    if [ -z "$host_gate_here" ]; then
        printf '%s\n' "host-gate: not run: $host_gate_absent ($host_gate_count tests)"
        exit 1
    fi
    if [ "${1:-}" = -- ]; then
        shift
    fi
    log=${SANDBAR_SUITE_LOG:-${TMPDIR:-/tmp}/sandbar-verify-host-gate.$$.log}
    status=0
    cargo_run cargo test --locked -p sandbar-ctl --lib $profile -- --exact $host_gate_tests "$@" > "$log" 2>&1 || status=$?
    cat "$log"
    ran=$(grep -c '\.\.\. ok$' "$log" || true)
    if [ -z "${SANDBAR_SUITE_LOG:-}" ]; then
        rm -f "$log"
    fi
    if [ "$status" -eq 0 ] && [ "$ran" -ne "$host_gate_count" ]; then
        printf '%s\n' "host-gate: $ran of $host_gate_count listed tests ran; a name in this script's list matches no test" >&2
        exit 1
    fi
    printf '%s\n' "host-gate: $ran of $host_gate_count listed tests ran under sandbox-exec"
    exit "$status"
fi
skips=
if [ -z "$process_table_here" ]; then
    for t in $process_table_tests; do
        skips="$skips --skip $t"
    done
    printf '%s\n' "process-table: not run: $process_table_absent; the host-side process-table item runs them on the Mac (./verify.sh --process-table)"
fi
if [ -z "$host_gate_here" ]; then
    for t in $host_gate_tests; do
        skips="$skips --skip $t"
    done
    printf '%s\n' "host-gate: not run: $host_gate_absent ($host_gate_count tests: $host_gate_list); the host-side mac-sandbox item runs them on the Mac (./verify.sh --host-gate)"
fi
if [ -n "$skips" ]; then
    remaining=$#
    skips_placed=
    while [ "$remaining" -gt 0 ]; do
        if [ "$1" = -- ] && [ -z "$skips_placed" ]; then
            set -- "$@" "$1" $skips
            skips_placed=1
        else
            set -- "$@" "$1"
        fi
        shift
        remaining=$((remaining - 1))
    done
    if [ -z "$skips_placed" ]; then
        set -- "$@" -- $skips
    fi
fi
sh ./verify-layout.sh
cargo_run cargo test --workspace --locked $profile "$@"

if [ -n "$process_table_here" ] && ! command -v lsof >/dev/null 2>&1; then
    printf '%s\n' "process-table: unmeasured on this host: $process_table_wait_test: this host has no lsof to name who holds a port, so that test says so and measures nothing here; the host-side process-table item runs it where it can"
fi

# The front-end's real-event tests (ui/tests/real_events.rs) drive the application's own
# window through GPUI's test platform: a click, a wheel, a drag, a key, a resize, and the
# rendered frame read back as text with bounds. The platform is part of the `gpui` crate and
# builds only where GPUI builds, which is the Mac: the Linux runner image cannot build GPUI
# (runtime shaders and the X11/Wayland dependencies), so the container reports the tests as
# not run and a Mac runs them: a developer's gate here, `sandbar release cut --gate` (a tree
# landed without checks), and the cut's smoke when a release-mode build of them is cached.
# Nothing here needs a GPU or a display: the window is the test platform's own.
if [ "$(uname -s)" = "Darwin" ]; then
    ui_profile=
    if [ -x "$ui_target/release/sandbar-ui" ]; then
        ui_profile=--release
        printf '%s\n' "verify: a release front-end is built in $ui_target; the event tests run in release"
    fi
    ( cd ui && CARGO_TARGET_DIR=$ui_target cargo_run cargo test --locked --features ui-tests $ui_profile "$@" )
else
    printf '%s\n' "ui-events: not run: the GPUI test platform builds on the Mac only (this host is $(uname -s)); a Mac runs them in this script (a developer's gate, or a release cut with --gate)."
fi
