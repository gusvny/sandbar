use libc::{RLIM_INFINITY, RLIMIT_NOFILE, getrlimit, rlim_t, rlimit, setrlimit};

const CANDIDATES: [rlim_t; 7] = [65536, 32768, 16384, 8192, 4096, 2048, 1024];

fn current() -> Option<rlimit> {
    let mut limit = rlimit { rlim_cur: 0, rlim_max: 0 };
    let found = unsafe { getrlimit(RLIMIT_NOFILE, &mut limit) } == 0;
    found.then_some(limit)
}

fn number(value: rlim_t) -> u64 {
    if value == RLIM_INFINITY { u64::MAX } else { value }
}

pub fn raise_open_files_limit() -> (u64, u64) {
    let Some(limit) = current() else {
        return (0, 0);
    };
    let before = number(limit.rlim_cur);
    let hard = (limit.rlim_max != RLIM_INFINITY).then_some(limit.rlim_max);
    for candidate in hard.into_iter().chain(CANDIDATES) {
        if candidate <= limit.rlim_cur {
            continue;
        }
        let wanted = rlimit { rlim_cur: candidate, rlim_max: limit.rlim_max };
        let raised = unsafe { setrlimit(RLIMIT_NOFILE, &wanted) } == 0;
        if raised {
            let after = current().map_or(candidate, |now| number(now.rlim_cur));
            return (before, after);
        }
    }
    (before, before)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_open_files_limit_is_raised_as_far_as_the_hard_limit_allows() {
        let hard_before = current().expect("getrlimit(RLIMIT_NOFILE)").rlim_max;
        let (before, after) = raise_open_files_limit();
        let hard_after = current().expect("getrlimit(RLIMIT_NOFILE)").rlim_max;
        assert!(after >= before, "the soft limit fell from {before} to {after}");
        assert_eq!(hard_after, hard_before, "a raise moved the hard limit from {hard_before} to {hard_after}");
        if hard_after == RLIM_INFINITY || hard_after >= 1024 {
            assert!(after >= 1024, "the soft limit is {after} with a hard limit of {}", number(hard_after));
        }
    }

    #[test]
    fn a_second_raise_changes_nothing() {
        let (_, first) = raise_open_files_limit();
        let (before, after) = raise_open_files_limit();
        assert_eq!(before, first, "the first raise did not leave the limit it reported");
        assert_eq!(before, after, "a second raise moved the soft limit from {before} to {after}");
    }

    #[test]
    fn main_raises_the_limit_before_it_dispatches_any_command() {
        let source = include_str!("main.rs");
        let body = source.split_once("async fn main() {\n").expect("main.rs has an async main").1;
        let raise = body.find("sandbar_ctl::limits::raise_open_files_limit();\n").expect("main raises the open-file limit");
        assert!(body[..raise].trim().is_empty(), "the raise is the first statement of main; before it stands {:?}", &body[..raise]);
        let run = body.find("run().await").expect("main hands the command to run after the raise");
        assert!(raise < run, "the raise comes before run, which dispatches every command: {:?}", &body[..run]);
        let run_at = source.find("async fn run()").expect("main.rs has run");
        let dispatch = source.find("match cmd.as_str() {").expect("run matches the command it was given");
        let serve_at = source.find("async fn serve()").expect("main.rs has serve");
        assert!(run_at < dispatch && dispatch < serve_at, "every command is dispatched inside run, which main awaits only after the raise");
    }
}
