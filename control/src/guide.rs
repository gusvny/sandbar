#![allow(unreachable_pub)]
use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};

pub use sandbar_agent::guide::{Guide, Topic, UNKNOWN_TOPIC, version_stamp};

pub fn resolve() -> Guide {
    Guide::resolve()
}

pub fn text(guide: &Guide, name: Option<&str>) -> anyhow::Result<String> {
    guide.text(name)
}

pub async fn index_response(State(s): State<Arc<crate::api::ApiState>>) -> Response {
    ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], s.guide.index()).into_response()
}

pub async fn topic_response(State(s): State<Arc<crate::api::ApiState>>, AxumPath(name): AxumPath<String>) -> Response {
    match s.guide.topic(&name) {
        Some(t) => ([(header::CONTENT_TYPE, "text/markdown; charset=utf-8")], t.text).into_response(),
        None => crate::api::err(StatusCode::NOT_FOUND, "guide-topic-unknown", s.guide.unknown_topic(&name)),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use rpi_agent::TextContentOrImage;
    use serde_json::{Value, json};
    use tokio_util::sync::CancellationToken;

    const SECTIONS: [&str; 4] = ["## What it is", "## The one correct way", "## Refusals by name", "## A minimal example"];
    const TOPICS: [&str; 11] = ["bots", "cli", "gateway", "models", "project", "refusals", "roles", "sessions", "tasks", "verifications", "workflows"];

    fn repository() -> &'static Path {
        Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("the control crate sits in the repository")
    }

    fn declared_guide(workspace: &Path) -> Option<PathBuf> {
        let dir = sandbar_agent::guide::declared_user_dir(workspace)?;
        if !dir.join("guide").is_dir() {
            return None;
        }
        Some(std::fs::canonicalize(&dir).unwrap_or(dir))
    }

    fn knowledge_checkout_beside(repository: &Path) -> Option<PathBuf> {
        let beside = repository.parent()?;
        if let Some(dir) = declared_guide(beside) {
            return Some(dir);
        }
        let mut found: Vec<PathBuf> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(beside) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if let Some(dir) = declared_guide(&path) {
                        if !found.contains(&dir) {
                            found.push(dir);
                        }
                    }
                }
            }
        }
        found.sort();
        assert!(
            found.len() <= 1,
            "{} directories beside {} ({}) each declare user documents with a guide/ directory; the guide's text has one home and a test cannot choose between them",
            found.len(),
            repository.display(),
            found.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(", ")
        );
        found.pop()
    }

    fn shipped_guide_in(repository: &Path) -> crate::guide::Guide {
        match knowledge_checkout_beside(repository) {
            Some(dir) => crate::guide::Guide::at(dir),
            None => panic!(
                "the shipped guide's text is not beside {}: neither the directory that holds the repository nor a directory directly inside it carries a sandbar.project that declares [[knowledges]] id = \"user\" with a guide/ directory in it. That is the one place these tests look, in every layout: a task's worktrees sit beside each other in the task's directory, and a verification container mounts the repository at /work/repo with the directory that declares the user documents beside it at /work/<its own name>. An engine that does not mount it there (a release built before that rule) fails here rather than passing: with no such directory nothing was measured, and a test that measured nothing is not a pass",
                repository.display()
            ),
        }
    }

    fn shipped_guide() -> crate::guide::Guide {
        shipped_guide_in(repository())
    }

    fn a_topic(id: &str) -> String {
        format!("---\ntitle: \"{id}\"\ncategory: note\nstatus: final\nupdated: 2026-12-11\ntags: [guide]\n---\n\n# {id}\n\n> The one line of {id}.\n\n## What it is\n\nA page of the guide.\n\n## The one correct way\n\nRead it.\n\n## Refusals by name\n\n| name |\n|---|\n| `guide-topic-unknown` |\n\n## A minimal example\n\n`sandbar guide {id}`.\n")
    }

    fn a_guide(root: &Path) -> crate::guide::Guide {
        let docs = root.join("docs");
        std::fs::create_dir_all(docs.join("guide")).expect("the guide directory of a project with no knowledge checkout");
        for id in ["tasks", "workflows"] {
            std::fs::write(docs.join("guide").join(format!("{id}.md")), a_topic(id)).expect("the topic");
        }
        crate::guide::Guide::at(docs)
    }

    const A_DECLARATION: &str = "version = 1\nname = \"sandbar\"\n\n[[knowledges]]\nid = \"user\"\npath = \"user\"\n";

    fn a_knowledge_checkout(dir: &Path) {
        std::fs::create_dir_all(dir.join("user/guide")).expect("the user documents");
        std::fs::write(dir.join("sandbar.project"), A_DECLARATION).expect("the declaration");
    }

    #[test]
    fn the_tests_read_the_knowledge_checkout_beside_the_repository_and_fail_when_there_is_none() {
        let d = crate::test_dir("guide-discovery");
        let repo = d.join("workspace/sandbar");
        std::fs::create_dir_all(&repo).expect("the repository");
        assert!(knowledge_checkout_beside(&repo).is_none(), "a project with no knowledge checkout beside it has no shipped guide for a test to read");
        let nothing = std::panic::catch_unwind(|| shipped_guide_in(&repo));
        assert!(nothing.is_err(), "no knowledge checkout beside the repository: the content tests fail, they never pass without a verdict");

        let knowledge = d.join("workspace/knowledge");
        a_knowledge_checkout(&knowledge);
        assert_eq!(
            knowledge_checkout_beside(&repo),
            Some(std::fs::canonicalize(knowledge.join("user")).expect("the user documents")),
            "the checkout beside the repository that declares the user documents is the guide's one home"
        );

        let run = d.join("run");
        let worktree = run.join("261211-9hid-sandbar");
        let knowledge_worktree = run.join("261211-9hid-knowledge");
        std::fs::create_dir_all(&worktree).expect("the worktree");
        a_knowledge_checkout(&knowledge_worktree);
        assert_eq!(
            knowledge_checkout_beside(&worktree),
            Some(std::fs::canonicalize(knowledge_worktree.join("user")).expect("the user documents")),
            "a task's worktrees sit in a run directory that carries no declaration of its own; the knowledge worktree beside the repository is the one"
        );

        let second = run.join("261211-9hid-other");
        a_knowledge_checkout(&second);
        let chosen = std::panic::catch_unwind(|| knowledge_checkout_beside(&worktree));
        assert!(chosen.is_err(), "two checkouts that each declare user documents: a test cannot choose between them");

        let work = d.join("work");
        std::fs::create_dir_all(work.join("repo")).expect("the repository under test");
        std::fs::create_dir_all(work.join("run")).expect("the run directory");
        a_knowledge_checkout(&work.join("knowledge"));
        assert_eq!(
            knowledge_checkout_beside(&work.join("repo")),
            Some(std::fs::canonicalize(work.join("knowledge/user")).expect("the user documents")),
            "the runner container mounts the repository at /work/repo and the directory that declares the user documents directly inside /work beside it: the same scan finds the shipped text there"
        );
        std::fs::remove_dir_all(work.join("knowledge/user/guide")).expect("the guide directory of a task that removed it");
        assert!(
            knowledge_checkout_beside(&work.join("repo")).is_none(),
            "a checkout that declares the user documents but carries no guide/ directory is not the shipped guide: the task that removed it is red, never measured against another copy"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_measured_tree_sees_the_one_knowledge_checkout_of_its_own_measuring_and_a_developer_s_worktree_sees_its_own() {
        let d = crate::test_dir("guide-discovery-measured");
        let task = "261211-9hid";
        let task_dir = d.join("run").join(task);
        let worktree = task_dir.join(format!("{task}-sandbar"));
        std::fs::create_dir_all(&worktree).expect("the developer's worktree");
        let knowledge_worktree = task_dir.join(format!("{task}-knowledge"));
        a_knowledge_checkout(&knowledge_worktree);
        let measured = crate::activities::measured::measured_tree_dir(&task_dir, task, "sandbar");
        let measured_knowledge = crate::activities::measured::measured_tree_dir(&task_dir, task, "knowledge");
        std::fs::create_dir_all(&measured).expect("the measured tree of the repository under test");
        a_knowledge_checkout(&measured_knowledge);
        let user_documents = |dir: &Path| Some(std::fs::canonicalize(dir.join("user")).expect("the user documents"));
        assert_eq!(
            knowledge_checkout_beside(&worktree),
            user_documents(&knowledge_worktree),
            "a developer's worktree has the task's knowledge worktree beside it: one checkout, the one every run on a task worktree read"
        );
        assert_eq!(
            knowledge_checkout_beside(&measured),
            user_documents(&measured_knowledge),
            "a measured tree has the measured trees of its own measuring beside it and no developer's worktree: one checkout, the control plane's commit of the user documents, so a test of the suite can choose and reads no worktree a rework round may be editing"
        );
        assert_eq!(measured.parent(), Some(task_dir.join(crate::types::MEASURED_TREES_DIR).as_path()), "the measured trees sit in the task directory's own directory for them, not among the task's worktrees");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_index_lists_every_topic_file_and_each_one_names_its_four_sections() {
        let guide = shipped_guide();
        assert!(
            !guide.dir().starts_with(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")),
            "the guide's text has one home, the project's knowledge checkout, never a fixture under this crate: {}",
            guide.dir().display()
        );
        let mut files: Vec<String> = std::fs::read_dir(guide.topics_dir())
            .expect("the shipped guide's topic directory")
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| {
                let path = entry.path();
                (path.extension().and_then(|x| x.to_str()) == Some("md")).then_some(())?;
                Some(path.file_stem()?.to_str()?.to_owned())
            })
            .collect();
        files.sort();
        assert_eq!(
            files,
            TOPICS.iter().map(|id| (*id).to_owned()).collect::<Vec<String>>(),
            "the shipped guide's topics are these eleven, named here so that one that goes missing is a red rather than a shorter guide"
        );
        let ids: Vec<String> = guide.topics().into_iter().map(|t| t.id).collect();
        assert_eq!(ids, files, "the index and the topic files are the same list");
        let index = guide.index();
        assert!(index.contains(crate::guide::version_stamp()), "the index carries the build's version stamp: {index}");
        for t in guide.topics() {
            assert!(index.contains(&t.id), "the index names {}: {index}", t.id);
            assert!(index.contains(&t.summary), "the index carries the one line of {}: {index}", t.id);
            assert!(
                t.summary.ends_with('.'),
                "the one line of {} is the whole sentence under its title, not its first physical line: {:?}",
                t.id,
                t.summary
            );
            for section in SECTIONS {
                assert!(t.text.contains(section), "the shipped guide's {}.md has no {section}", t.id);
            }
        }
    }

    async fn serve_guide() -> (String, PathBuf, PathBuf, crate::guide::Guide) {
        let root = crate::test_dir("guide-http");
        let data = root.join("data");
        let guide = a_guide(&root);
        let store = crate::store::Store::open(&data.join("home")).expect("a store");
        let no_temporal = temporalio_client::callback_based::CallbackBasedGrpcService {
            callback: Arc::new(|_req| {
                Box::pin(async {
                    Err(temporalio_client::tonic::Status::unimplemented(
                        "Method temporal.api.workflowservice.v1.WorkflowService/GetSystemInfo is unimplemented",
                    ))
                })
            }),
        };
        let connection = temporalio_client::Connection::connect(
            temporalio_client::ConnectionOptions::new(url::Url::parse("http://127.0.0.1:1").expect("the url"))
                .service_override(no_temporal)
                .dns_load_balancing(None)
                .build(),
        )
        .await
        .expect("the connection");
        let state = Arc::new(crate::api::ApiState {
            store,
            events: crate::events::EventLog::new(),
            temporal: temporalio_client::Client::new(connection, temporalio_client::ClientOptions::new("default").build()).expect("the client"),
            gateway_ok: Default::default(),
            version: crate::version(),
            build: "test",
            gateway_proxy: String::new(),
            decided: Default::default(),
            running: Default::default(),
            gateway: crate::gateway::Gateway::new("http://127.0.0.1:1"),
            data_dir: data.join("home"),
            work_cache: Default::default(),
            guide: guide.clone(),
        });
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.expect("a listener");
        let base = format!("http://{}", listener.local_addr().expect("the address"));
        tokio::spawn(async move { axum::serve(listener, crate::api::router(state)).await.expect("the server") });
        (base, root, data, guide)
    }

    #[tokio::test]
    async fn an_unknown_topic_is_refused_by_name_with_the_list() {
        let (base, root, _data, guide) = serve_guide().await;
        let http = reqwest::Client::builder().no_proxy().build().expect("the client");
        let response = http.get(format!("{base}/v1/guide/nope")).send().await.expect("the unknown route");
        assert_eq!(response.status(), reqwest::StatusCode::NOT_FOUND);
        let body = response.text().await.expect("the body");
        let value: Value = serde_json::from_str(&body).expect("json");
        assert_eq!(value["error"], "guide-topic-unknown");
        let message = value["message"].as_str().expect("a message");
        assert!(message.contains("nope"), "{message}");
        for t in guide.topics() {
            assert!(message.contains(&t.id), "the refusal lists {}: {message}", t.id);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn the_cli_prints_what_the_route_answers() {
        let (base, root, _data, guide) = serve_guide().await;
        let http = reqwest::Client::builder().no_proxy().build().expect("the client");
        let response = http.get(format!("{base}/v1/guide")).send().await.expect("the index route");
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(crate::cli::guide::text(&guide, &[]).expect("the CLI index"), response.text().await.expect("the index body"));
        for t in guide.topics() {
            let route = http.get(format!("{base}/v1/guide/{}", t.id)).send().await.expect("the topic route");
            assert_eq!(route.status(), reqwest::StatusCode::OK);
            assert_eq!(crate::cli::guide::text(&guide, &[t.id.clone()]).expect("the CLI topic"), route.text().await.expect("the topic body"));
        }
        let missing = http.get(format!("{base}/v1/guide/nope")).send().await.expect("the unknown route");
        assert_eq!(missing.status(), reqwest::StatusCode::NOT_FOUND);
        let error = crate::cli::guide::text(&guide, &["nope".to_owned()]).expect_err("the CLI refuses an unknown topic");
        assert!(error.to_string().contains("guide-topic-unknown"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn the_guide_tool_refuses_an_unknown_topic_whatever_the_source() {
        let error = crate::cli::guide::run(&["nope".to_owned()]).expect_err("the CLI refuses an unknown topic");
        assert!(error.to_string().contains("guide-topic-unknown"), "{error}");
    }

    async fn call_guide(guide: crate::guide::Guide, args: Value) -> Result<String, String> {
        let tool = sandbar_agent::guide::tool(guide);
        let out = tool.execute("call-1", args, CancellationToken::new(), Arc::new(|_| {})).await.map_err(|e| e.to_string())?;
        Ok(out
            .content
            .iter()
            .filter_map(|c| match c {
                TextContentOrImage::Text(t) => Some(t.text.clone()),
                TextContentOrImage::Image(_) => None,
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }

    #[tokio::test]
    async fn the_guide_tool_answers_the_same_text_as_the_route() {
        let root = crate::test_dir("guide-tool");
        let guide = a_guide(&root);
        assert_eq!(call_guide(guide.clone(), json!({})).await.expect("the index"), crate::guide::text(&guide, None).expect("the index"));
        for t in guide.topics() {
            assert_eq!(call_guide(guide.clone(), json!({"topic": t.id})).await.expect("the topic"), crate::guide::text(&guide, Some(&t.id)).expect("the topic"));
        }
        let error = call_guide(guide.clone(), json!({"topic": "nope"})).await.expect_err("an unknown topic is refused");
        assert!(error.contains("guide-topic-unknown") && error.contains("nope"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn the_guide_is_served_with_no_data_directory_and_no_knowledge_repository_present() {
        let (base, root, data, guide) = serve_guide().await;
        std::fs::remove_dir_all(&data).expect("the data directory is removed");
        assert!(!data.exists(), "this test starts with no data directory");
        let http = reqwest::Client::builder().no_proxy().build().expect("the client");
        let response = http.get(format!("{base}/v1/guide")).send().await.expect("the index route");
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let index = response.text().await.expect("the index body");
        assert!(index.contains(crate::guide::version_stamp()));
        for t in guide.topics() {
            let response = http.get(format!("{base}/v1/guide/{}", t.id)).send().await.expect("the topic route");
            assert_eq!(response.status(), reqwest::StatusCode::OK);
            assert!(!response.text().await.expect("the topic body").is_empty());
        }
        assert!(!data.exists(), "serving the guide made no data directory");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn string_literal(arg: &str, dropped: &mut Vec<String>) -> Option<String> {
        let inner = arg.trim().strip_prefix('"')?.strip_suffix('"')?;
        if inner.is_empty() {
            return None;
        }
        if inner.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            Some(inner.to_owned())
        } else {
            dropped.push(inner.to_owned());
            None
        }
    }

    fn without_test_modules(text: &str) -> String {
        let lines: Vec<&str> = text.lines().collect();
        let mut out = String::new();
        let mut at = 0usize;
        while at < lines.len() {
            let next = lines.get(at + 1).map(|line| line.trim()).unwrap_or("");
            let is_test_module = lines[at].trim() == "#[cfg(test)]" && next.contains("mod ") && next.ends_with('{');
            if is_test_module {
                let module = lines[at + 1];
                let indent = module.len() - module.trim_start().len();
                let mut end = at + 2;
                while end < lines.len() {
                    let line = lines[end];
                    if line.trim() == "}" && line.len() - line.trim_start().len() == indent {
                        break;
                    }
                    end += 1;
                }
                at = end + 1;
                continue;
            }
            out.push_str(lines[at]);
            out.push('\n');
            at += 1;
        }
        out
    }

    fn call_args(text: &str, open: usize) -> Vec<String> {
        let mut depth = 1usize;
        let mut end = text.len();
        for (offset, c) in text[open..].char_indices() {
            if c == '(' {
                depth += 1;
            }
            if c == ')' {
                depth -= 1;
                if depth == 0 {
                    end = open + offset;
                    break;
                }
            }
        }
        let inner = &text[open..end];
        let mut args = Vec::new();
        let mut nested = 0i32;
        let mut start = 0usize;
        for (offset, c) in inner.char_indices() {
            match c {
                '(' | '[' | '{' => nested += 1,
                ')' | ']' | '}' => nested -= 1,
                ',' if nested == 0 => {
                    args.push(inner[start..offset].trim().to_owned());
                    start = offset + 1;
                }
                _ => {}
            }
        }
        args.push(inner[start..].trim().to_owned());
        args
    }

    fn refusal_names_in(dir: &Path, out: &mut BTreeSet<String>, dropped: &mut Vec<String>) {
        let declared = declared_test_modules(dir);
        refusal_names_outside_test_modules(dir, &declared, out, dropped);
    }

    fn module_directory(path: &Path) -> PathBuf {
        if path.file_stem().and_then(|x| x.to_str()) == Some("mod") {
            return path.parent().map(Path::to_path_buf).unwrap_or_default();
        }
        path.with_extension("")
    }

    fn declared_test_modules(src: &Path) -> Vec<(PathBuf, String)> {
        let mut out = Vec::new();
        let mut pending = vec![src.to_path_buf()];
        while let Some(dir) = pending.pop() {
            let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(&dir).expect("a source directory").filter_map(|entry| entry.ok()).map(|entry| entry.path()).collect();
            entries.sort();
            for path in entries {
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                if path.extension().and_then(|x| x.to_str()) != Some("rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).expect("a source file");
                let lines: Vec<&str> = text.lines().collect();
                for pair in lines.windows(2) {
                    if pair[0].trim() != "#[cfg(test)]" {
                        continue;
                    }
                    let declared = pair[1].trim().strip_prefix("mod ").or_else(|| pair[1].trim().strip_prefix("pub mod ")).and_then(|rest| rest.strip_suffix(';'));
                    if let Some(name) = declared.filter(|name| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
                        out.push((module_directory(&path), name.to_owned()));
                    }
                }
            }
        }
        out
    }

    fn is_declared_test_module(path: &Path, declared: &[(PathBuf, String)]) -> bool {
        let Some(stem) = path.file_stem().and_then(|x| x.to_str()) else { return false };
        let Some(parent) = path.parent() else { return false };
        declared.iter().any(|(dir, name)| name == stem && parent.starts_with(dir))
    }

    fn refusal_names_outside_test_modules(dir: &Path, declared: &[(PathBuf, String)], out: &mut BTreeSet<String>, dropped: &mut Vec<String>) {
        let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(dir).expect("a source directory").filter_map(|entry| entry.ok()).map(|entry| entry.path()).collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                refusal_names_outside_test_modules(&path, declared, out, dropped);
                continue;
            }
            if path.extension().and_then(|x| x.to_str()) != Some("rs") {
                continue;
            }
            if is_declared_test_module(&path, declared) {
                continue;
            }
            let text = without_test_modules(&std::fs::read_to_string(&path).expect("a source file"));
            for call in ["refuse(", "err(", "ApiFault::new(", "api_fail!("] {
                let mut from = 0;
                while let Some(at) = text[from..].find(call) {
                    let open = from + at + call.len();
                    let args = call_args(&text, open);
                    let code = if call == "refuse(" { args.first() } else { args.get(1) };
                    if let Some(name) = code.and_then(|c| string_literal(c, dropped)) {
                        out.insert(name);
                    }
                    from = open;
                }
            }
            for marker in ["code: \"", "check: \""] {
                let mut from = 0;
                while let Some(at) = text[from..].find(marker) {
                    let start = from + at + marker.len();
                    if let Some(width) = text[start..].find('"') {
                        out.insert(text[start..start + width].to_owned());
                    }
                    from = start;
                }
            }
            let mut from = 0;
            while let Some(at) = text[from..].find("\"error\"") {
                let after = from + at + "\"error\"".len();
                from = after;
                let rest = text[after..].trim_start();
                let Some(rest) = rest.strip_prefix(':') else { continue };
                let rest = rest.trim_start();
                let Some(quoted) = rest.strip_prefix('"') else { continue };
                let Some(width) = quoted.find('"') else { continue };
                if let Some(name) = string_literal(&format!("\"{}\"", &quoted[..width]), dropped) {
                    out.insert(name);
                }
            }
        }
    }

    fn names_in_refusals_guide(text: &str) -> BTreeSet<String> {
        let section = text.split("## Refusals by name").nth(1).expect("the refusals index section");
        let section = section.split("\n## ").next().unwrap_or(section);
        let mut out = BTreeSet::new();
        for line in section.lines() {
            let line = line.trim();
            if !line.starts_with('|') {
                continue;
            }
            let cell = line.trim_start_matches('|').split('|').next().unwrap_or("").trim();
            if let Some(name) = cell.strip_prefix('`').and_then(|c| c.strip_suffix('`')) {
                out.insert(name.to_owned());
            }
        }
        out
    }

    #[test]
    fn the_refusals_collector_skips_test_modules_and_reports_literals_it_cannot_read() {
        let text = "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn b() {}\n}\nfn c() {}\n";
        let kept = without_test_modules(text);
        assert!(kept.contains("fn a") && kept.contains("fn c"), "{kept}");
        assert!(!kept.contains("fn b"), "{kept}");
        let mut dropped = Vec::new();
        assert_eq!(string_literal("'guide", &mut dropped), None);
        assert_eq!(string_literal("\"task_not_found\"", &mut dropped), None);
        assert_eq!(dropped, vec!["task_not_found".to_owned()]);
        assert_eq!(string_literal("\"task-not-found\"", &mut dropped), Some("task-not-found".to_owned()));

        let d = crate::test_dir("guide-declared-modules");
        std::fs::create_dir_all(d.join("api/rebase")).expect("the directories of the modules a file declares");
        std::fs::write(d.join("api.rs"), "#[cfg(test)]\nmod tests;\n").expect("the declaration");
        std::fs::write(d.join("api/tests.rs"), "fn b() {}\n").expect("the declared module");
        std::fs::write(d.join("api/rebase/tests.rs"), "fn c() {}\n").expect("a module declared inside an inline one");
        std::fs::write(d.join("api/other.rs"), "fn d() {}\n").expect("a module nothing declares as a test");
        let declared = declared_test_modules(&d);
        assert!(is_declared_test_module(&d.join("api/tests.rs"), &declared), "{declared:?}");
        assert!(is_declared_test_module(&d.join("api/rebase/tests.rs"), &declared), "{declared:?}");
        assert!(!is_declared_test_module(&d.join("api/other.rs"), &declared), "{declared:?}");
        assert!(!is_declared_test_module(&d.join("api.rs"), &declared), "{declared:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_shipped_refusals_index_names_every_refusal_the_control_plane_emits_and_no_other() {
        let mut emitted = BTreeSet::new();
        let mut dropped = Vec::new();
        refusal_names_in(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut emitted, &mut dropped);
        assert!(dropped.is_empty(), "these string literals look like refusal names but are outside [a-z0-9-], so the drift test cannot see them: {dropped:?}");
        let shipped = shipped_guide();
        assert!(
            !shipped.dir().starts_with(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")),
            "the drift test reads the project's knowledge checkout, never a fixture under this crate: {}",
            shipped.dir().display()
        );
        let guide = names_in_refusals_guide(&shipped.topic("refusals").expect("the shipped refusals topic").text);
        let missing: Vec<&String> = emitted.difference(&guide).collect();
        let stale: Vec<&String> = guide.difference(&emitted).collect();
        assert!(
            missing.is_empty(),
            "the control plane emits these refusals and the shipped guide's refusals topic ({}/refusals.md) does not name them: {missing:?}",
            shipped.dir().display()
        );
        assert!(
            stale.is_empty(),
            "the shipped guide's refusals topic names these refusals the control plane no longer emits: {stale:?}"
        );
        assert!(emitted.contains("guide-topic-unknown"), "the guide's own refusal is collected too");
        assert!(emitted.contains("file-binary"), "an inline \"error\": \"…\" answer is a refusal too");
    }

    #[test]
    fn the_shipped_guide_says_what_the_bot_prompt_says_about_a_bot_cancelling_its_own_task() {
        let guide = shipped_guide();
        for id in ["tasks", "bots"] {
            let text = guide.topic(id).unwrap_or_else(|| panic!("the shipped {id} topic")).text;
            assert!(text.contains("`bot_action cancel`"), "{id}.md does not say a bot cancels a task it owns from its own session; the rule is written one way, in the guide, the role prompt and the code");
            assert!(text.contains("refused by name"), "{id}.md does not say another's task is refused");
            assert!(text.contains("/v1/agent/tasks"), "{id}.md does not say a round's token reaches /v1/agent/tasks only");
            assert!(!text.contains("still a person's") && !text.contains("people approve, reject, cancel and stop"), "{id}.md still says cancelling is a person's only");
        }
        let refusals = guide.topic("refusals").expect("the shipped refusals topic").text;
        let row = refusals.lines().find(|l| l.starts_with("| `session-token-refused` |")).expect("the session-token-refused row");
        assert!(row.contains("a bot signs and cancels a task it owns through `bot_action` in its own session"), "{row}");
        assert!(!row.contains("only people"), "{row}");
        let prompt = sandbar_agent::prompts::DEFAULT_BOT_PROMPT;
        assert!(prompt.contains("`bot_action cancel` on it") && prompt.contains("not yours to close"), "the role prompt says the same rule");
    }

    #[test]
    fn the_shipped_guide_says_the_bot_stages_what_it_resolved_itself() {
        let guide = shipped_guide();
        let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let refusals = guide.topic("refusals").expect("the shipped refusals topic").text;
        let row = refusals.lines().find(|l| l.starts_with("| `rebase-paths-left` |")).expect("the rebase-paths-left row").to_owned();
        for (id, text) in [
            ("bots", guide.topic("bots").expect("the shipped bots topic").text),
            ("tasks", guide.topic("tasks").expect("the shipped tasks topic").text),
            ("refusals", row.clone()),
        ] {
            let said = flat(&text);
            assert!(said.contains("stage") && said.contains("`git add"), "{id}.md does not say a bot stages what it resolved itself with `git add`; the rule is written one way, in the guide, the role prompt and the code");
            assert!(!said.contains("stage the resolution"), "{id}.md still says staging without saying whose step it is");
        }
        assert!(row.contains("then calls it again"), "the row still says how to get past the refusal: {row}");
        let prompt = sandbar_agent::prompts::DEFAULT_BOT_PROMPT;
        assert!(prompt.contains("stage them yourself with `git add`"), "the role prompt says the same rule");
    }
}
