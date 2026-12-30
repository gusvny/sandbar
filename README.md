# sandbar

The sandbar engine: a control plane that runs tasks against repositories, a native
front-end for it, and the fault suite that tries to break all of it.

## Build

```
cargo build --release                   # the control plane and the CLI (`sandbar`), from the workspace root
cd ui && cargo build --release          # the front-end (macOS; its logic lives in ui/core)
```

The repository is a Cargo workspace: `control` (the control plane and CLI), `agent` (the
in-process agent runtime: the developer and reviewer rounds, session turns, the sandbox and
the transcripts) and `ui/core` (the front-end's logic). `ui` is a workspace of its own
because GPUI cannot build where the workspace's tests run.

## Test

```
./verify.sh                             # the whole workspace's tests
./verify.sh --process-table             # only the tests that read the process table with `ps`
./verify.sh --host-gate                 # only the host gate's own tests, which drive `sandbox-exec` (the Mac)
tests/fault/run_all.sh                  # the fault suite (~40 min; needs the default ports)
PORTSET=n tests/fault/run_all.sh        # another instance holds the default ports: every port moves 100xn up
```

`verify.sh` is the gate (the same by hand and where the control plane runs it, on the host); the fault suite is run by hand before a release.

The gate lets cargo run at most one job per 4 GiB of the memory the run may use — the least of
what the machine has, what is free when the gate starts and the container's limit — and never more
than the CPUs: each link of its test binaries takes about 2 GiB, and a runner that shares its
machine with other work must not lose a linker to the OOM killer.

The gate finds the toolchain itself when `cargo` is not on the PATH, as under a control plane the
Dock started, whose PATH is the system's: it takes the first of the cargo home's `bin` (`$CARGO_HOME`,
else `$HOME/.cargo`), `/opt/homebrew/bin` and `/usr/local/bin` that has one, and says which it took.
A cargo on the PATH keeps its place. The control plane does the same for every verification it
starts on the host — a built-in suite's shell, the sandbox a project's own command runs in, the
toolchain a receipt names — so an item that calls `cargo` itself runs from a Dock start too; the
gate's own lookup stays for a person who runs `verify.sh` by hand.

The sandbox a project's own command runs in may read the cargo home and write only the worktree
and the run's state directory, so a crate the host's cargo registry cache does not hold cannot be
downloaded inside it (261221-AOq6 went red for seven). Before the command starts, the control plane
therefore runs `cargo fetch --locked` on the host, outside the sandbox, in the worktree and in every
directory up to four below it that holds its own `Cargo.lock` and that cargo takes for a workspace
root (`cargo metadata` decides; a package stranded under a workspace that does not list it is left
alone, and a directory the probe cannot answer about in time is fetched anyway and named on the
receipt under `undecided`), with the environment the command gets and within five minutes of the
item's budget; its log
is kept beside the command's (`verify_<item>.fetch.log`) and its outcome is on the receipt under
`fetch`. A run that still cannot
get a crate is red naming the crate (`<missing crate name vX.Y.Z>`) instead of `<unparsed>`, and its
note says what the fetch did.

The gate raises how many files its run may open at once when it starts with fewer than 4096: macOS
starts a process the Dock launched with 256, and the workspace's test binaries run their tests side
by side, each with its own store, fake gateway and git worktree, which opens more than that (the
`agent` integration suites failed `git` and the transcript writer with `Too many open files`). It
raises the soft limit to the first of 4096, 2048 and 1024 that is above where it started and that
the hard limit allows, never lowers a limit, and says so in its output when it raises one.

The gate runs a cargo command once more when the linker it started ended by a signal (`clang: error:
linker command failed due to signal`; `collect2: error: ld terminated with signal` on a GNU toolchain):
a linker that died measured nothing about the code. On the Mac Apple's `ld` crashed that way three
times in a week while the gate's builds ran (each time on one of libdispatch's worker threads), and
each time it was running under Rosetta: a Sandbar.app that Finder is told to open using Rosetta makes
every process the control plane starts take the x86_64 slice, the gate's shell and the `cc` and `ld`
it runs included. The second run decides: a cargo that fails again stays red, and a failing test is
never run again. The gate says in its output that the first run lost its linker and quotes the lines
the driver printed about it, and a shell that finds itself under Rosetta says so before any cargo
runs, since that is where a translated linker comes from.

Three kinds of test cannot run everywhere the gate runs, and each says so instead of passing quietly. The front-end's event tests build only on the Mac. The process-table tests need a working `ps`: where there is none the gate does not run them and prints `process-table: not run`, and `./verify.sh --process-table` runs exactly those tests (and fails if a listed test no longer exists). The host gate's own tests are compiled on the Mac only and run their commands under `/usr/bin/sandbox-exec`: where that cannot run them the gate does not run them and prints `host-gate: not run` naming each one, and `./verify.sh --host-gate` runs exactly those tests (and fails when the host cannot run them or a listed test no longer exists). All three still gate a landing, each under its own item, named for the suite it runs: the project's `ui-events`, `process-table` and `mac-sandbox` items run them host-side on the Mac, next to `control-tests`.

## Release

```
./release.sh 0.3.18 --dry-run                 # every check, nothing tagged or built
./release.sh 0.3.18                           # cut v0.3.18 and package it
./release.sh 0.3.18 --use --shortcut          # cut it, select it for the next start, refresh the Dock bundle
./release.sh 0.3.18 --gate                    # the same, for a tree landed without checks
```

A release is built from the tag `v<version>` into `<SANDBAR_HOME>/releases/<version>/`, never
from this checkout; `releases/current` is its only mutable part (bar the one-time signing
below), and it is the next start (`sandbar up`) that reads it, so selecting a release never
interrupts a running engine. A cut
trusts the landing gate: it needs a green `control-tests` record for this tree, and `--gate`
runs `verify.sh` once for a tree landed without checks. The fault suite stays outside the cut,
run by hand. `sandbar release list` and `sandbar release notes <version>` show what is
installed and what a release brings.

The Dock bundle and the binaries a release runs are code-signed, so macOS keeps a person's
privacy answers against them across rebuilds: `sandbar release shortcut`, `use` and `cut` make
sure a self-signed code-signing identity `sandbar-local` is in a keychain of sandbar's own,
`<data dir>/signing/local.keychain-db` (made with openssl and `security import` on first need;
`sandbar release sign-identity` does just that), sign `Sandbar.app` with it as `dev.sandbar.app`,
and sign the binaries sandbar builds (`bin/sandbar`, `bin/sandbar-ui`, `bin/sandbar-app`,
`bin/sandbar-gateway`) each under a fixed identifier (`dev.sandbar.cli`, `dev.sandbar.ui`,
`dev.sandbar.app`, `dev.sandbar.gateway`), replacing the ad-hoc signature the linker leaves,
whose designated requirement is the build's hash and so loses the answers at every release. A
binary is signed through a copy that replaces it once its signature verifies, so a running
engine keeps its old inode. The cut signs before the manifest hashes the release; `use` and
`shortcut` sign a release that lacks the signature in place and pin the new hashes in its
manifest, and only a binary that still hashes to what the manifest pins, or that already carries
the identity, is signed. They refuse to write an unsigned bundle or leave a release half signed,
printing the one-time manual steps when the keychain cannot be made or used. The login keychain is
never asked for anything: the signing keychain's password lies beside it (mode 600), the keychain
is unlocked only while codesign runs, and codesign searches that keychain alone. macOS asks its
privacy questions once more after a new identity is made, then keeps the answers across releases.

## What is here

| Directory | What it holds |
|---|---|
| `control/` | the control plane: HTTP API, Temporal worker with the built-in workflow, CLI, verifications |
| `agent/` | the agent runtime the control plane runs in process: the developer and reviewer rounds, session turns, the Seatbelt sandbox, the transcripts, the role prompts |
| `ui/` | the front-end: `ui/core` is its platform-independent logic (tested by `./verify.sh`), `ui/src` the view |
| `tests/fault/` | the fault-injection suite, one scenario per failure the engine must survive |
| `probes/` | archived probes and work artefacts (not product code) |

The record of how this engine was built — the result notes, proof scripts and raw
evidence of each step of work — is not product code and does not live here: it lives with
the knowledge, in `../knowledge/notes/build-record/`.

## Where the rules are

This checkout lives in a workspace; what binds the work sits around it, not inside it:
`../AGENTS.md` is the entry point (where everything is, and the rules that bind everyone),
`../knowledge/` is the knowledge repository (`design/` what and why, `specs/` what must
hold, `history/` what happened), and `../sandbar.project` is the project declaration.
