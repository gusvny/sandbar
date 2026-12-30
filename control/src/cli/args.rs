//! Minimal flag parsing for the subcommands: `--flag`, `--key value`, `--key=value`, repeatable
//! flags (`--tag a --tag b`), and positionals. An unknown flag is an error naming itself.
#![allow(unreachable_pub)]
use anyhow::bail;

#[derive(Debug, Default, Clone)]
pub struct Args {
    pub pos: Vec<String>,
    pub flags: Vec<(String, Option<String>)>,
}

impl Args {
    pub fn parse(argv: &[String]) -> anyhow::Result<Args> {
        let mut a = Args::default();
        let mut i = 0;
        while i < argv.len() {
            let t = &argv[i];
            let short = if t.len() > 1 && t.starts_with('-') && !t.starts_with("--") { Some(&t[1..]) } else { None };
            let rest_opt = t.strip_prefix("--").or(short);
            if let Some(rest) = rest_opt {
                if t == "--" {
                    a.pos.extend(argv[i + 1..].iter().cloned());
                    break;
                }
                match rest.split_once('=') {
                    Some((k, v)) => a.flags.push((k.to_owned(), Some(v.to_owned()))),
                    None => {
                        // A flag with a value: the next token that does not start with "--" (or "-").
                        let k = rest.to_owned();
                        if i + 1 < argv.len() && !argv[i + 1].starts_with('-') {
                            a.flags.push((k, Some(argv[i + 1].clone())));
                            i += 1;
                        } else {
                            a.flags.push((k, None));
                        }
                    }
                }
            } else {
                a.pos.push(t.clone());
            }
            i += 1;
        }
        Ok(a)
    }

    /// Refuse flags outside `allowed`; every flag in `required` (keys) must have a value.
    pub fn check(&self, allowed: &[&str], required: &[&str]) -> anyhow::Result<()> {
        for (k, _) in &self.flags {
            if !allowed.contains(&k.as_str()) {
                bail!("unknown flag --{k} (allowed: {})", allowed.iter().map(|a| format!("--{a}")).collect::<Vec<_>>().join(" "));
            }
        }
        for r in required {
            if self.value(r).is_none() {
                bail!("--{r} is required");
            }
        }
        Ok(())
    }

    pub fn has(&self, k: &str) -> bool {
        self.flags.iter().any(|(f, _)| f == k)
    }

    pub fn value(&self, k: &str) -> Option<&str> {
        self.flags.iter().rev().find(|(f, _)| f == k).and_then(|(_, v)| v.as_deref())
    }

    pub fn all(&self, k: &str) -> Vec<&str> {
        self.flags.iter().filter(|(f, _)| f == k).filter_map(|(_, v)| v.as_deref()).collect()
    }

    pub fn pos(&self, i: usize) -> Option<&str> {
        self.pos.get(i).map(String::as_str)
    }
}

pub const USAGE: &str = "sandbar — the local software factory

  sandbar guide [topic]                 the shipped guide: no topic prints the index, a topic prints its text
  sandbar setup [--key-file <path>]      first run: store the provider key (else stdin) and write the gateway's configuration
  sandbar up / down                      start / stop the gateway, Temporal and the control plane
  sandbar status                         what is running, the build kind, data directory and ports
  sandbar doctor                         offline self-check of this host: git, bash, the seatbelt profile, the gateway's
                                  models endpoint (one short-lived token, revoked afterwards), the ports, the data
                                  directory; one line per check, failing lines last, exit 1
  sandbar check [--model <id>] [--project <id>]
                                  three small live requests to the configured model (a one-token reply, a tool
                                  call, a streamed reply), one line each with its latency; exit 1 when one fails
  sandbar ui [--project <id>] [--task <id>] [--rail tasks|files] [--say <text>] [--api <url>]
                                  open the front-end (starts sandbar-ui detached)
  sandbar migrate-dev                    move a development instance from the plain data directory to -dev
  sandbar project add <workspace> | list | show <id> | remove <id> [--force]
  sandbar history backfill <project> [--dry-run]
                                  add front matter to old history files (edits only, never commits)
  sandbar task new --project <id> --title <t> [--desc <d>] [--tag k]… [--spec-file p]… [--repo <id>]… [--workflow <key>] [--as <actor>]
  sandbar task list [--project <id>] [--state <s>] [--tag k]…   | show <id> [--attempts] | stop <id> [--as <actor>] | cancel <id> [--as <actor>] | wait <id> [--timeout s] [--after-approval]
  sandbar task approve <id> [--as <actor>] land a change its review found nothing blocking (the way on after a clean review)
  sandbar task continue <id> [--as <actor>] start the next round of a round that stopped (its budget, a stall, a failure), from the kept work
  sandbar task reject <id> --reason \"…\" [--as <actor>] | diff <id> [--repo <id>] [-- <path>] | keep <id>
  sandbar task note <id> \"<text>\" [--as <actor>] add a note for the next round; it never changes the round in flight
  sandbar task reopen <id> [--as <actor>] reopen a closed task as a new task carrying its subject, signed by the actor
  sandbar task front <id> [--as <actor>] move a queued task to the front of its line; it starts before the tasks it passed
  sandbar task assign <id> --to <bot> | --to me [--as <actor>]
                                  hand an open task to a bot of its project, or take it back; only a person does this
  sandbar bot new --project <id> [--role <role>] [--model <id>] --name <name> [--goal \"…\"] [--watch <name>] | list [--project <id>] | show <name> [--project <id>]
  sandbar bot goal <name> [--project <id>] [--by <actor>] \"<text>\" | --clear
                                  set a bot's one-line goal, or clear it; only a person does this
  sandbar merge new --project <id> --owner <bot> [--title <t>] [--jira <key>] [--as <actor>] | list [--project <id>] | show <id>
                                  a merge ticket for a bot branch; a person approves the fast-forward
  sandbar events [-f]                    the event stream; -f keeps following
  sandbar release cut --version X.Y.Z [--gateway-repo <dir>] [--gate]
                                  make an immutable release from main: it trusts the landing
                                  gate's green record for the tree (a smoke replaces the suite)
                                  and --gate runs ./verify.sh once for a tree landed without checks
  sandbar release install <dir> | use <version> | list | notes <version>
                                  install a release, choose the one `up` starts, inspect releases
  sandbar release shortcut [--open] | shortcut [--open]
                                  write/refresh <data dir>/Sandbar.app (the Dock shortcut)
  sandbar release sign-identity
                                  make sure the code-signing identity sandbar-local is in sandbar's own keychain under <data dir>/signing
  sandbar session new --project <id> [--role <role>] [--model <id>] | say <id> \"<text>\" | model <id> [<new-model>] | stop <id> | list [--project <id>] | show <id> [--all] | end <id>
                                  a plain chat with a role in the project's main checkouts
  sandbar request <session> [--request N] [--verify]
                                  what a session's model was sent, call by call, from its transcript; --verify
                                  rebuilds each recorded request and names the first that differs; --request N
                                  prints that request as JSON
  sandbar serve                           the control plane process (started by `up`)
";
