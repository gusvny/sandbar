use super::*;
use serde_json::json;

#[test]
fn sha256_matches_known_vectors() {
    assert_eq!(sha256_bytes(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    assert_eq!(sha256_bytes(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(sha256_bytes(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"), "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1");
}

fn sha256_bytes(b: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(b);
    h.finish()
}

const USER_PROJECT: &str = "version = 1\nname = \"sandbar\"\n\n[[repositories]]\nid = \"sandbar\"\nbranch = \"main\"\nmode = \"fast-forward\"\n\n[[repositories]]\nid = \"knowledge\"\nbranch = \"main\"\nmode = \"fast-forward\"\n\n[[knowledges]]\nid = \"user\"\npath = \"user\"\n";

#[test]
fn the_release_carries_the_user_documents_the_project_declares() {
    let d = crate::test_dir("release-user-docs");
    let ws = d.join("ws");
    std::fs::create_dir_all(ws.join("knowledge/user/guide")).unwrap();
    std::fs::create_dir_all(ws.join("sandbar")).unwrap();
    std::fs::write(ws.join("sandbar.project"), "include = [\"knowledge/sandbar.project\"]\n").unwrap();
    std::fs::write(ws.join("knowledge/sandbar.project"), USER_PROJECT).unwrap();
    std::fs::write(ws.join("knowledge/user/guide/tasks.md"), "# tasks\n").unwrap();
    let found = declared_user_docs(&ws.join("sandbar")).unwrap().expect("the declared user documents");
    assert_eq!(found, std::fs::canonicalize(ws.join("knowledge/user")).unwrap());
    let out = d.join("staging").join(USER_DOCS);
    copy_tree(&found, &out, "the knowledge user documents").unwrap();
    assert_eq!(std::fs::read_to_string(out.join("guide/tasks.md")).unwrap(), "# tasks\n");

    let linked = d.join("linked");
    std::fs::create_dir_all(linked.join("knowledge/user/guide")).unwrap();
    std::fs::create_dir_all(linked.join("sandbar")).unwrap();
    std::fs::write(linked.join("knowledge/sandbar.project"), USER_PROJECT).unwrap();
    std::fs::write(linked.join("knowledge/user/guide/tasks.md"), "# tasks\n").unwrap();
    std::os::unix::fs::symlink("knowledge/sandbar.project", linked.join("sandbar.project")).unwrap();
    assert_eq!(declared_user_docs(&linked.join("sandbar")).unwrap().expect("the declared user documents"), std::fs::canonicalize(linked.join("knowledge/user")).unwrap());

    let none = declared_user_docs(&d.join("no-workspace")).unwrap();
    assert!(none.is_none(), "a project that declares no user documents is not a project that lost them");

    let gone = d.join("gone");
    std::fs::create_dir_all(gone.join("knowledge")).unwrap();
    std::fs::create_dir_all(gone.join("sandbar")).unwrap();
    std::fs::write(gone.join("sandbar.project"), "include = [\"knowledge/sandbar.project\"]\n").unwrap();
    std::fs::write(gone.join("knowledge/sandbar.project"), USER_PROJECT).unwrap();
    let e = declared_user_docs(&gone.join("sandbar")).unwrap_err().to_string();
    assert!(e.contains("release-user-docs-missing"), "{e}");
    let _ = std::fs::remove_dir_all(d);
}

fn an_index(ids: &[&str]) -> String {
    let mut out = String::from("sandbar guide, build test\n\n");
    for id in ids {
        out.push_str(&format!("{id}  one line about {id}.\n"));
    }
    out.push_str("\nRead one topic with `sandbar guide <topic>`, `GET /v1/guide/<topic>`, or the `guide` tool with {\"topic\": \"<topic>\"}.\n");
    out
}

fn write_docs(docs: &Path, topics: &[(&str, &str)]) {
    std::fs::create_dir_all(docs.join("guide")).unwrap();
    for (id, text) in topics {
        std::fs::write(docs.join("guide").join(format!("{id}.md")), text).unwrap();
    }
}

fn a_served_guide(index: String, topics: Vec<(String, String)>) -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            };
            let _ = stream.set_nonblocking(false);
            let mut request = String::new();
            let mut buf = [0u8; 1024];
            while !request.contains("\r\n\r\n") {
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => request.push_str(&String::from_utf8_lossy(&buf[..n])),
                    Err(_) => break,
                }
            }
            let path = request.split_whitespace().nth(1).unwrap_or("").to_owned();
            let (status, body) = if path == "/v1/guide" {
                (200u16, index.clone())
            } else if let Some(id) = path.strip_prefix("/v1/guide/") {
                match topics.iter().find(|(topic, _)| topic == id) {
                    Some((_, text)) => (200, text.clone()),
                    None => (404, "the topic is unknown".to_owned()),
                }
            } else {
                (404, String::new())
            };
            let _ = write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    port
}

#[test]
fn the_installed_release_serves_every_topic_its_index_lists_from_the_installed_copy() {
    let d = crate::test_dir("release-guide-installed");
    let installed = d.join("releases/1.2.3");
    let declared = d.join("knowledge/user");
    let topics = [("bots", "# bots\n"), ("tasks", "# tasks\n")];
    write_docs(&installed.join(USER_DOCS), &topics);
    write_docs(&declared, &topics);
    let port = a_served_guide(an_index(&["bots", "tasks"]), vec![("bots".to_owned(), "# bots\n".to_owned()), ("tasks".to_owned(), "# tasks\n".to_owned())]);
    let line = installed_guide(port, &installed, Some(&declared)).unwrap();
    assert!(line.contains("2 topic(s)"), "{line}");
    assert!(line.contains(&installed.display().to_string()), "{line}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_release_whose_installed_directory_lost_the_user_documents_is_refused_by_name() {
    let d = crate::test_dir("release-guide-lost");
    let installed = d.join("releases/1.2.3");
    let staging = d.join("releases/.staging-1.2.3");
    let declared = d.join("knowledge/user");
    let topics = [("tasks", "# tasks\n")];
    write_docs(&declared, &topics);
    write_docs(&staging.join(USER_DOCS), &topics);
    std::fs::create_dir_all(&installed).unwrap();
    let port = a_served_guide(an_index(&[]), Vec::new());
    let e = installed_guide(port, &installed, Some(&declared)).unwrap_err().to_string();
    assert!(e.contains("release-user-docs-lost"), "{e}");
    assert!(e.contains(&installed.display().to_string()), "the refusal names the installed directory: {e}");
    assert!(e.contains(&declared.display().to_string()), "the refusal names what the project declares: {e}");
    assert!(!e.contains(&staging.display().to_string()), "the check reads the installed directory, never the staging area: {e}");

    let line = installed_guide(port, &installed, None).unwrap();
    assert!(line.contains("declares no user documents"), "a project that declares none is told apart from one that lost them: {line}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_topic_the_installed_release_does_not_serve_is_refused_by_name() {
    let d = crate::test_dir("release-guide-unserved");
    let installed = d.join("releases/1.2.3");
    let declared = d.join("knowledge/user");
    let topics = [("bots", "# bots\n"), ("tasks", "# tasks\n")];
    write_docs(&installed.join(USER_DOCS), &topics);
    write_docs(&declared, &topics);
    let port = a_served_guide(an_index(&["bots", "tasks"]), vec![("tasks".to_owned(), "# tasks\n".to_owned())]);
    let e = installed_guide(port, &installed, Some(&declared)).unwrap_err().to_string();
    assert!(e.contains("release-guide-unserveable"), "{e}");
    assert!(e.contains("bots"), "{e}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn an_index_that_leaves_an_installed_topic_out_is_refused_by_name() {
    let d = crate::test_dir("release-guide-unlisted");
    let installed = d.join("releases/1.2.3");
    let declared = d.join("knowledge/user");
    let topics = [("bots", "# bots\n"), ("tasks", "# tasks\n")];
    write_docs(&installed.join(USER_DOCS), &topics);
    write_docs(&declared, &topics);
    let port = a_served_guide(an_index(&["tasks"]), vec![("tasks".to_owned(), "# tasks\n".to_owned())]);
    let e = installed_guide(port, &installed, Some(&declared)).unwrap_err().to_string();
    assert!(e.contains("release-guide-unserveable"), "{e}");
    assert!(e.contains("bots"), "{e}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_topic_served_from_somewhere_else_is_refused_by_name() {
    let d = crate::test_dir("release-guide-elsewhere");
    let installed = d.join("releases/1.2.3");
    let declared = d.join("knowledge/user");
    let topics = [("tasks", "# tasks\n")];
    write_docs(&installed.join(USER_DOCS), &topics);
    write_docs(&declared, &topics);
    let port = a_served_guide(an_index(&["tasks"]), vec![("tasks".to_owned(), "# tasks, from the development checkout\n".to_owned())]);
    let e = installed_guide(port, &installed, Some(&declared)).unwrap_err().to_string();
    assert!(e.contains("release-guide-unserveable"), "{e}");
    assert!(e.contains(&installed.join(USER_DOCS).join("guide/tasks.md").display().to_string()), "{e}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn the_index_parser_reads_the_topic_lines_and_nothing_else() {
    assert_eq!(index_topics(&an_index(&["bots", "tasks"])), vec!["bots".to_owned(), "tasks".to_owned()]);
    let spaced = "sandbar guide, build test\n\ntask list  one line about it.\n\nRead one topic with `sandbar guide <topic>`.\n";
    assert_eq!(index_topics(spaced), vec!["task list".to_owned()], "an id is everything before the two spaces that separate it from its one line");
    let empty = "sandbar guide, build test\n\nno guide documents under /nowhere/guide\n\nRead one topic with `sandbar guide <topic>`.\n";
    assert!(index_topics(empty).is_empty(), "{}", index_topics(empty).join(", "));
    assert_eq!(topic_path("tasks"), "/v1/guide/tasks");
    assert_eq!(topic_path("a b"), "/v1/guide/a%20b");
}

fn release_fixture(tag: &str) -> (PathBuf, Paths) {
    let d = crate::test_dir(tag);
    let home = d.join("home");
    std::fs::create_dir_all(home.join("releases")).unwrap();
    (d, Paths { home })
}

fn binary_starts_retried_while_the_file_is_busy(path: &Path, name: &str) -> anyhow::Result<String> {
    for attempt in 0..250 {
        let r = binary_starts(path, name);
        let busy = r.as_ref().err().is_some_and(|e| e.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::ExecutableFileBusy));
        if !busy || attempt == 249 {
            return r;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    unreachable!("the retry loop returns")
}

fn event_tests_retried_while_the_file_is_busy(cache: &BuildCache, ui_dir: &Path) -> anyhow::Result<String> {
    for attempt in 0..250 {
        let r = event_tests(cache, ui_dir);
        let busy = r.as_ref().err().is_some_and(|e| e.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::ExecutableFileBusy));
        if !busy || attempt == 249 {
            return r;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    unreachable!("the retry loop returns")
}

#[test]
fn manifest_detects_a_changed_byte_and_a_missing_file() {
    let (d, _p) = release_fixture("release-manifest-test");
    let dir = d.join("release");
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::write(dir.join("bin/sandbar"), b"binary").unwrap();
    std::fs::write(dir.join(NOTES), b"notes").unwrap();
    let mut m = Manifest::new("1.2.3", "abc", "def", "now");
    m.hash_files(&dir).unwrap();
    assert!(m.files.contains_key("bin/sandbar"));
    assert!(m.files.contains_key(NOTES));
    assert!(!m.files.contains_key(MANIFEST));
    write_manifest(&dir, &m).unwrap();
    assert_eq!(verify_release(&dir).unwrap(), m);

    std::fs::write(dir.join("bin/sandbar"), b"binary!").unwrap();
    let e = verify_release(&dir).unwrap_err().to_string();
    assert!(e.contains("release-hash-mismatch"), "{e}");
    std::fs::write(dir.join("bin/sandbar"), b"binary").unwrap();
    std::fs::remove_file(dir.join(NOTES)).unwrap();
    let e = verify_release(&dir).unwrap_err().to_string();
    assert!(e.contains("release-file-missing"), "{e}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn notes_keep_ticket_lines_and_drop_others() {
    let subjects = vec!["ticket 1: first".to_owned(), "chore: not a ticket".to_owned(), "ticket 2: second".to_owned()];
    let text = notes_text("1.2.3", Some("v1.2.2"), &subjects);
    assert!(text.starts_with("# sandbar 1.2.3\n"));
    assert!(text.contains("ticket 1: first\n"));
    assert!(text.contains("ticket 2: second\n"));
    assert!(!text.contains("chore: not a ticket"));
    assert!(!text.contains("runner image"), "the notes speak of no runner image: {text}");

    let first = notes_text("1.0.0", None, &[]);
    assert!(first.contains("no previous tag"), "{first}");
    assert!(!first.contains("runner image"), "{first}");
}

#[test]
fn a_cut_names_no_image_and_a_release_that_still_does_loads_lists_and_verifies() {
    let (d, p) = release_fixture("release-manifest-image");
    let cut = release_dir(&p, "0.5.0");
    std::fs::create_dir_all(cut.join("bin")).unwrap();
    std::fs::write(cut.join("bin/sandbar"), b"binary").unwrap();
    let manifest = Manifest::new("0.5.0", "abc", "def", "now");
    write_manifest(&cut, &manifest).unwrap();
    let text = std::fs::read_to_string(cut.join(MANIFEST)).unwrap();
    assert!(!text.contains("runner_image_tag"), "a cut's manifest names no image: {text}");
    let release = load_release(&p, "0.5.0").unwrap();
    assert_eq!(release.manifest, manifest);
    assert_eq!(release.manifest.runner_image_tag, None);

    let older = release_dir(&p, "0.4.0");
    std::fs::create_dir_all(older.join("bin")).unwrap();
    std::fs::write(older.join("bin/sandbar"), b"older binary").unwrap();
    std::fs::write(older.join(NOTES), b"# sandbar 0.4.0\n").unwrap();
    std::fs::write(older.join(RUNNER_IMAGE), b"an image tar").unwrap();
    let files = hash_tree(&older).unwrap();
    assert!(files.contains_key(RUNNER_IMAGE), "an older release's manifest lists the image it carries");
    let carried = serde_json::json!({
        "version": "0.4.0",
        "sandbar_commit": "old-sandbar",
        "gateway_commit": "old-gateway",
        "built_at": "then",
        "runner_image_tag": "sandbar-runner:old",
        "project_file_format": PROJECT_FILE_FORMAT,
        "files": files,
    });
    std::fs::write(older.join(MANIFEST), serde_json::to_vec_pretty(&carried).unwrap()).unwrap();
    let release = load_release(&p, "0.4.0").unwrap();
    assert_eq!(release.manifest.runner_image_tag.as_deref(), Some("sandbar-runner:old"), "a release that still names its image keeps it");
    assert_eq!((release.manifest.built_at.as_str(), release.manifest.sandbar_commit.as_str()), ("then", "old-sandbar"), "the columns `release list` prints");
    assert_eq!(verify_release(&older).unwrap(), release.manifest, "the image it lists verifies with the rest");
    assert_eq!(release.verify_binary("sandbar").unwrap(), older.join("bin/sandbar"));
    assert_eq!(release_versions(&p).unwrap(), vec!["0.4.0".to_owned(), "0.5.0".to_owned()]);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn current_is_written_atomically_and_an_unknown_release_is_refused() {
    let (d, p) = release_fixture("release-current-test");
    std::fs::create_dir_all(release_dir(&p, "1.2.3")).unwrap();
    select_release(&p, "1.2.3").unwrap();
    assert_eq!(read_current(&p).unwrap().as_deref(), Some("1.2.3"));
    assert!(!p.releases().join(".current.tmp").exists());
    assert_eq!(std::fs::read_dir(p.releases()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(".current.tmp")).count(), 0);
    let e = select_release(&p, "9.9.9").unwrap_err().to_string();
    assert!(e.contains("release-unknown"), "{e}");
    assert_eq!(read_current(&p).unwrap().as_deref(), Some("1.2.3"), "a refused use leaves the selection alone");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn shortcut_layout_names_the_bundle_the_home_file_and_the_selected_release_icon() {
    let (d, _p) = release_fixture("shortcut-layout");
    let launcher = d.join(APP_LAUNCHER);
    std::fs::write(&launcher, a_mach_o_header()).unwrap();
    let shortcut = Shortcut::new(&d, Some("1.2.3"), &launcher).unwrap();
    assert_eq!(shortcut.root, app_bundle_path(&d));
    assert_eq!(shortcut.home, d);
    assert_eq!(shortcut.info_plist, EXPECTED_PLIST, "the Info.plist keys are unchanged");
    assert_eq!(shortcut.launcher, a_mach_o_header(), "CFBundleExecutable is the launcher binary itself, byte for byte");
    assert_eq!(shortcut.launcher_mode, APP_LAUNCHER_MODE);
    assert_eq!(shortcut.icon, Some(d.join("releases/1.2.3").join(RELEASE_ICON)));
    assert_eq!(shortcut.executable(), d.join("Sandbar.app/Contents/MacOS/sandbar"));
    assert_eq!(shortcut.home_file(), d.join("Sandbar.app/Contents/Resources/sandbar-home"));
    assert_eq!(shortcut.icon_file(), d.join("Sandbar.app/Contents/Resources/sandbar.icns"));
    assert_eq!(Shortcut::new(&d, None, &launcher).unwrap().icon, None, "before any release the bundle carries the embedded icon");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn a_script_is_refused_as_the_bundle_executable() {
    let (d, _p) = release_fixture("shortcut-script");
    let script = d.join("sandbar");
    std::fs::write(&script, "#!/bin/sh\nexec true\n").unwrap();
    let e = Shortcut::new(&d, None, &script).unwrap_err().to_string();
    assert!(e.contains("release-shortcut-launcher-not-mach-o"), "{e}");
    let e = Shortcut::new(&d, None, &d.join("missing")).unwrap_err().to_string();
    assert!(e.contains("cannot read the Sandbar.app executable"), "{e}");
    for (bytes, mach_o) in [(&b"\xce\xfa\xed\xfe"[..], true), (b"\xfe\xed\xfa\xce", true), (b"\xca\xfe\xba\xbe", true), (b"\xbe\xba\xfe\xca", true), (b"#!/bin/sh", false), (b"", false), (b"\xcf\xfa\xed", false)] {
        assert_eq!(is_mach_o(bytes), mach_o, "{bytes:?}");
    }
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn the_launcher_binary_comes_from_the_selected_release_or_this_sandbar() {
    let (d, p) = release_fixture("shortcut-launcher-lookup");
    std::fs::create_dir_all(release_dir(&p, "1.2.3").join("bin")).unwrap();
    let carried = release_dir(&p, "1.2.3").join("bin").join(APP_LAUNCHER);
    std::fs::write(&carried, a_mach_o_header()).unwrap();
    assert_eq!(launcher_binary(&p, Some("1.2.3")).unwrap(), carried);
    let e = launcher_binary(&p, Some("9.9.9")).unwrap_err().to_string();
    assert!(e.contains("release-shortcut-launcher-missing"), "a release without the launcher, and no sandbar-app beside the running binary: {e}");
    assert!(e.contains("sandbar release shortcut"), "{e}");
    let _ = std::fs::remove_dir_all(d);
}

#[cfg(target_os = "macos")]
#[test]
fn use_writes_a_signed_bundle_whose_executable_is_the_release_s_launcher() {
    let (d, p) = release_fixture("release-use-shortcut");
    let release = release_dir(&p, "1.2.3");
    std::fs::create_dir_all(release.join("bin")).unwrap();
    std::fs::write(release.join(RELEASE_ICON), b"release icon").unwrap();
    std::fs::write(release.join("bin").join(APP_LAUNCHER), a_real_mach_o()).unwrap();
    let mut manifest = Manifest::new("1.2.3", "sandbar-commit", "gateway-commit", "now");
    manifest.hash_files(&release).unwrap();
    write_manifest(&release, &manifest).unwrap();
    let identity = sign_tests::shared_identity();
    use_release_at(&p, "1.2.3", identity).unwrap();
    assert_eq!(read_current(&p).unwrap().as_deref(), Some("1.2.3"));
    assert!(sign::signed_as(&release.join("bin").join(APP_LAUNCHER), APP_IDENTIFIER, identity), "the release's own launcher carries the identity before it is copied");
    verify_release(&release).unwrap();
    let bundle = app_bundle_path(&p.home);
    assert_eq!(std::fs::read_to_string(bundle.join("Contents/Info.plist")).unwrap(), EXPECTED_PLIST, "the Info.plist keys are unchanged");
    assert_eq!(std::fs::read(bundle.join("Contents/Resources").join(APP_BUNDLE_ICON)).unwrap(), b"release icon", "the selected release's icon is copied");
    assert_eq!(std::fs::read(bundle.join("Contents/Resources").join(APP_HOME_FILE)).unwrap(), p.home.to_string_lossy().as_bytes(), "the bundle tells its launcher the data directory");
    let launcher = bundle.join("Contents/MacOS").join(APP_BUNDLE_EXECUTABLE);
    let signed = std::fs::read(&launcher).unwrap();
    assert!(is_mach_o(&signed) && signed.len() > 40000, "the release's launcher is the executable, signed in place: {} bytes", signed.len());
    assert_eq!(sign::designated_requirement(&launcher, &identity.signing).unwrap(), format!("identifier \"{APP_IDENTIFIER}\" and certificate leaf = H\"{}\"", identity.sha1.to_lowercase()), "the executable itself carries the identity");
    assert_eq!(std::fs::metadata(&launcher).unwrap().permissions().mode() & 0o777, APP_LAUNCHER_MODE);
    assert!(bundle.join("Contents/_CodeSignature/CodeResources").is_file(), "the bundle is signed");
    assert_no_staging_leftover(&p);
    sign::verify(&bundle, &identity.signing).unwrap();
    assert_eq!(sign::designated_requirement(&bundle, &identity.signing).unwrap(), format!("identifier \"{APP_IDENTIFIER}\" and certificate leaf = H\"{}\"", identity.sha1.to_lowercase()));
    let _ = std::fs::remove_dir_all(d);
}

#[cfg(target_os = "macos")]
#[test]
fn the_designated_requirement_is_stable_across_two_builds_signed_with_the_same_certificate() {
    let identity = sign_tests::shared_identity();
    let mut requirements = Vec::new();
    for tag in ["shortcut-stable-a", "shortcut-stable-b"] {
        let (d, p) = release_fixture(tag);
        let launcher = d.join(APP_LAUNCHER);
        std::fs::write(&launcher, a_real_mach_o()).unwrap();
        let bundle = write_shortcut_from(&p, None, &launcher, identity).unwrap();
        sign::verify(&bundle, &identity.signing).unwrap();
        requirements.push(sign::designated_requirement(&bundle, &identity.signing).unwrap());
        assert_no_staging_leftover(&p);
        let _ = std::fs::remove_dir_all(d);
    }
    assert_eq!(requirements[0], requirements[1], "two bundles signed with one certificate answer with one requirement");
    assert!(requirements[0].contains("certificate leaf = H\""), "{}", requirements[0]);

    let other = sign_tests::another_identity("shortcut-stable-other");
    let (d, p) = release_fixture("shortcut-stable-c");
    let launcher = d.join(APP_LAUNCHER);
    std::fs::write(&launcher, a_real_mach_o()).unwrap();
    let bundle = write_shortcut_from(&p, None, &launcher, &other).unwrap();
    let third = sign::designated_requirement(&bundle, &other.signing).unwrap();
    assert_ne!(requirements[0], third, "the requirement is anchored on the certificate leaf, so another certificate gives another requirement");
    let _ = std::fs::remove_dir_all(d);
}

#[cfg(target_os = "macos")]
#[test]
fn a_refresh_replaces_an_unsigned_bundle_with_a_signed_one() {
    let (d, p) = release_fixture("shortcut-refresh");
    let launcher = d.join(APP_LAUNCHER);
    std::fs::write(&launcher, a_real_mach_o()).unwrap();
    let identity = sign_tests::shared_identity();
    let bundle = app_bundle_path(&p.home);
    std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
    std::fs::write(bundle.join("Contents/MacOS/sandbar"), "#!/bin/sh\n").unwrap();
    std::fs::write(bundle.join("Contents/Info.plist"), "old").unwrap();
    write_shortcut_from(&p, Some("1.2.3"), &launcher, identity).unwrap();
    assert_eq!(std::fs::read_to_string(bundle.join("Contents/Info.plist")).unwrap(), EXPECTED_PLIST);
    assert!(is_mach_o(&std::fs::read(bundle.join("Contents/MacOS/sandbar")).unwrap()), "the script is gone and the Mach-O is in its place");
    sign::verify(&bundle, &identity.signing).unwrap();
    assert_no_staging_leftover(&p);
    let _ = std::fs::remove_dir_all(d);
}

#[cfg(target_os = "macos")]
#[test]
fn without_an_identity_no_bundle_is_written() {
    let (d, p) = release_fixture("shortcut-refused");
    let release = release_dir(&p, "1.2.3");
    std::fs::create_dir_all(release.join("bin")).unwrap();
    std::fs::write(release.join("bin").join(APP_LAUNCHER), a_real_mach_o()).unwrap();
    std::fs::create_dir_all(app_bundle_path(&p.home).join("Contents/MacOS")).unwrap();
    std::fs::write(app_bundle_path(&p.home).join("Contents/MacOS/sandbar"), "the old bundle").unwrap();
    let sealed = sign_tests::sealed_signing("shortcut-refused");
    let e = write_signed_shortcut_at(&p, Some("1.2.3"), &sealed).unwrap_err().to_string();
    assert!(e.contains("Sandbar.app is not signed") && e.contains("security list-keychains"), "{e}");
    assert_eq!(read_current(&p).unwrap(), None, "nothing was selected on the way");
    assert_eq!(std::fs::read_to_string(app_bundle_path(&p.home).join("Contents/MacOS/sandbar")).unwrap(), "the old bundle", "the bundle in place is left as it was");
    assert_no_staging_leftover(&p);
    assert!(!p.home.join(sign::SIGNING_DIR).exists(), "the data directory's own signing directory was not made either");
    let _ = std::fs::remove_dir_all(d);
}

#[cfg(target_os = "macos")]
fn assert_no_staging_leftover(p: &Paths) {
    let leftovers: Vec<String> = std::fs::read_dir(&p.home).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(".Sandbar.app")).collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

fn a_mach_o_header() -> Vec<u8> {
    let mut bytes = vec![0xcf, 0xfa, 0xed, 0xfe];
    bytes.extend([0u8; 60]);
    bytes
}

#[cfg(target_os = "macos")]
fn a_real_mach_o() -> Vec<u8> {
    std::fs::read("/usr/bin/true").expect("a Mach-O of this host to sign")
}

const EXPECTED_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>sandbar</string>
    <key>CFBundleDisplayName</key>
    <string>sandbar</string>
    <key>CFBundleIdentifier</key>
    <string>dev.sandbar.app</string>
    <key>CFBundleExecutable</key>
    <string>sandbar</string>
    <key>CFBundleIconFile</key>
    <string>sandbar</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>LSMinimumSystemVersion</key>
    <string>12.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
"#;
fn a_repo_with_one_commit(tag: &str) -> (PathBuf, PathBuf, String) {
    let d = crate::test_dir(tag);
    let repo = d.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_AUTHOR_NAME", "sandbar test")
            .env("GIT_AUTHOR_EMAIL", "test@sandbar.invalid")
            .env("GIT_COMMITTER_NAME", "sandbar test")
            .env("GIT_COMMITTER_EMAIL", "test@sandbar.invalid")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q"]);
    std::fs::write(repo.join("README.md"), "a tree\n").unwrap();
    git(&["add", "README.md"]);
    git(&["commit", "-q", "-m", "the first commit"]);
    let head = super::git(&repo, &["rev-parse", "HEAD"]).unwrap().trim().to_owned();
    (d, repo, head)
}

fn a_home(tag: &str) -> (PathBuf, PathBuf) {
    let d = crate::test_dir(tag);
    let home = d.join("home");
    std::fs::create_dir_all(&home).unwrap();
    (d, home)
}

#[test]
fn a_cut_refuses_a_tree_without_a_green_verify_record() {
    let (d, repo, head) = a_repo_with_one_commit("release-record-missing");
    let (_dh, home) = a_home("release-record-missing-home");
    let tree = tree_of(&repo, &head).unwrap();
    let e = verified_tree(&home, &repo, &head, "v1.2.3").unwrap_err().to_string();
    assert!(e.contains("release-unverified"), "{e}");
    assert!(e.contains(&head), "the refusal names the commit: {e}");
    assert!(e.contains(&tree), "the refusal names the tree: {e}");
    assert!(e.contains("--gate"), "the refusal says how to run the gate once: {e}");
    let _ = std::fs::remove_dir_all(d);
    let _ = std::fs::remove_dir_all(_dh);
}

#[test]
fn only_a_green_row_on_that_tree_from_the_landing_gate_is_trusted() {
    let (d, repo, head) = a_repo_with_one_commit("release-record-ledger");
    let (dh, home) = a_home("release-record-ledger-home");
    let tree = tree_of(&repo, &head).unwrap();
    let store = Store::open(&home).unwrap();
    let red = store.start_activity("261204-test", "verify:control-tests", Some(1)).unwrap();
    store.finish_activity(red, 3.0, "red", None, None).unwrap();
    store.set_activity_result(red, &json!({"verdict": "red", "item": GATE_ITEM, "repo": GATE_REPO, "tree": tree, "run_id": "r1"})).unwrap();
    assert!(verified_tree(&home, &repo, &head, "v1.2.3").is_err(), "a red row for the right tree is no evidence");

    let elsewhere = store.start_activity("261204-other", "verify:control-tests", Some(1)).unwrap();
    store.finish_activity(elsewhere, 3.0, "green", None, None).unwrap();
    store.set_activity_result(elsewhere, &json!({"verdict": "green", "item": GATE_ITEM, "repo": GATE_REPO, "tree": format!("{tree}0"), "run_id": "r2"})).unwrap();
    assert!(verified_tree(&home, &repo, &head, "v1.2.3").is_err(), "a green row for another tree is no evidence");

    let green = store.start_activity("261204-test", "verify:control-tests", Some(2)).unwrap();
    store.finish_activity(green, 86.0, "green", None, None).unwrap();
    store.set_activity_result(green, &json!({"verdict": "green", "item": GATE_ITEM, "repo": GATE_REPO, "tree": tree, "run_id": "r3"})).unwrap();
    let record = verified_tree(&home, &repo, &head, "v1.2.3").unwrap();
    assert_eq!(record.tree, tree);
    assert_eq!(record.item, GATE_ITEM);
    assert_eq!(record.repo, GATE_REPO);
    assert!(record.source.contains("landing gate"), "{}", record.source);
    assert!(record.source.contains("261204-test"), "the source names the landed task: {}", record.source);
    let _ = std::fs::remove_dir_all(d);
    let _ = std::fs::remove_dir_all(dh);
}

#[test]
fn the_tags_own_record_covers_a_tree_landed_without_checks() {
    let (d, repo, head) = a_repo_with_one_commit("release-record-tag");
    let (dh, home) = a_home("release-record-tag-home");
    let p = Paths { home: home.clone() };
    let tree = tree_of(&repo, &head).unwrap();
    let record = TagRecord {
        tag: "v1.2.3".to_owned(),
        version: "1.2.3".to_owned(),
        commit: head.clone(),
        tree: tree.clone(),
        at: paths::now(),
        verdict: "green".to_owned(),
        item: GATE_ITEM.to_owned(),
        repo: GATE_REPO.to_owned(),
        source: "gate".to_owned(),
        gate_elapsed_s: Some(42.0),
        smoke: None,
    };

    write_tag_record(&p, &TagRecord { verdict: "red".to_owned(), ..record.clone() }).unwrap();
    assert!(verified_tree(&home, &repo, &head, "v1.2.3").is_err());
    write_tag_record(&p, &TagRecord { tree: format!("{tree}0"), ..record.clone() }).unwrap();
    assert!(verified_tree(&home, &repo, &head, "v1.2.3").is_err());

    write_tag_record(&p, &record).unwrap();
    let trusted = verified_tree(&home, &repo, &head, "v1.2.3").unwrap();
    assert_eq!(trusted.tree, tree);
    assert!(trusted.source.contains("the tag's own record"), "{}", trusted.source);
    assert!(trusted.source.contains("42"), "the record says how long the gate took: {}", trusted.source);
    assert!(verified_tree(&home, &repo, &head, "v9.9.9").is_err());
    let _ = std::fs::remove_dir_all(d);
    let _ = std::fs::remove_dir_all(dh);
}

#[test]
fn the_cache_lives_under_the_data_directory_and_is_keyed_by_the_toolchain() {
    let (d, home) = a_home("release-cache-key");
    let cache = build_cache(&home).unwrap();
    assert_eq!(cache.key, toolchain_key().unwrap(), "the key is this toolchain's");
    assert_eq!(cache.key.len(), 16);
    assert_eq!(cache.root, home.join("cache").join("release").join(&cache.key));
    assert_eq!(cache.target("sandbar"), cache.root.join("sandbar/target"));
    assert_eq!(cache.ui_target(), cache.root.join("ui/target"));
    assert_eq!(cache.target("gateway"), cache.root.join("gateway/target"));
    assert_eq!(cache.checkout(), cache.root.join("src/sandbar"));
    assert_ne!(cache_key_for("rustc 1.97.1\ncargo 1.97.1"), cache_key_for("rustc 1.98.0\ncargo 1.98.0"));
    assert_eq!(cache_key_for("the same toolchain"), cache_key_for("the same toolchain\n"));
    let _ = std::fs::remove_dir_all(d);
}

fn build_in(dir: &Path, target: &Path) -> String {
    let out = Command::new("cargo").args(["build", "--release"]).current_dir(dir).env("CARGO_TARGET_DIR", target).output().unwrap();
    assert!(out.status.success(), "cargo build failed in {}: {}", dir.display(), String::from_utf8_lossy(&out.stderr));
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

#[test]
fn a_second_build_in_the_cut_cache_compiles_nothing() {
    let (d, home) = a_home("release-cache-reuse");
    let cache = build_cache(&home).unwrap();
    let src = d.join("crate");
    std::fs::create_dir_all(src.join("src")).unwrap();
    std::fs::write(src.join("Cargo.toml"), "[package]\nname = \"cut-cache-probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\npath = \"src/lib.rs\"\n").unwrap();
    std::fs::write(src.join("src/lib.rs"), "pub fn answer() -> u32 { 42 }\n").unwrap();
    let target = cache.target("sandbar");

    let first = build_in(&src, &target);
    assert!(first.contains("Compiling cut-cache-probe"), "the first build compiles the crate: {first}");
    assert!(target.join("release").is_dir(), "the cache holds the build");

    let second = build_in(&src, &target);
    assert!(!second.contains("Compiling "), "the second build compiled something again instead of using the cache: {second}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn the_phase_lines_name_the_phase_and_the_elapsed_seconds() {
    assert_eq!(phase_line(Phase::Checkout, 0), "[release] checkout 0s");
    assert_eq!(phase_line(Phase::Build, 62), "[release] build 62s");
    assert_eq!(phase_line(Phase::Package, 96), "[release] package 96s");
    assert_eq!(phase_line(Phase::Smoke, 101), "[release] smoke 101s");
    let clock = CutClock::start();
    assert!(clock.seconds() < 600, "a clock that just started is near zero");
}

fn write_script(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn a_binary_starts_when_it_prints_a_version_or_reaches_its_own_usage() {
    let d = crate::test_dir("release-smoke-binary");
    std::fs::create_dir_all(&d).unwrap();
    let version = write_script(&d, "sandbar", "#!/bin/sh\nprintf 'sandbar 1.2.3\\n'\n");
    assert_eq!(binary_starts_retried_while_the_file_is_busy(&version, "sandbar").unwrap(), "sandbar 1.2.3");
    let usage = write_script(&d, "sandbar-ui", "#!/bin/sh\nprintf 'unknown argument \"--version\"; usage: sandbar-ui [--api]\\n' >&2\nexit 2\n");
    let line = binary_starts_retried_while_the_file_is_busy(&usage, "sandbar-ui").unwrap();
    assert!(line.contains("started") && line.contains("no --version flag"), "{line}");
    let broken = write_script(&d, "sandbar-gateway", "#!/bin/sh\nexit 1\n");
    let e = binary_starts_retried_while_the_file_is_busy(&broken, "sandbar-gateway").unwrap_err().to_string();
    assert!(e.contains("release-smoke-failed"), "{e}");
    let missing = binary_starts(&d.join("nothing-here"), "sandbar");
    assert!(missing.unwrap_err().to_string().contains("release-smoke-failed"));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn the_api_check_asks_loopback_for_the_status_and_the_model_catalogue() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut s, _) = listener.accept().unwrap();
            let mut request = String::new();
            let mut buf = [0u8; 1024];
            while !request.contains("\r\n\r\n") {
                match s.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => request.push_str(&String::from_utf8_lossy(&buf[..n])),
                    Err(_) => break,
                }
            }
            let body = if request.starts_with("GET /v1/status") { r#"{"sandbar":"0.0.0"}"# } else { r#"{"models":[{"id":"m1"},{"id":"m2"}]}"# };
            write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        }
    });
    let status = status_or_none(port).expect("the status answers");
    assert_eq!(status.get("sandbar").and_then(Value::as_str), Some("0.0.0"));
    assert_eq!(catalogue(port).unwrap(), 2);
    assert!(status_or_none({ let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap(); l.local_addr().unwrap().port() }).is_none());
    server.join().unwrap();
}

#[test]
fn the_event_tests_are_skipped_with_a_sentence_or_run_from_the_cached_release_build() {
    let (d, home) = a_home("release-smoke-events");
    let cache = build_cache(&home).unwrap();
    let line = event_tests(&cache, &d).unwrap();
    assert!(line.starts_with("ui-events: skipped:"), "{line}");
    assert!(line.contains("no release-mode event-test binary"), "{line}");

    let deps = cache.ui_target().join("release/deps");
    std::fs::create_dir_all(&deps).unwrap();
    write_script(&deps, "real_events-deadbeef", "#!/bin/sh\nprintf 'running 1 test\\ntest result: ok. 1 passed; 0 failed; 0 ignored\\n'\n");
    let line = event_tests_retried_while_the_file_is_busy(&cache, &d).unwrap();
    assert!(line.contains("ui-events: test result: ok. 1 passed"), "{line}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn the_event_tests_wait_for_a_binary_the_kernel_still_reports_as_busy() {
    let (d, home) = a_home("release-smoke-events-busy");
    let cache = build_cache(&home).unwrap();
    let deps = cache.ui_target().join("release/deps");
    std::fs::create_dir_all(&deps).unwrap();
    let binary = write_script(&deps, "real_events-deadbeef", "#!/bin/sh\nprintf 'running 1 test\\ntest result: ok. 1 passed; 0 failed; 0 ignored\\n'\n");
    let open = std::fs::OpenOptions::new().write(true).open(&binary).unwrap();
    let holder = std::thread::spawn(move || {
        let _open = open;
        std::thread::sleep(std::time::Duration::from_millis(300));
    });
    let line = event_tests_retried_while_the_file_is_busy(&cache, &d).unwrap();
    holder.join().unwrap();
    assert!(line.contains("ui-events: test result: ok. 1 passed"), "once the writer let go, the binary ran: {line}");
    let _ = std::fs::remove_dir_all(d);
}

#[cfg(target_os = "macos")]
fn release_with_manifest(tag: &str, names: &[&str]) -> (PathBuf, Paths, Release, Vec<u8>) {
    let (d, p) = release_fixture(tag);
    let dir = release_dir(&p, "1.2.3");
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    for name in names {
        std::fs::copy("/usr/bin/true", dir.join("bin").join(name)).unwrap();
    }
    let mut manifest = Manifest::new("1.2.3", "sandbar-commit", "gateway-commit", "now");
    manifest.hash_files(&dir).unwrap();
    write_manifest(&dir, &manifest).unwrap();
    let unsigned = std::fs::read(dir.join(MANIFEST)).unwrap();
    let release = load_release(&p, "1.2.3").unwrap();
    (d, p, release, unsigned)
}

#[cfg(target_os = "macos")]
#[test]
fn an_installed_release_is_signed_in_place_and_its_manifest_pins_the_signed_bytes_once() {
    let identity = sign_tests::shared_identity();
    let (d, p, release, unsigned) = release_with_manifest("release-sign-binaries", &["sandbar", "sandbar-ui", "sandbar-gateway", APP_LAUNCHER, "temporal"]);
    let temporal = sha256_file(&release.binary("temporal")).unwrap();
    assert_eq!(
        sign_release(&release, identity).unwrap(),
        ["signed bin/sandbar as dev.sandbar.cli", "signed bin/sandbar-ui as dev.sandbar.ui", "signed bin/sandbar-app as dev.sandbar.app", "signed bin/sandbar-gateway as dev.sandbar.gateway"]
    );
    for binary in &BINARIES {
        let path = release.binary(binary.name);
        assert!(sign::signed_as(&path, binary.identifier, identity), "{} carries its requirement", binary.name);
        assert_eq!(sign::designated_requirement(&path, &identity.signing).unwrap(), sign::requirement_for(binary.identifier, identity));
    }
    assert_eq!(sha256_file(&release.binary("temporal")).unwrap(), temporal, "the third-party binary is not sandbar's to sign");
    verify_release(&release.dir).unwrap();
    let pinned = std::fs::read(release.dir.join(MANIFEST)).unwrap();
    assert_ne!(pinned, unsigned, "the manifest pins the signed bytes");

    let release = load_release(&p, "1.2.3").unwrap();
    assert_eq!(sign_release(&release, identity).unwrap(), Vec::<String>::new(), "a second run signs nothing");
    assert_eq!(std::fs::read(release.dir.join(MANIFEST)).unwrap(), pinned, "and rewrites nothing");

    std::fs::write(release.dir.join(MANIFEST), &unsigned).unwrap();
    assert!(load_release(&p, "1.2.3").unwrap().verify_binary("sandbar").is_err(), "a run that stopped before the manifest was rewritten leaves it stale");
    let release = load_release(&p, "1.2.3").unwrap();
    assert_eq!(sign_release(&release, identity).unwrap(), Vec::<String>::new(), "the next run signs nothing twice");
    assert_eq!(std::fs::read(release.dir.join(MANIFEST)).unwrap(), pinned, "and repins what it signed before");
    verify_release(&release.dir).unwrap();

    let mut tampered = a_real_mach_o();
    tampered.push(0);
    std::fs::write(release.binary("sandbar-ui"), tampered).unwrap();
    let e = sign_release(&release, identity).unwrap_err().to_string();
    assert!(e.contains("release-hash-mismatch"), "sandbar does not sign a binary it cannot vouch for: {e}");
    assert_eq!(std::fs::read(release.dir.join(MANIFEST)).unwrap(), pinned, "the manifest is left as it was");
    assert!(sign::signed_as(&release.binary("sandbar"), CLI_IDENTIFIER, identity), "nor is a signed binary touched");
    let _ = std::fs::remove_dir_all(d);
}

#[cfg(target_os = "macos")]
#[test]
fn a_release_without_a_binary_signs_the_rest_and_one_sandbar_cannot_vouch_for_is_refused() {
    let identity = sign_tests::shared_identity();
    let (d, _, release, _) = release_with_manifest("release-sign-partial", &["sandbar", APP_LAUNCHER]);
    assert_eq!(sign_release(&release, identity).unwrap(), ["signed bin/sandbar as dev.sandbar.cli", "signed bin/sandbar-app as dev.sandbar.app"], "a binary the release does not carry is skipped");
    verify_release(&release.dir).unwrap();
    let _ = std::fs::remove_dir_all(d);

    let (d, _, mut release, _) = release_with_manifest("release-sign-unlisted", &["sandbar"]);
    release.manifest.files.remove("bin/sandbar");
    write_manifest(&release.dir, &release.manifest).unwrap();
    let e = sign_release(&release, identity).unwrap_err().to_string();
    assert!(e.contains("release-invalid") && e.contains("bin/sandbar is not listed"), "a binary the manifest does not pin is not signed: {e}");
    assert!(!sign::signed_as(&release.binary("sandbar"), CLI_IDENTIFIER, identity), "nothing was signed");
    let _ = std::fs::remove_dir_all(d);
}

#[cfg(target_os = "macos")]
#[test]
fn use_refuses_a_release_it_cannot_vouch_for_and_changes_nothing() {
    let (d, p) = release_fixture("release-use-refused");
    let release = release_dir(&p, "1.2.3");
    std::fs::create_dir_all(release.join("bin")).unwrap();
    std::fs::write(release.join("bin").join(APP_LAUNCHER), a_real_mach_o()).unwrap();
    let identity = sign_tests::shared_identity();
    let e = use_release_at(&p, "1.2.3", identity).unwrap_err().to_string();
    assert!(e.contains("release-manifest-missing"), "no manifest, nothing sandbar can vouch for: {e}");
    assert_eq!(read_current(&p).unwrap(), None, "nothing was selected");
    assert!(!app_bundle_path(&p.home).exists(), "no bundle was written");
    let _ = std::fs::remove_dir_all(d);
}
