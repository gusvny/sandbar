use super::*;

const GOOD: &str = r#"
version = 1
name = "demo"
[[repositories]]
id = "app"
branch = "main"
mode = "fast-forward"
[workflows.quickdev]
definition = "builtin.quickdev"
[[verifications]]
id = "tests"
repo = "app"
run = "./gate.sh"
[roles.developer]
prompt = "roles/developer.md"
agent = "pi"
model = "deepseek-v4-flash"
permission = "workspace-write"
[[knowledges]]
id = "design"
path = "app/docs/design"
[history_as_knowledge]
repo = "app"
path = "history"
"#;

#[test]
fn the_sessions_permission_is_one_of_the_session_vocabulary() {
    let with = |permission: &str| format!("{GOOD}\n[sessions]\nrole = \"developer\"\npermission = \"{permission}\"\n");
    for permission in ["read-only", "workspace-write", "full-access"] {
        let p = parse_project(&with(permission)).unwrap();
        assert_eq!(p.sessions.as_ref().and_then(|s| s.permission.as_deref()), Some(permission), "{permission} is a session permission");
    }
    let e = parse_project(&with("extended")).unwrap_err();
    assert_eq!(e.check, "project-file-sessions");
    assert!(e.reason.contains("extended") && e.reason.contains("full-access"), "{}", e.reason);
    assert!(parse_project(&format!("{GOOD}\n[sessions]\nrole = \"developer\"\n")).is_ok(), "[sessions] without a permission is today's default");
}

#[test]
fn a_bots_block_that_still_sets_daily_budget_tokens_loads_so_the_project_file_does_not_start_refusing_declarations_and_the_value_changes_nothing() {
    let with = |bots: &str| format!("{GOOD}\n[bots]\n{bots}\n");
    let unsaid = parse_project(GOOD).unwrap();
    assert!(unsaid.bots.is_none());
    let defaults = crate::subscriptions::BotConfig::from_project(&unsaid);
    assert_eq!(defaults, crate::subscriptions::BotConfig::default());

    let one = parse_project(&with("daily_budget_tokens = 1")).unwrap_or_else(|e| panic!("a copied declaration that still names the key loads: {e:?}"));
    let huge = parse_project(&with("daily_budget_tokens = 999_999_999_999")).unwrap();
    let zero = parse_project(&with("daily_budget_tokens = 0")).unwrap_or_else(|e| panic!("not even zero is refused any more, the value is ignored: {e:?}"));
    let read = |p: &ProjectFile| p.bots.as_ref().unwrap().daily_budget_tokens_accepted_and_ignored;
    assert_eq!((read(&one), read(&huge), read(&zero)), (Some(1), Some(999_999_999_999), Some(0)), "the key is read, not refused");
    for p in [&one, &huge, &zero] {
        assert_eq!(crate::subscriptions::BotConfig::from_project(p), defaults, "the scheduler's limits are the defaults whatever the value");
    }

    let beside = parse_project(&with("daily_budget_tokens = 40_000_000\nmax_running_tasks = 1")).unwrap();
    assert_eq!(crate::subscriptions::BotConfig::from_project(&beside), crate::subscriptions::BotConfig { max_running_tasks: 1, ..Default::default() }, "the limits beside it still apply, and only them");

    let e = parse_project(&with("daily_budget_tokenz = 1")).unwrap_err();
    assert_eq!(e.check, "project-file-fields", "a key that was never a limit is still refused by name: {}", e.reason);
    assert!(e.reason.contains("daily_budget_tokenz"), "{}", e.reason);
    let e = parse_project(&with("max_subscriptions = 0")).unwrap_err();
    assert_eq!(e.check, "project-file-bots", "the limits that remain are still refused at zero: {}", e.reason);
}

#[test]
fn parses_the_documented_shape() {
    let p = parse_project(GOOD).unwrap();
    assert_eq!(p.name, "demo");
    assert_eq!(p.repositories[0].branch, "main");
    assert_eq!(p.workflows["quickdev"].definition, "builtin.quickdev");
    assert_eq!(p.verifications[0].run.as_deref(), Some("./gate.sh"));
    assert_eq!(p.history_as_knowledge.as_ref().unwrap().repo.as_deref(), Some("app"));
    assert!(p.roles.is_object());
}

#[test]
fn every_refusal_names_its_check() {
    let no_repos = "version = 1\nname = \"x\"\n";
    let e = parse_project(no_repos).unwrap_err();
    assert_eq!(e.check, "project-file-repositories");
    assert!(e.reason.contains("no [[repositories]]"), "{}", e.reason);

    let e = parse_project(&GOOD.replace("version = 1", "version = 2")).unwrap_err();
    assert_eq!(e.check, "project-file-version");

    let e = parse_project(&GOOD.replace("use = ", "use = ")).unwrap();
    assert!(e.history_as_knowledge.is_some());

    let bad_use = GOOD.replace("run = \"./gate.sh\"", "use = \"builtin.secret-scan\"");
    let e = parse_project(&bad_use).unwrap_err();
    assert_eq!(e.check, "project-file-verifications");
    assert!(e.reason.contains("builtin.secret-scan"));

    let e = parse_project(&GOOD.replace("mode = \"fast-forward\"", "mode = \"rebase\"")).unwrap_err();
    assert_eq!(e.check, "project-file-repositories");
    assert!(e.reason.contains("rebase"));

    let e = parse_project(&GOOD.replace("repo = \"app\"\nrun", "repo = \"nope\"\nrun")).unwrap_err();
    assert_eq!(e.check, "project-file-verifications");
    assert!(e.reason.contains("nope"));

    let e = parse_project("version = 1\nname = ").unwrap_err();
    assert_eq!(e.check, "project-file-parse");
}

#[test]
fn verification_items_are_exactly_a_command_or_a_known_builtin_tool() {
    let t = GOOD.replace("run = \"./gate.sh\"", "tool = \"builtin.no-secrets\"");
    let p = parse_project(&t).unwrap();
    assert_eq!(p.verifications[0].tool.as_deref(), Some("builtin.no-secrets"));
    assert_eq!(p.verifications[0].run, None);

    let e = parse_project(&GOOD.replace("run = \"./gate.sh\"", "tool = \"not-a-builtin\"")).unwrap_err();
    assert_eq!(e.check, "project-file-verifications");
    assert!(e.reason.contains("not-a-builtin") && e.reason.contains("builtin.no-secrets"), "{}", e.reason);

    let e = parse_project(&GOOD.replace("run = \"./gate.sh\"", "run = \"./gate.sh\"\ntool = \"builtin.frontmatter\"")).unwrap_err();
    assert_eq!(e.check, "project-file-verifications");
    assert!(e.reason.contains("both run and tool"), "{}", e.reason);
    let t = GOOD.replace("repo = \"app\"\nrun = \"./gate.sh\"", "repo = \"app\"");
    let e = parse_project(&t).unwrap_err();
    assert_eq!(e.check, "project-file-verifications");
    assert!(e.reason.contains("neither run nor tool"), "{}", e.reason);
    let e = parse_project(&GOOD.replace("run = \"./gate.sh\"", "use = \"builtin.tests\"\nrun = \"./gate.sh\"")).unwrap_err();
    assert_eq!(e.check, "project-file-verifications");
    assert!(e.reason.contains("use"), "{}", e.reason);
}

#[test]
fn a_verification_timeout_is_parsed_and_unknown_fields_are_still_refused() {
    let with = GOOD.replace("run = \"./gate.sh\"", "run = \"./gate.sh\"\ntimeout = 1200");
    let p = parse_project(&with).unwrap();
    assert_eq!(p.verifications[0].timeout, Some(1200));

    let e = parse_project(&GOOD.replace("run = \"./gate.sh\"", "run = \"./gate.sh\"\ntimeoutt = 1200")).unwrap_err();
    assert_eq!(e.check, "project-file-fields");
    assert!(e.reason.contains("timeoutt"), "{}", e.reason);

    let e = parse_project(&GOOD.replace("run = \"./gate.sh\"", "run = \"./gate.sh\"\ntimeout = 0")).unwrap_err();
    assert_eq!(e.check, "project-file-verifications");
    assert!(e.reason.contains("timeout = 0"), "{}", e.reason);
}

#[test]
fn a_verification_runs_on_the_host_whether_it_names_the_host_or_no_runtime() {
    let p = parse_project(GOOD).unwrap();
    assert_eq!(p.verifications[0].runtime, None, "an item that names no runtime runs on the host");
    let with = |runtime: &str| GOOD.replace("run = \"./gate.sh\"", &format!("run = \"./gate.sh\"\nruntime = {runtime:?}"));
    let p = parse_project(&with("host")).unwrap_or_else(|e| panic!("host is a runtime: {e:?}"));
    assert_eq!(p.verifications[0].runtime.as_deref(), Some("host"));
    let padded = parse_project(&with(" host ")).unwrap_or_else(|e| panic!("a padded value is the same runtime: {e:?}"));
    assert_eq!(padded.verifications[0].runtime.as_deref(), Some("host"), "the declared value is kept trimmed");
    let e = parse_project(&with("vm")).unwrap_err();
    assert_eq!(e.check, "project-file-verifications");
    assert!(e.reason.contains("vm") && e.reason.contains("on the host"), "{}", e.reason);
    let tool = GOOD.replace("repo = \"app\"\nrun = \"./gate.sh\"", "repo = \"app\"\ntool = \"builtin.no-secrets\"\nruntime = \"host\"");
    let e = parse_project(&tool).unwrap_err();
    assert_eq!(e.check, "project-file-verifications");
    assert!(e.reason.contains("built-in tool") && e.reason.contains("runtime"), "{}", e.reason);
    let e = parse_project(&GOOD.replace("run = \"./gate.sh\"", "run = \"./gate.sh\"\nruntim = \"host\"")).unwrap_err();
    assert_eq!(e.check, "project-file-fields");
    assert!(e.reason.contains("runtim"), "{}", e.reason);
}

#[test]
fn a_project_file_with_a_container_item_is_refused_at_load_with_that_one_sentence() {
    let with = |runtime: &str| GOOD.replace("run = \"./gate.sh\"", &format!("run = \"./gate.sh\"\nruntime = {runtime:?}"));
    let sentence = "verification \"tests\" declares runtime = \"container\": sandbar no longer runs a container step (docker is gone), so a command runs on the host; declare runtime = \"host\" or leave the key out";
    for runtime in ["container", " container "] {
        let e = parse_project(&with(runtime)).err().unwrap_or_else(|| panic!("{runtime:?} is refused"));
        assert_eq!(e.check, "project-file-verifications", "{runtime:?}: {}", e.reason);
        assert_eq!(e.reason, sentence, "{runtime:?}: a padded value is trimmed before it is judged");
        assert!(!e.reason.contains('.'), "one sentence, to the end: {}", e.reason);
        assert_eq!(e.to_string(), format!("project-file-verifications: {sentence}"));
    }
    let e = parse_project(&with("Container")).unwrap_err();
    assert!(e.reason.contains("names runtime \"Container\""), "the value is case-sensitive as every value of the file is: {}", e.reason);
    let tool = GOOD.replace("repo = \"app\"\nrun = \"./gate.sh\"", "repo = \"app\"\ntool = \"builtin.no-secrets\"\nruntime = \"container\"");
    let e = parse_project(&tool).unwrap_err();
    assert_eq!(e.reason, sentence, "a tool item that declares the container is refused the same way, before the tool-and-runtime rule");
    let d = workspace("ws-container-item");
    std::fs::write(d.join("app/sandbar.project"), with("container")).unwrap();
    std::os::unix::fs::symlink("app/sandbar.project", d.join("sandbar.project")).unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-file-verifications");
    assert_eq!(e.reason, sentence, "loading the project refuses the file by the same sentence");
    std::fs::write(d.join("app/sandbar.project"), with("host")).unwrap();
    assert_eq!(load_workspace(&d).unwrap().project.verifications[0].runtime.as_deref(), Some("host"), "the same item on the host loads");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_wildcard_repository_is_accepted_and_covers_every_changed_repository() {
    let t = GOOD.replace("repo = \"app\"\nrun = \"./gate.sh\"", "repo = \"*\"\ntool = \"builtin.no-secrets\"");
    let p = parse_project(&t).unwrap();
    assert_eq!(p.verifications[0].repo.as_deref(), Some("*"));
    let resolved: Vec<(String, String, String)> = p.verifications.iter().map(|v| (v.id.clone(), v.repo.clone().unwrap_or_default(), v.run.clone().unwrap_or_default())).collect();
    assert_eq!(verification_ids_for(&resolved, "app"), vec!["tests".to_owned()]);
    assert_eq!(verification_ids_for(&resolved, "gateway"), vec!["tests".to_owned()]);

    let e = parse_project(&GOOD.replace("repo = \"app\"\nrun = \"./gate.sh\"", "repo = \"nope\"\nrun = \"./gate.sh\"")).unwrap_err();
    assert_eq!(e.check, "project-file-verifications");
    assert!(e.reason.contains("nope"));
}

#[test]
fn approve_is_optional_and_only_landing_is_known() {
    let p = parse_project(GOOD).unwrap();
    assert_eq!(p.workflows["quickdev"].approve, None, "absent means no approval");
    assert!(!p.workflows["quickdev"].approves_landing());

    let with = GOOD.replace("definition = \"builtin.quickdev\"", "definition = \"builtin.quickdev\"\napprove = \"landing\"");
    let p = parse_project(&with).unwrap();
    assert_eq!(p.workflows["quickdev"].approve.as_deref(), Some("landing"));
    assert!(p.workflows["quickdev"].approves_landing());

    let e = parse_project(&GOOD.replace("definition = \"builtin.quickdev\"", "definition = \"builtin.quickdev\"\napprove = \"merge\"")).unwrap_err();
    assert_eq!(e.check, "project-file-workflows");
    assert!(e.reason.contains("workflows.quickdev") && e.reason.contains("\"merge\"") && e.reason.contains("\"landing\""), "{}", e.reason);

    let e = parse_project(&GOOD.replace("definition = \"builtin.quickdev\"", "definition = \"builtin.quickdev\"\napprove = 1")).unwrap_err();
    assert_eq!(e.check, "project-file-fields", "a non-string approve is a type error: {}", e.reason);
}

#[test]
fn rework_limit_defaults_to_five_and_refuses_a_negative_number() {
    let p = parse_project(GOOD).unwrap();
    assert_eq!(crate::types::rework_limit(&p.workflows["quickdev"]), crate::types::DEFAULT_REWORK_LIMIT);
    let with = GOOD.replace("definition = \"builtin.quickdev\"", "definition = \"builtin.quickdev\"\nrework_limit = 2");
    let p = parse_project(&with).unwrap();
    assert_eq!(crate::types::rework_limit(&p.workflows["quickdev"]), 2);
    let e = parse_project(&GOOD.replace("definition = \"builtin.quickdev\"", "definition = \"builtin.quickdev\"\nrework_limit = -1")).unwrap_err();
    assert_eq!(e.check, "project-file-workflows");
    assert!(e.reason.contains("rework_limit") && e.reason.contains("-1"), "{}", e.reason);
}

#[test]
fn an_absent_agent_timeout_means_no_wall_clock_limit_and_the_new_budgets_default() {
    let p = parse_project(GOOD).unwrap();
    assert_eq!(crate::types::agent_timeout(&p.workflows["quickdev"]), None, "no wall-clock limit unless the file names one");
    assert_eq!(crate::types::agent_stall_s(&p.workflows["quickdev"]), 300);
    assert_eq!(crate::types::agent_token_budget(&p.workflows["quickdev"]), 50_000_000);
    assert_eq!(crate::types::agent_turn_budget(&p.workflows["quickdev"]), 300);
    let with = GOOD.replace("definition = \"builtin.quickdev\"", "definition = \"builtin.quickdev\"\nagent_timeout = 3600\nagent_stall_s = 120\nagent_token_budget = 1000\nagent_turn_budget = 7");
    let p = parse_project(&with).unwrap();
    assert_eq!(crate::types::agent_timeout(&p.workflows["quickdev"]), Some(3600));
    assert_eq!(crate::types::agent_stall_s(&p.workflows["quickdev"]), 120);
    assert_eq!(crate::types::agent_token_budget(&p.workflows["quickdev"]), 1000);
    assert_eq!(crate::types::agent_turn_budget(&p.workflows["quickdev"]), 7);
    for (field, value) in [("agent_timeout", "0"), ("agent_stall_s", "0"), ("agent_token_budget", "0"), ("agent_turn_budget", "0")] {
        let e = parse_project(&GOOD.replace("definition = \"builtin.quickdev\"", &format!("definition = \"builtin.quickdev\"\n{field} = {value}"))).unwrap_err();
        assert_eq!(e.check, "project-file-workflows");
        assert!(e.reason.contains(field) && e.reason.contains("0"), "{field}: {}", e.reason);
    }
}

#[test]
fn an_absent_review_timeout_means_no_wall_clock_limit_and_the_new_budgets_default() {
    let p = parse_project(GOOD).unwrap();
    assert_eq!(crate::types::review_timeout(&p.workflows["quickdev"]), None, "no wall-clock limit unless the file names one");
    assert_eq!(crate::types::review_stall_s(&p.workflows["quickdev"]), 300);
    assert_eq!(crate::types::review_token_budget(&p.workflows["quickdev"]), 10_000_000);
    assert_eq!(crate::types::review_turn_budget(&p.workflows["quickdev"]), 300);
    let with = GOOD.replace("definition = \"builtin.quickdev\"", "definition = \"builtin.quickdev\"\nreview_timeout = 2400\nreview_stall_s = 90\nreview_token_budget = 500\nreview_turn_budget = 5");
    let p = parse_project(&with).unwrap();
    assert_eq!(crate::types::review_timeout(&p.workflows["quickdev"]), Some(2400));
    assert_eq!(crate::types::review_stall_s(&p.workflows["quickdev"]), 90);
    assert_eq!(crate::types::review_token_budget(&p.workflows["quickdev"]), 500);
    assert_eq!(crate::types::review_turn_budget(&p.workflows["quickdev"]), 5);
    for (field, value) in [("review_timeout", "0"), ("review_stall_s", "0"), ("review_token_budget", "0"), ("review_turn_budget", "0")] {
        let e = parse_project(&GOOD.replace("definition = \"builtin.quickdev\"", &format!("definition = \"builtin.quickdev\"\n{field} = {value}"))).unwrap_err();
        assert_eq!(e.check, "project-file-workflows");
        assert!(e.reason.contains(field) && e.reason.contains("0"), "{field}: {}", e.reason);
    }
}

#[test]
fn built_in_definitions_are_listed_and_others_are_refused() {
    let land_only = GOOD.replace("[workflows.quickdev]\ndefinition = \"builtin.quickdev\"", "[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n\n[workflows.record]\ndefinition = \"builtin.land-only\"");
    let p = parse_project(&land_only).unwrap();
    assert!(p.workflows.contains_key("record"));
    assert_eq!(p.workflows["record"].definition, "builtin.land-only");

    let merge = GOOD.replace("[workflows.quickdev]\ndefinition = \"builtin.quickdev\"", "[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n\n[workflows.merge]\ndefinition = \"builtin.merge\"\napprove = \"landing\"");
    let p = parse_project(&merge).unwrap();
    assert_eq!(p.workflows["merge"].definition, "builtin.merge");
    assert!(p.workflows["merge"].approves_landing(), "a merge ticket waits for a person before the project branch moves");
}

#[test]
fn an_unknown_built_in_is_disabled_with_a_warning_and_never_refuses_the_file() {
    let with = |definition: &str| GOOD.replace("builtin.quickdev", definition);
    let p = parse_project(&with("builtin.release-check")).unwrap();
    assert_eq!(p.workflows["quickdev"].definition, "builtin.release-check");
    assert!(p.workflows["quickdev"].disabled, "the workflow this control plane does not have is disabled");
    assert!(p.unknown_workflow("quickdev").is_some());
    assert_eq!(serde_json::to_value(&p).unwrap()["workflows"]["quickdev"]["disabled"], serde_json::Value::Bool(true), "the view carries the flag on the entry");
    let warnings = p.unknown_warnings("0.3.17");
    assert_eq!(warnings, vec!["workflow quickdev: not known to this control plane (0.3.17); needs a newer release".to_owned()], "{warnings:?}");

    let p = parse_project(&with("other")).unwrap();
    assert!(!p.workflows["quickdev"].disabled, "a definition that is not a built-in keeps its old rule: refused by name at creation");
    assert!(p.unknown_warnings("0.3.17").is_empty());

    let p = parse_project(GOOD).unwrap();
    assert!(!p.workflows["quickdev"].disabled && p.unknown_builtins().is_empty());
    let shown = serde_json::to_value(&p).unwrap();
    assert!(shown["workflows"]["quickdev"].get("disabled").is_none(), "a known entry carries no flag: {shown}");
}

#[test]
fn an_unknown_built_in_workflow_is_disabled_before_its_settings_are_validated() {
    let future = GOOD.replace(
        "definition = \"builtin.quickdev\"",
        "definition = \"builtin.future\"\napprove = \"future-point\"\nrework_limit = -1\nagent_timeout = 0",
    );
    let p = parse_project(&future).unwrap();
    assert!(p.workflows["quickdev"].disabled, "the entry is disabled instead of refusing the file");
    assert_eq!(p.unknown_warnings("0.3.17"), vec!["workflow quickdev: not known to this control plane (0.3.17); needs a newer release".to_owned()]);

    let known = GOOD.replace("definition = \"builtin.quickdev\"", "definition = \"builtin.quickdev\"\napprove = \"future-point\"");
    let e = parse_project(&known).unwrap_err();
    assert_eq!(e.check, "project-file-workflows", "a workflow this binary knows still validates its settings: {}", e.reason);
}

#[test]
fn an_unknown_built_in_tool_is_disabled_with_a_warning_and_the_item_keeps_its_place() {
    let t = GOOD.replace("run = \"./gate.sh\"", "tool = \"builtin.not-there\"");
    let p = parse_project(&t).unwrap();
    assert_eq!(p.verifications[0].tool.as_deref(), Some("builtin.not-there"));
    assert!(p.verifications[0].disabled);
    assert_eq!(p.unknown_builtins(), vec![UnknownBuiltin { kind: "verification", id: "tests".into(), name: "builtin.not-there".into() }]);
    assert_eq!(p.unknown_warnings("0.3.17"), vec!["verification tests: not known to this control plane (0.3.17); needs a newer release".to_owned()]);
    assert_eq!(p.unknown_verifications_for(&["app".into()]).len(), 1);
    assert_eq!(p.unknown_verifications_for(&[]).len(), 0, "an item for a repository the task has no worktree of is not its warning");

    let e = parse_project(&GOOD.replace("run = \"./gate.sh\"", "tool = \"builtin.not-there\"\ndisabled = false")).unwrap_err();
    assert_eq!(e.check, "project-file-fields", "the flag is the control plane's, never the file's: {}", e.reason);

    let known = parse_project(&GOOD.replace("run = \"./gate.sh\"", "tool = \"builtin.no-secrets\"")).unwrap();
    assert!(!known.verifications[0].disabled);
    assert!(known.unknown_builtins().is_empty());
    assert!(serde_json::to_value(&known).unwrap()["verifications"][0].get("disabled").is_none());
}

#[test]
fn verification_items_belong_to_their_own_repository() {
    let p = parse_project(GOOD).unwrap();
    let resolved: Vec<(String, String, String)> = p.verifications.iter().map(|v| (v.id.clone(), v.repo.clone().unwrap_or_else(|| "app".into()), v.run.clone().unwrap_or_default())).collect();
    assert_eq!(verification_ids_for(&resolved, "app"), vec!["tests".to_owned()]);
    assert!(verification_ids_for(&resolved, "gateway").is_empty(), "a repository with no item declared asks for none");
}

#[test]
fn relative_paths_cannot_escape() {
    assert!(relative_under_workspace(Path::new("/w"), "a/b.md").is_ok());
    assert!(relative_under_workspace(Path::new("/w"), "../x").is_err());
    assert!(relative_under_workspace(Path::new("/w"), "/etc/passwd").is_err());
    assert!(relative_under_workspace(Path::new("/w"), "").is_err());
}

const OWN_CHECK: &str = "\n[[verifications]]\nid = \"lint\"\nrepo = \"app\"\nrun = \"./lint.sh\"\n";
const TOOL_CHECK: &str = "\n[[verifications]]\nid = \"no-comments\"\ntool = \"builtin.no-comments\"\nrepo = \"*\"\n";

#[test]
fn the_rule_names_every_check_that_declares_no_description() {
    let e = require_descriptions(&parse_project(GOOD).unwrap()).expect_err("a check of the project's own carries none");
    assert_eq!(e.check, "project-file-verifications");
    assert!(e.reason.contains("verification \"tests\" declares no description"), "{}", e.reason);
    let two = require_descriptions(&parse_project(&format!("{GOOD}{OWN_CHECK}")).unwrap()).expect_err("two checks carry none");
    assert!(two.reason.contains("verifications \"tests\", \"lint\" declare no description"), "{}", two.reason);
    let described = GOOD.replace("run = \"./gate.sh\"", "run = \"./gate.sh\"\ndescription = \"a test of the workspace that fails\"");
    assert!(require_descriptions(&parse_project(&described).unwrap()).is_ok());
    assert!(require_descriptions(&parse_project(&format!("{described}{TOOL_CHECK}")).unwrap()).is_ok(), "a built-in states its own rule");
}

#[test]
fn a_description_belongs_to_a_check_of_the_projects_own_and_a_note_to_a_built_in() {
    let with = |text: &str| parse_project(&format!("{GOOD}{text}")).map(|_| ()).unwrap_err();
    let tool_with_description = with(&TOOL_CHECK.replace("repo = \"*\"", "repo = \"*\"\ndescription = \"no comment lines\""));
    assert!(tool_with_description.reason.contains("never the rule"), "{}", tool_with_description.reason);
    let own_with_note = with(&OWN_CHECK.replace("run = \"./lint.sh\"", "run = \"./lint.sh\"\nnote = \"runs on the changed files\""));
    assert!(own_with_note.reason.contains("a note belongs beside a built-in tool"), "{}", own_with_note.reason);
    let empty = with(&OWN_CHECK.replace("run = \"./lint.sh\"", "run = \"./lint.sh\"\ndescription = \"  \""));
    assert!(empty.reason.contains("empty description"), "{}", empty.reason);
    let empty_note = with(&TOOL_CHECK.replace("repo = \"*\"", "repo = \"*\"\nnote = \"\""));
    assert!(empty_note.reason.contains("empty note"), "{}", empty_note.reason);
    let rule = crate::builtin::describe(crate::builtin::NO_COMMENTS).expect("no-comments describes itself");
    let sentence = crate::builtin::description_sentences(&rule).first().cloned().expect("the rule has sentences");
    let restated = with(&TOOL_CHECK.replace("repo = \"*\"", &format!("repo = \"*\"\nnote = \"here, {sentence}\"")));
    assert!(restated.reason.contains("restates the rule") && restated.reason.contains(&sentence), "{}", restated.reason);
    let noted = TOOL_CHECK.replace("repo = \"*\"", "repo = \"*\"\nnote = \"the cleanup tickets remove the comments already in the tree\"");
    assert!(parse_project(&format!("{GOOD}{noted}")).is_ok());
}

#[test]
fn an_existing_declaration_keeps_working_until_it_is_touched() {
    let d = workspace("descriptions-touched");
    std::os::unix::fs::symlink("app/sandbar.project", d.join("sandbar.project")).unwrap();
    let store = crate::store::Store::open(&crate::test_dir("descriptions-touched-db")).unwrap();
    store.upsert_project("demo", &d.to_string_lossy()).unwrap();
    let existing = load_workspace(&d).unwrap();
    admit(&store, &existing).expect("a declaration the control plane has never admitted is taken as it is");
    admit(&store, &existing).expect("and keeps working while it is untouched");

    std::fs::write(d.join("app/sandbar.project"), format!("{GOOD}{OWN_CHECK}")).unwrap();
    let touched = load_workspace(&d).unwrap();
    let e = admit(&store, &touched).expect_err("a changed declaration must describe every check of its own");
    assert_eq!(e.check, "project-file-verifications");
    assert!(e.reason.contains("\"tests\"") && e.reason.contains("\"lint\""), "{}", e.reason);

    let described = format!(
        "{}{}",
        GOOD.replace("run = \"./gate.sh\"", "run = \"./gate.sh\"\ndescription = \"a test of the workspace that fails\""),
        OWN_CHECK.replace("run = \"./lint.sh\"", "run = \"./lint.sh\"\ndescription = \"a lint finding\""),
    );
    std::fs::write(d.join("app/sandbar.project"), &described).unwrap();
    let fixed = load_workspace(&d).unwrap();
    admit(&store, &fixed).expect("a declaration that describes its checks is admitted");
    admit(&store, &fixed).expect("and is remembered");

    std::fs::write(d.join("app/sandbar.project"), GOOD).unwrap();
    let dropped = load_workspace(&d).unwrap();
    let lost = admit(&store, &dropped).expect_err("a check that loses its description is refused by name");
    assert!(lost.reason.contains("verification \"tests\" declares no description"), "{}", lost.reason);
}

#[test]
fn a_declaration_registered_now_must_describe_every_check_of_its_own() {
    let d = workspace("descriptions-registration");
    std::os::unix::fs::symlink("app/sandbar.project", d.join("sandbar.project")).unwrap();
    let store = crate::store::Store::open(&crate::test_dir("descriptions-registration-db")).unwrap();
    let loaded = load_workspace(&d).unwrap();
    let e = admit_registration(&store, &loaded).expect_err("a declaration the control plane has not seen was written after the rule");
    assert!(e.reason.contains("verification \"tests\" declares no description"), "{}", e.reason);
    assert!(store.project("demo").unwrap().is_none(), "a refused registration leaves no row behind");

    let described = GOOD.replace("run = \"./gate.sh\"", "run = \"./gate.sh\"\ndescription = \"a test of the workspace that fails\"");
    std::fs::write(d.join("app/sandbar.project"), &described).unwrap();
    let fixed = load_workspace(&d).unwrap();
    admit_registration(&store, &fixed).expect("a declaration that describes its checks is registered");
    assert!(store.project("demo").unwrap().is_some());
    admit_registration(&store, &fixed).expect("registering it again keeps working");

    std::fs::write(d.join("app/sandbar.project"), format!("{described}{OWN_CHECK}")).unwrap();
    let added = load_workspace(&d).unwrap();
    let again = admit_registration(&store, &added).expect_err("a check added to it must carry its description");
    assert!(again.reason.contains("verification \"lint\" declares no description"), "{}", again.reason);
}

#[test]
fn the_history_path_is_relative_to_the_repository_and_cannot_climb_out_of_it() {
    let p = parse_project(GOOD).unwrap();
    let h = p.history_as_knowledge.as_ref().expect("GOOD declares a history location");
    assert_eq!(h.repo.as_deref(), Some("app"));
    assert_eq!(h.path, "history");

    assert!(parse_project(&GOOD.replace("path = \"history\"", "path = \"./history/202612\"")).is_ok());
    for bad in ["../history", "docs/../../history", "/history"] {
        let e = parse_project(&GOOD.replace("path = \"history\"", &format!("path = \"{bad}\""))).unwrap_err();
        assert_eq!(e.check, "project-file-history", "{bad}: {}", e.reason);
        assert!(e.reason.contains("inside the repository"), "{bad}: {}", e.reason);
    }
}

fn workspace(tag: &str) -> PathBuf {
    let d = crate::test_dir(tag);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("app/roles")).unwrap();
    git(&d.join("app"), &["init", "-q", "-b", "main"]).unwrap();
    std::fs::write(d.join("app/sandbar.project"), GOOD).unwrap();
    std::fs::write(d.join("app/roles/developer.md"), "project developer prompt\n").unwrap();
    git(&d.join("app"), &["add", "-A"]).unwrap();
    git(&d.join("app"), &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]).unwrap();
    std::fs::create_dir_all(d.join("docs")).unwrap();
    d
}

fn repository(d: &Path, id: &str, file: &str, text: &str) -> String {
    let dir = d.join(id);
    std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
    std::fs::write(dir.join(file), text).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]).unwrap();
    git(&dir, &["add", "-A"]).unwrap();
    git(&dir, &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]).unwrap();
    git(&dir, &["rev-parse", "HEAD"]).unwrap()
}

fn real(d: &Path, rel: &str) -> String {
    d.join(rel).canonicalize().unwrap().to_string_lossy().into_owned()
}

fn declaring(extra: &str) -> String {
    GOOD.replace("mode = \"fast-forward\"\n[workflows.quickdev]", &format!("mode = \"fast-forward\"\n\n[[repositories]]\nid = \"{extra}\"\nbranch = \"main\"\nmode = \"fast-forward\"\n[workflows.quickdev]"))
}

#[test]
fn workspace_link_rules() {
    let d = workspace("ws-test");
    std::os::unix::fs::symlink("app/sandbar.project", d.join("sandbar.project")).unwrap();
    let lp = load_workspace(&d).unwrap();
    assert_eq!(lp.name, "demo");
    assert_eq!(lp.repo, "app");
    assert_eq!(lp.commit.len(), 40);
    assert_eq!(lp.commit, git(&d.join("app"), &["rev-parse", "HEAD"]).unwrap());

    std::fs::remove_file(d.join("sandbar.project")).unwrap();
    std::os::unix::fs::symlink("app/missing.project", d.join("sandbar.project")).unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-link");
    assert!(e.reason.contains("dangling"), "{}", e.reason);

    std::fs::remove_file(d.join("sandbar.project")).unwrap();
    std::fs::write(d.join("app/sandbar.project"), "version = 1\nname = \"x\"\n").unwrap();
    std::os::unix::fs::symlink("app/sandbar.project", d.join("sandbar.project")).unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-file-repositories");

    std::fs::remove_file(d.join("sandbar.project")).unwrap();
    std::fs::write(d.join("sandbar.project"), GOOD).unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-link", "{}", e.reason);
    assert!(e.reason.contains("without include") && e.reason.contains("a link into one of the repositories") && e.reason.contains("include = ["), "{}", e.reason);
    std::fs::write(d.join("sandbar.project"), "").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-link");
    assert!(e.reason.contains("without include"), "{}", e.reason);
    std::fs::remove_file(d.join("sandbar.project")).unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-link");
    assert!(e.reason.contains("is missing") && e.reason.contains("a link into one of the repositories") && e.reason.contains("include = ["), "{}", e.reason);

    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_root_link_loads_one_file_and_carries_no_override() {
    let d = workspace("ws-root-link");
    std::os::unix::fs::symlink("app/sandbar.project", d.join("sandbar.project")).unwrap();
    let lp = load_workspace(&d).unwrap();
    assert_eq!(lp.file, real(&d, "app/sandbar.project"), "the base is the link's target");
    assert_eq!(lp.file_text, GOOD);
    assert_eq!(lp.project.roles["developer"]["model"], "deepseek-v4-flash");
    assert!(lp.overrides.is_empty(), "a link is the old shape: one file, nothing overrides it: {:?}", lp.overrides);
    assert!(lp.origins.values().all(|dir| *dir == d.join("app").canonicalize().unwrap()), "every key is the one file's: {:?}", lp.origins);
    assert_eq!(lp.dir_of("roles.developer.prompt"), d.join("app").canonicalize().unwrap());
    assert_eq!(crate::roles::resolve_role(&lp, "developer").unwrap().prompt.as_deref(), Some("project developer prompt\n"));
    assert_eq!(lp.history_repo(), "app", "the history location defaults to the base file's repository");

    std::fs::write(d.join("app/sandbar.project"), "[roles.developer]\nmodel = \"m\"\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-file-fields", "{}", e.reason);
    std::fs::write(d.join("app/sandbar.project"), format!("include = [\"sandbar.project\"]\n{GOOD}")).unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-include", "{}", e.reason);
    assert!(e.reason.contains("carries include") && e.reason.contains("one level deep"), "{}", e.reason);

    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_root_file_includes_the_declaration_and_overrides_only_the_models() {
    let d = workspace("ws-root-split");
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\"]\n\n[roles.developer]\nmodel = \"glm-5.4\"\n").unwrap();
    let lp = load_workspace(&d).unwrap();
    assert_eq!(lp.file, real(&d, "app/sandbar.project"));
    assert_eq!(lp.repo, "app");
    assert_eq!(lp.commit, git(&d.join("app"), &["rev-parse", "HEAD"]).unwrap());
    assert_eq!(lp.branch, "main");
    assert_eq!(lp.file_text, GOOD);
    assert_eq!(lp.name, "demo");
    assert_eq!(lp.project.repositories[0].id, "app");
    assert_eq!(lp.project.workflows["quickdev"].definition, "builtin.quickdev");
    assert_eq!(lp.project.verifications[0].id, "tests");
    let dev = &lp.project.roles["developer"];
    assert_eq!(dev["prompt"], "roles/developer.md");
    assert_eq!(dev["agent"], "pi");
    assert_eq!(dev["permission"], "workspace-write");
    assert_eq!(dev["model"], "glm-5.4", "the model comes from the root");
    let role = crate::roles::resolve_role(&lp, "developer").unwrap();
    assert_eq!(role.prompt.as_deref(), Some("project developer prompt\n"));
    assert_eq!((role.model.as_deref(), role.permission.as_deref(), role.agent.as_deref()), (Some("glm-5.4"), Some("workspace-write"), Some("pi")));
    assert_eq!(role.thinking, None, "neither file pins a thinking level");
    assert_eq!(lp.dir_of("roles.developer.prompt"), d.join("app").canonicalize().unwrap(), "the prompt stays relative to the file that names it");
    assert_eq!(lp.dir_of("roles.developer.model"), d.canonicalize().unwrap(), "the model's file is the root's own");
    assert_eq!(lp.overrides.len(), 1);
    assert_eq!(lp.overrides[0].file, real(&d, "sandbar.project"));
    assert_eq!((lp.overrides[0].repo.as_deref(), lp.overrides[0].commit.as_deref()), (None, None), "the root's own file is in no repository");
    assert_eq!(lp.overrides[0].keys, vec!["roles.developer.model"]);

    assert_eq!(git(&d.join("app"), &["status", "--porcelain"]).unwrap(), "", "the override touches no tracked file");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_root_file_may_override_a_builtin_roles_model_without_an_include_declaring_it() {
    let d = workspace("ws-root-builtin-role");
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\"]\n\n[roles.bot]\nmodel = \"glm-5.4\"\n").unwrap();
    let lp = load_workspace(&d).unwrap();
    let role = crate::roles::resolve_role(&lp, "bot").unwrap();
    assert_eq!(role.model.as_deref(), Some("glm-5.4"));
    assert_eq!(role.prompt.as_deref(), Some(crate::roles::DEFAULT_BOT_PROMPT));
    assert_eq!((role.permission.as_deref(), role.agent.as_deref()), (Some("workspace-write"), Some("pi")));
    assert_eq!(lp.overrides[0].keys, vec!["roles.bot.model"]);
    assert_eq!(lp.dir_of("roles.bot.model"), d.canonicalize().unwrap());
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_thinking_level_is_overridden_like_the_model_and_kept_when_the_root_sets_none() {
    let d = workspace("ws-root-thinking");
    std::fs::write(d.join("app/sandbar.project"), GOOD.replace("model = \"deepseek-v4-flash\"", "model = \"deepseek-v4-flash\"\nthinking = \"low\"")).unwrap();
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\"]\n\n[roles.developer]\nmodel = \"glm-5.4\"\n").unwrap();
    let lp = load_workspace(&d).unwrap();
    let role = crate::roles::resolve_role(&lp, "developer").unwrap();
    assert_eq!((role.model.as_deref(), role.thinking.as_deref()), (Some("glm-5.4"), Some("low")));
    assert_eq!(lp.overrides[0].keys, vec!["roles.developer.model"]);
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\"]\n\n[roles.developer]\nmodel = \"glm-5.4\"\nthinking = \"high\"\n").unwrap();
    let lp = load_workspace(&d).unwrap();
    let role = crate::roles::resolve_role(&lp, "developer").unwrap();
    assert_eq!((role.model.as_deref(), role.thinking.as_deref()), (Some("glm-5.4"), Some("high")));
    assert_eq!(lp.overrides[0].keys, vec!["roles.developer.model", "roles.developer.thinking"]);
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\"]\n\n[roles.developer]\nmodel = \"glm-5.4\"\nthinking = \"enormous\"\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-file-roles", "{}", e.reason);
    assert!(e.reason.contains("thinking") && e.reason.contains("enormous"), "{}", e.reason);
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\"]\n\n[roles.developer]\nthinking = \"high\"\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-override", "{}", e.reason);
    assert!(e.reason.contains("roles.developer sets no model"), "{}", e.reason);
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\"]\n\n[roles.developer]\nmodel = \"\"\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-override", "{}", e.reason);
    assert!(e.reason.contains("roles.developer.model must be a non-empty model id"), "{}", e.reason);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_fallback_chain_is_overridden_key_by_key_and_a_bad_one_is_refused_by_name() {
    let d = workspace("ws-root-fallback");
    std::fs::write(d.join("app/sandbar.project"), GOOD.replace("model = \"deepseek-v4-flash\"", "model = \"deepseek-v4-flash\"\nfallback = [\"repo-a\", \"repo-b\"]")).unwrap();
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\"]\n\n[roles.developer]\nmodel = \"glm-5.4\"\nfallback = [\"deepseek-v4-flash\"]\n").unwrap();
    let lp = load_workspace(&d).unwrap();
    let role = crate::roles::resolve_role(&lp, "developer").unwrap();
    assert_eq!(role.model.as_deref(), Some("glm-5.4"), "the root's model wins");
    assert_eq!(role.fallback, vec!["deepseek-v4-flash"], "the root's chain replaces the included one whole");
    assert_eq!(role.prompt.as_deref(), Some("project developer prompt\n"), "the prompt is the included file's");
    assert_eq!((role.permission.as_deref(), role.agent.as_deref()), (Some("workspace-write"), Some("pi")), "the other keys stay key-per-key");
    assert_eq!(lp.overrides[0].keys, vec!["roles.developer.fallback", "roles.developer.model"]);
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\"]\n\n[roles.developer]\nmodel = \"glm-5.4\"\nfallback = [\"a\", \"b\", \"c\", \"d\"]\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-override", "{}", e.reason);
    assert!(e.reason.contains("roles.developer.fallback") && e.reason.contains("at most 3"), "{}", e.reason);
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\"]\n\n[roles.developer]\nmodel = \"glm-5.4\"\nfallback = [\"a\", \"\"]\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert!(e.reason.contains("roles.developer.fallback") && e.reason.contains("non-empty"), "{}", e.reason);
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\"]\n\n[roles.developer]\nmodel = \"glm-5.4\"\nfallback = \"deepseek-v4-flash\"\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert!(e.reason.contains("roles.developer.fallback") && e.reason.contains("list"), "{}", e.reason);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn the_sessions_table_names_the_bot_role_once_and_an_empty_one_is_refused() {
    let p = parse_project(&format!("{GOOD}\n[sessions]\nrole = \"developer\"\nbot_role = \"nightwatch\"\n")).unwrap();
    assert_eq!(p.sessions.as_ref().and_then(|s| s.bot_role.as_deref()), Some("nightwatch"));
    assert!(parse_project(&format!("{GOOD}\n[sessions]\nrole = \"developer\"\n")).is_ok(), "[sessions] without a bot_role leaves the built-in bot role in force");
    let e = parse_project(&format!("{GOOD}\n[sessions]\nbot_role = \"  \"\n")).unwrap_err();
    assert_eq!(e.check, "project-file-sessions");
    assert!(e.reason.contains("bot_role") && e.reason.contains("empty"), "{}", e.reason);
}

#[test]
fn the_root_file_may_only_set_role_models_and_everything_else_is_refused_by_name() {
    let d = workspace("ws-root-limits");
    for (what, root) in [
        ("roles.developer.permission", "[roles.developer]\nmodel = \"m\"\npermission = \"read-only\"\n"),
        ("roles.developer.prompt", "[roles.developer]\nmodel = \"m\"\nprompt = \"roles/developer.md\"\n"),
        ("roles.developer.agent", "[roles.developer]\nmodel = \"m\"\nagent = \"pi\"\n"),
        ("roles.developer.tools", "[roles.developer]\nmodel = \"m\"\ntools = [\"bash\"]\n"),
        ("verifications", "[[verifications]]\nid = \"tests\"\nrepo = \"app\"\nrun = \"true\"\n"),
        ("repositories", "[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n"),
        ("workflows", "[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n"),
        ("version", "version = 1\n"),
        ("name", "name = \"demo\"\n"),
        ("sessions", "[sessions]\nrole = \"developer\"\n"),
        ("bots", "[bots]\nmax_running_tasks = 1\n"),
        ("history_as_knowledge", "[history_as_knowledge]\nrepo = \"app\"\npath = \"history\"\n"),
    ] {
        std::fs::write(d.join("sandbar.project"), format!("include = [\"app/sandbar.project\"]\n{root}")).unwrap();
        let e = load_workspace(&d).unwrap_err();
        assert_eq!(e.check, "project-override", "{what}: {}", e.reason);
        assert!(e.reason.contains(what), "{what}: {}", e.reason);
        for why in ["untracked", "unreviewed", "narrow checks", "widen a sandbox", "rules that bind everyone"] {
            assert!(e.reason.contains(why), "{what}: {why} is missing from: {}", e.reason);
        }
    }
    for root in ["roles = 1\n", "roles = [\"developer\"]\n", "[roles]\ndeveloper = \"m\"\n"] {
        std::fs::write(d.join("sandbar.project"), format!("include = [\"app/sandbar.project\"]\n{root}")).unwrap();
        let e = load_workspace(&d).unwrap_err();
        assert_eq!(e.check, "project-override", "{root}: {}", e.reason);
    }
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\"]\n\n[roles.ghost]\nmodel = \"m\"\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-override", "{}", e.reason);
    assert!(e.reason.contains("roles.ghost") && e.reason.contains("not declared by the included files") && e.reason.contains("developer"), "{}", e.reason);
    std::fs::write(d.join("sandbar.project"), "include = [\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-file-parse", "{}", e.reason);
    assert!(e.reason.contains("sandbar.project"), "{}", e.reason);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn include_is_an_array_of_at_least_one_path() {
    let d = workspace("ws-include-shape");
    for (root, expected) in [
        ("include = []\n", "names no file"),
        ("include = \"app/sandbar.project\"\n", "it is an array"),
        ("include = [\"app/sandbar.project\", \"\"]\n", "is not a non-empty path"),
        ("include = [\"app/sandbar.project\", 7]\n", "is not a non-empty path"),
        ("include = { file = \"app/sandbar.project\" }\n", "it is an array"),
    ] {
        std::fs::write(d.join("sandbar.project"), root).unwrap();
        let e = load_workspace(&d).unwrap_err();
        assert_eq!(e.check, "project-include", "{root}: {}", e.reason);
        assert!(e.reason.contains(expected), "{root}: {}", e.reason);
    }
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn an_include_entry_is_an_existing_file_inside_the_workspace_in_a_declared_repository_named_once() {
    let d = workspace("ws-include-entries");
    std::fs::write(d.join("docs/other.project"), GOOD).unwrap();
    let outside = d.with_file_name(format!("{}-outside.project", d.file_name().unwrap().to_string_lossy()));
    std::fs::write(&outside, GOOD).unwrap();
    std::os::unix::fs::symlink(&outside, d.join("app/outside.project")).unwrap();
    let escape = format!("../{}", outside.file_name().unwrap().to_string_lossy());
    for (entry, expected) in [
        (escape.as_str(), "outside the workspace"),
        ("app/outside.project", "outside the workspace"),
        ("app/missing.project", "does not exist"),
        ("app/roles", "is not a file"),
        ("docs/other.project", "not a declared repository"),
        ("/etc/passwd", "is an absolute path"),
    ] {
        std::fs::write(d.join("sandbar.project"), format!("include = [\"app/sandbar.project\", {entry:?}]\n")).unwrap();
        let e = load_workspace(&d).unwrap_err();
        assert_eq!(e.check, "project-include", "{entry}: {}", e.reason);
        assert!(e.reason.contains(entry.trim_start_matches("../")) && e.reason.contains(expected), "{entry}: {}", e.reason);
    }
    for (second, spelled) in [("app/sandbar.project", "app/sandbar.project"), ("./app/./sandbar.project", "./app/./sandbar.project"), ("app/../app/sandbar.project", "app/../app/sandbar.project")] {
        std::fs::write(d.join("sandbar.project"), format!("include = [\"app/sandbar.project\", {second:?}]\n")).unwrap();
        let e = load_workspace(&d).unwrap_err();
        assert_eq!(e.check, "project-include", "{second}: {}", e.reason);
        assert!(e.reason.contains("a second time") && e.reason.contains(spelled) && e.reason.contains("already included as \"app/sandbar.project\""), "{second}: {}", e.reason);
    }
    std::fs::write(d.join("loose.project"), "[roles.developer]\nmodel = \"m\"\n").unwrap();
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\", \"loose.project\"]\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-include", "{}", e.reason);
    assert!(e.reason.contains("loose.project") && e.reason.contains("workspace root"), "{}", e.reason);
    std::fs::write(d.join("sandbar.project"), "include = [\"./app/../app/sandbar.project\"]\n").unwrap();
    assert!(load_workspace(&d).is_ok());
    let _ = std::fs::remove_file(&outside);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn only_the_root_file_may_carry_include() {
    let d = workspace("ws-include-chain");
    std::fs::write(d.join("app/chain.project"), "include = [\"sandbar.project\"]\n\n[roles.developer]\nmodel = \"m\"\n").unwrap();
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\", \"app/chain.project\"]\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-include", "{}", e.reason);
    assert!(e.reason.contains("app/chain.project") && e.reason.contains("carries include"), "{}", e.reason);
    std::fs::write(d.join("app/chain.project"), "[[[broken\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-file-parse", "{}", e.reason);
    assert!(e.reason.contains("app/chain.project") && e.reason.contains("not valid TOML"), "{}", e.reason);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn an_include_outside_every_declared_repository_is_refused_by_name() {
    let d = workspace("ws-include-repo");
    let base = |extra: &str| {
        format!("version = 1\nname = \"demo\"\n[[repositories]]\nid = \"app\"\nbranch = \"main\"\nmode = \"fast-forward\"\n{extra}[workflows.quickdev]\ndefinition = \"builtin.quickdev\"\n[roles.developer]\nprompt = \"roles/developer.md\"\nagent = \"pi\"\nmodel = \"deepseek-v4-flash\"\npermission = \"workspace-write\"\n")
    };
    std::fs::write(d.join("app/sandbar.project"), base("")).unwrap();
    std::fs::write(d.join("docs/other.project"), "[roles.developer]\nmodel = \"m\"\n").unwrap();
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\", \"docs/other.project\"]\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-include", "{}", e.reason);
    assert!(e.reason.contains("docs/other.project") && e.reason.contains("\"docs\"") && e.reason.contains("not a declared repository") && e.reason.contains("app"), "{}", e.reason);
    std::fs::write(d.join("app/sandbar.project"), base("[[repositories]]\nid = \"docs\"\nbranch = \"main\"\nmode = \"fast-forward\"\n")).unwrap();
    git(&d.join("docs"), &["init", "-q", "-b", "main"]).unwrap();
    git(&d.join("docs"), &["add", "-A"]).unwrap();
    git(&d.join("docs"), &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]).unwrap();
    let lp = load_workspace(&d).unwrap();
    assert_eq!((lp.repo.as_str(), lp.commit.as_str()), ("app", git(&d.join("app"), &["rev-parse", "HEAD"]).unwrap().as_str()));
    assert_eq!(lp.project.repositories.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec!["app", "docs"]);
    let listed: Vec<(Option<&str>, Vec<String>)> = lp.overrides.iter().map(|o| (o.repo.as_deref(), o.keys.clone())).collect();
    assert_eq!(listed, vec![(Some("docs"), vec!["roles.developer.model".to_owned()]), (None, vec![])]);
    assert_eq!(lp.overrides[0].commit.as_deref(), Some(git(&d.join("docs"), &["rev-parse", "HEAD"]).unwrap().as_str()), "each file records the commit it was read at");
    assert!(lp.overrides[1].file.ends_with("/sandbar.project") && lp.overrides[1].commit.is_none());
    std::fs::write(d.join("docs/other.project"), "[[repositories]]\nid = \"docs\"\nbranch = \"main\"\nmode = \"fast-forward\"\n\n[roles.developer]\nmodel = \"m\"\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-include", "{}", e.reason);
    assert!(e.reason.contains("app/sandbar.project") && e.reason.contains("\"app\"") && e.reason.contains("not a declared repository") && e.reason.contains("docs"), "{}", e.reason);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn includes_merge_key_by_key_and_a_scalar_or_an_array_replaces_the_earlier_one_whole() {
    let d = workspace("ws-merge");
    std::fs::write(
        d.join("app/second.project"),
        "name = \"renamed\"\n\n[workflows.quickdev]\napprove = \"landing\"\n\n[[verifications]]\nid = \"lint\"\nrepo = \"app\"\nrun = \"make lint\"\n\n[roles.developer]\nthinking = \"low\"\n",
    )
    .unwrap();
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\", \"app/second.project\"]\n\n[roles.developer]\nmodel = \"glm-5.4\"\n").unwrap();
    let lp = load_workspace(&d).unwrap();
    assert_eq!(lp.name, "renamed", "a scalar replaces whole");
    assert_eq!(lp.project.verifications.len(), 1, "an array replaces whole: {:?}", lp.project.verifications);
    assert_eq!(lp.project.verifications[0].id, "lint");
    assert_eq!((lp.project.workflows["quickdev"].definition.as_str(), lp.project.workflows["quickdev"].approve.as_deref()), ("builtin.quickdev", Some("landing")), "a table merges key by key");
    let dev = &lp.project.roles["developer"];
    assert_eq!((dev["model"].as_str(), dev["thinking"].as_str(), dev["prompt"].as_str()), (Some("glm-5.4"), Some("low"), Some("roles/developer.md")), "each key keeps what no later file set");
    let strings = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let keys: Vec<(&str, Option<&str>, Vec<String>)> = lp.overrides.iter().map(|o| (o.file.rsplit('/').next().unwrap(), o.repo.as_deref(), o.keys.clone())).collect();
    assert_eq!(lp.overrides[0].commit.as_deref(), Some(git(&d.join("app"), &["rev-parse", "HEAD"]).unwrap().as_str()), "a file in the base file's repository reports that repository's commit too");
    assert_eq!(
        keys,
        vec![
            ("second.project", Some("app"), strings(&["name", "roles.developer.thinking", "verifications", "workflows.quickdev.approve"])),
            ("sandbar.project", None, strings(&["roles.developer.model"])),
        ]
    );
    assert!(!lp.overrides[0].keys.iter().any(|k| k == "workflows" || k == "roles"), "a table is walked to its leaves; an array is one key");
    std::fs::write(d.join("app/second.project"), "name = \"renamed\"\n\n[[verifications]]\nid = \"lint\"\nrepo = \"nowhere\"\nrun = \"make lint\"\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-file-verifications", "{}", e.reason);
    assert!(e.reason.contains("nowhere"), "{}", e.reason);
    std::fs::write(d.join("app/second.project"), "roles = {}\n").unwrap();
    assert_eq!(load_workspace(&d).unwrap().project.roles["developer"]["model"], "glm-5.4");
    std::fs::write(d.join("app/second.project"), "roles = 1\n").unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-override", "{}", e.reason);
    assert!(e.reason.contains("roles.developer is not declared by the included files") && e.reason.contains("none"), "{}", e.reason);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_relative_path_resolves_against_the_file_that_declares_it() {
    let d = workspace("ws-per-file-paths");
    let base = declaring("knowledge");
    std::fs::write(d.join("app/sandbar.project"), base.split("[history_as_knowledge]").next().unwrap()).unwrap();
    let knowledge_head = repository(
        &d,
        "knowledge",
        "models.project",
        "[roles.reviewer]\nprompt = \"roles/reviewer.md\"\nagent = \"pi\"\nmodel = \"deepseek-v4-pro\"\npermission = \"read-only\"\n\n[[knowledges]]\nid = \"design\"\npath = \"design\"\n\n[history_as_knowledge]\npath = \"history\"\n",
    );
    std::fs::create_dir_all(d.join("knowledge/roles")).unwrap();
    std::fs::write(d.join("knowledge/roles/reviewer.md"), "the reviewer's own prompt\n").unwrap();
    std::fs::create_dir_all(d.join("knowledge/design")).unwrap();
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\", \"knowledge/models.project\"]\n\n[roles.developer]\nmodel = \"glm-5.4\"\n").unwrap();
    let lp = load_workspace(&d).unwrap();
    let reviewer = crate::roles::resolve_role(&lp, "reviewer").unwrap();
    assert_eq!(reviewer.prompt.as_deref(), Some("the reviewer's own prompt\n"), "read beside the file that names it, not beside the base file");
    assert_eq!((reviewer.model.as_deref(), reviewer.permission.as_deref()), (Some("deepseek-v4-pro"), Some("read-only")));
    let developer = crate::roles::resolve_role(&lp, "developer").unwrap();
    assert_eq!((developer.prompt.as_deref(), developer.model.as_deref()), (Some("project developer prompt\n"), Some("glm-5.4")));
    assert_eq!(lp.dir_of("roles.reviewer.prompt"), d.join("knowledge").canonicalize().unwrap());
    assert_eq!(lp.dir_of("knowledges"), d.join("knowledge").canonicalize().unwrap(), "`[[knowledges]]` is the knowledge file's, so its paths are relative to it");
    let roots = crate::knowledge::knowledge_roots(&lp).unwrap();
    assert_eq!((roots[0].id.as_str(), roots[0].dir.clone()), ("design", d.join("knowledge/design").canonicalize().unwrap()));
    assert_eq!(lp.history_repo(), "knowledge", "a history location with no repo is the declaring file's repository");
    match crate::knowledge::history_path(&lp) {
        crate::knowledge::HistoryPath::Knowledge { repo, root, dir } => {
            assert_eq!(repo, "knowledge");
            assert_eq!((root, dir), (d.join("knowledge").canonicalize().unwrap(), d.join("knowledge").canonicalize().unwrap().join("history")));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(lp.repo, "app", "the base is the first included file");
    assert_eq!(
        (lp.overrides[0].file.rsplit('/').next().unwrap(), lp.overrides[0].repo.as_deref(), lp.overrides[0].commit.as_deref()),
        ("models.project", Some("knowledge"), Some(knowledge_head.as_str()))
    );
    assert_eq!(
        lp.overrides[0].keys,
        vec!["history_as_knowledge.path", "knowledges", "roles.reviewer.agent", "roles.reviewer.model", "roles.reviewer.permission", "roles.reviewer.prompt"]
    );
    assert_eq!(lp.overrides[1].keys, vec!["roles.developer.model"]);
    std::fs::remove_file(d.join("knowledge/roles/reviewer.md")).unwrap();
    let e = load_workspace(&d).unwrap_err();
    assert_eq!(e.check, "project-file-roles", "{}", e.reason);
    assert!(e.reason.contains("reviewer") && e.reason.contains("knowledge/roles/reviewer.md"), "{}", e.reason);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn the_root_file_may_declare_no_path_of_its_own_and_the_base_keeps_its_prompt_rule() {
    let d = workspace("ws-root-no-paths");
    std::fs::write(d.join("sandbar.project"), "include = [\"app/sandbar.project\"]\n\n[roles.developer]\nmodel = \"glm-5.4\"\n").unwrap();
    let lp = load_workspace(&d).unwrap();
    assert_eq!(lp.dir_of("knowledges"), d.join("app").canonicalize().unwrap(), "the base file's `[[knowledges]]` stays relative to the base file");
    assert_eq!(lp.dir_of("history_as_knowledge.path"), d.join("app").canonicalize().unwrap());
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_workspace_whose_file_names_an_unknown_built_in_loads_with_its_warning() {
    let d = crate::test_dir("ws-unknown-builtin");
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("app/roles")).unwrap();
    git(&d.join("app"), &["init", "-q", "-b", "main"]).unwrap();
    let file = GOOD.replace("builtin.quickdev", "builtin.release-check").replace("run = \"./gate.sh\"", "tool = \"builtin.not-there\"");
    std::fs::write(d.join("app/sandbar.project"), &file).unwrap();
    std::fs::write(d.join("app/roles/developer.md"), "project developer prompt\n").unwrap();
    git(&d.join("app"), &["add", "-A"]).unwrap();
    git(&d.join("app"), &["-c", "user.name=t", "-c", "user.email=t@x", "commit", "-qm", "init"]).unwrap();
    std::os::unix::fs::symlink("app/sandbar.project", d.join("sandbar.project")).unwrap();
    let lp = load_workspace(&d).unwrap();
    assert_eq!(lp.name, "demo", "the project loads: one entry the binary does not have does not refuse the file");
    assert_eq!(lp.warnings(), vec![format!("workflow quickdev: not known to this control plane ({}); needs a newer release", crate::version()), format!("verification tests: not known to this control plane ({}); needs a newer release", crate::version())]);
    assert!(lp.project.workflows["quickdev"].disabled && lp.project.verifications[0].disabled);

    std::fs::remove_dir_all(&d).unwrap();
}
