use super::*;

pub fn cut(a: &Args) -> anyhow::Result<()> {
    a.check(&["version", "gateway-repo", "gate"], &["version"])?;
    let version = a.value("version").context("--version is required")?.to_owned();
    parse_version(&version)?;
    let clock = CutClock::start();
    let cwd = std::env::current_dir().context("cannot read the current directory")?;
    let root = PathBuf::from(git(&cwd, &["rev-parse", "--show-toplevel"])?.trim());
    let tag = format!("v{version}");

    let branch = git(&root, &["symbolic-ref", "-q", "--short", "HEAD"]).unwrap_or_default();
    if branch.trim() != "main" {
        bail!("release-not-on-main: the sandbar checkout {} is on {:?}, not main", root.display(), branch.trim());
    }
    let dirty = git(&root, &["status", "--porcelain"])?;
    if !dirty.trim().is_empty() {
        bail!("release-worktree-dirty: the sandbar checkout {} has uncommitted changes; commit or stash them first", root.display());
    }
    if tag_exists(&root, &tag)? {
        bail!("release-tag-exists: git tag {tag} already exists in {}", root.display());
    }

    let p = Paths::new()?;
    let releases = p.releases();
    std::fs::create_dir_all(&releases).with_context(|| format!("cannot create {}", releases.display()))?;
    let target = releases.join(&version);
    if target.exists() {
        bail!("release-exists: release {version} already exists at {}", target.display());
    }

    let gateway_repo = match a.value("gateway-repo") {
        Some(v) => {
            let g = PathBuf::from(v);
            if g.is_absolute() { g } else { cwd.join(g) }
        }
        None => root.parent().unwrap_or(Path::new(".")).join("sandbar-gateway"),
    };
    let cache = build_cache(&p.home)?;
    let staging = releases.join(format!(".staging-{version}"));
    let worktree = cache.checkout();

    clock.say(Phase::Checkout);
    let head = git(&root, &["rev-parse", "HEAD"])?.trim().to_owned();
    let (record, record_source, gate_elapsed_s) = match verified_tree(&p.home, &root, &head, &tag) {
        Ok(r) => {
            eprintln!("[release] checkout {}s: HEAD {head} is green", clock.seconds());
            (r, "landing".to_owned(), None)
        }
        Err(e) => {
            if !a.has("gate") {
                bail!("{e}\nnothing was tagged and the checkout {} is untouched", root.display());
            }
            eprintln!("{e:#}");
            let elapsed = run_gate(&root, &cache)?;
            eprintln!("[release] checkout {}s: ./verify.sh green in {} s", clock.seconds(), elapsed.as_secs());
            let record = TagRecord {
                tag: tag.clone(),
                version: version.clone(),
                commit: head.clone(),
                tree: tree_of(&root, &head)?,
                at: paths::now(),
                verdict: "green".to_owned(),
                item: GATE_ITEM.to_owned(),
                repo: GATE_REPO.to_owned(),
                source: "gate".to_owned(),
                gate_elapsed_s: Some(elapsed.as_secs_f64()),
                smoke: None,
            };
            write_tag_record(&p, &record)?;
            (
                VerifyRecord { tree: record.tree.clone(), item: record.item.clone(), repo: record.repo.clone(), source: format!("the tag's own record (./verify.sh, {} s)", elapsed.as_secs()), at: record.at.clone() },
                "gate".to_owned(),
                Some(elapsed.as_secs_f64()),
            )
        }
    };
    eprintln!("release: tree {} is green ({})", record.tree, record.source);
    let identity = signing_identity(&p)?;
    eprintln!("release: its binaries will be signed with {IDENTITY_NAME} ({})", identity.sha1);

    git(&root, &["tag", "-a", &tag, "-m", &format!("sandbar {version}")])?;
    let sandbar_commit = git(&root, &["rev-parse", &format!("{tag}^{{}}")])?.trim().to_owned();

    if staging.exists() {
        std::fs::remove_dir_all(&staging).with_context(|| format!("cannot clear stale staging directory {}", staging.display()))?;
    }
    std::fs::create_dir_all(staging.join("bin")).with_context(|| format!("cannot create {}", staging.join("bin").display()))?;
    let _ = git(&root, &["worktree", "remove", "--force", &worktree.to_string_lossy()]);
    if worktree.exists() {
        let _ = std::fs::remove_dir_all(&worktree);
    }
    let _ = git(&root, &["worktree", "prune"]);
    git(&root, &["worktree", "add", "--detach", &worktree.to_string_lossy(), &tag])?;

    let previous_current = read_current(&p)?;
    let outcome: anyhow::Result<String> = (|| {
        clock.say(Phase::Build);
        let root_target = cache.target("sandbar");
        cargo_build(&worktree.join("control"), "control plane", &root_target, &[("SANDBAR_BUILD", "release"), ("SANDBAR_RELEASE_VERSION", &version)])?;
        copy_file(&root_target.join("release/sandbar"), &staging.join("bin/sandbar"), "control plane binary")?;
        copy_file(&root_target.join("release/sandbar-app"), &staging.join("bin/sandbar-app"), "Sandbar.app launcher binary")?;
        eprintln!("[release] build {}s: control plane", clock.seconds());

        let ui_target = cache.ui_target();
        cargo_build(&worktree.join("ui"), "front-end", &ui_target, &[("SANDBAR_BUILD", "release")])?;
        copy_file(&ui_target.join("release/sandbar-ui"), &staging.join("bin/sandbar-ui"), "front-end binary")?;
        copy_file(&worktree.join("ui/assets/icon.icns"), &staging.join(RELEASE_ICON), "application icon")?;
        eprintln!("[release] build {}s: front-end", clock.seconds());

        if !gateway_repo.join("Cargo.toml").is_file() {
            bail!("release-build-failed: the gateway repository {} has no Cargo.toml", gateway_repo.display());
        }
        let gateway_commit = git(&gateway_repo, &["rev-parse", "HEAD"])?.trim().to_owned();
        let gateway_target = cache.target("gateway");
        cargo_build(&gateway_repo, "gateway", &gateway_target, &[])?;
        copy_file(&gateway_target.join("release/sandbar-gateway"), &staging.join("bin/sandbar-gateway"), "gateway binary")?;
        eprintln!("[release] build {}s: gateway", clock.seconds());

        let temporal = temporal_binary()?;
        copy_file(&temporal, &staging.join("bin/temporal"), "temporal binary")?;
        match crate::build_cache::find_wrapper() {
            Some(wrapper) => {
                copy_file(&wrapper, &staging.join("bin/sccache"), "shared build cache wrapper")?;
                eprintln!("[release] build {}s: sccache {}", clock.seconds(), wrapper.display());
            }
            None => eprintln!("[release] build {}s: no sccache on this host; the release carries none and its tasks build with plain rustc", clock.seconds()),
        }

        clock.say(Phase::Package);
        let signature = sign_staging(&staging, &identity)?;
        eprintln!("[release] package {}s: {signature}", clock.seconds());
        let previous = previous_version_tag(&root, &version)?;
        let subjects = match &previous {
            Some(prev) => commit_subjects(&root, prev, &tag)?,
            None => Vec::new(),
        };
        std::fs::write(staging.join(NOTES), notes_text(&version, previous.as_deref(), &subjects)).with_context(|| "cannot write NOTES.md")?;

        let declared = declared_user_docs(&root)?;
        match &declared {
            Some(dir) => {
                copy_tree(dir, &staging.join(USER_DOCS), "the knowledge user documents")?;
                eprintln!("[release] package {}s: user documents from {}", clock.seconds(), dir.display());
            }
            None => eprintln!("[release] package {}s: the project declares no user documents; the release carries none", clock.seconds()),
        }

        let mut manifest = Manifest::new(&version, &sandbar_commit, &gateway_commit, paths::now());
        manifest.hash_files(&staging)?;
        write_manifest(&staging, &manifest)?;
        std::fs::rename(&staging, &target).with_context(|| format!("release-build-failed: cannot move {} to {}", staging.display(), target.display()))?;
        eprintln!("[release] package {}s: release directory installed", clock.seconds());

        clock.say(Phase::Smoke);
        let mut lines = vec![signature];
        for name in ["sandbar", "sandbar-ui", "sandbar-gateway"] {
            lines.push(binary_starts(&target.join("bin").join(name), name)?);
        }
        eprintln!("[release] smoke {}s: the binaries start", clock.seconds());
        lines.push(event_tests(&cache, &worktree.join("ui"))?);
        eprintln!("[release] smoke {}s: front-end event tests handled", clock.seconds());
        lines.push(installed_guide_check(&p, &version, declared.as_deref())?);
        eprintln!("[release] smoke {}s: the installed release serves its own user documents", clock.seconds());
        lines.push(api_and_catalogue(&p, &version)?);
        eprintln!("[release] smoke {}s: the release answers and the catalogue loads", clock.seconds());
        Ok(lines.join("\n  "))
    })();

    let _ = git(&root, &["worktree", "remove", "--force", &worktree.to_string_lossy()]);
    let _ = git(&root, &["worktree", "prune"]);

    let smoke = match outcome {
        Ok(lines) => lines,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            if target.is_dir() {
                let _ = std::fs::remove_dir_all(&target);
            }
            let restored = match previous_current.as_deref() {
                Some(prev) => write_current(&p, prev),
                None => std::fs::remove_file(p.releases_current()).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }).map_err(anyhow::Error::from),
            };
            if let Err(restore) = restored {
                eprintln!("release: cannot restore releases/current after the failed smoke: {restore:#}");
            }
            match read_current(&p) {
                Ok(current) => {
                    if let Ok(Some(identity)) = sign::existing_identity(&Signing::new(&p.home)) {
                        let _ = write_shortcut(&p, current.as_deref(), &identity);
                    }
                }
                Err(why) => eprintln!("release: cannot reread releases/current after the failed smoke: {why:#}"),
            }
            bail!("{e}\nrelease-tag-created: git tag {tag} exists; delete it by hand (`git tag -d {tag}`) before trying again");
        }
    };

    let record = TagRecord {
        tag: tag.clone(),
        version: version.clone(),
        commit: sandbar_commit.clone(),
        tree: record.tree.clone(),
        at: paths::now(),
        verdict: "green".to_owned(),
        item: record.item.clone(),
        repo: record.repo.clone(),
        source: record_source,
        gate_elapsed_s,
        smoke: Some(smoke.clone()),
    };
    if let Err(e) = write_tag_record(&p, &record) {
        eprintln!("release: cannot keep the tag's verify record: {e:#}");
    }

    println!("release {version} cut from {sandbar_commit} to {}", target.display());
    println!("  sandbar {}  gateway {}", target.join("bin/sandbar").display(), target.join("bin/sandbar-gateway").display());
    println!("  smoke\n  {smoke}");
    println!("  cache {}", cache.root.display());
    println!("  record {}", tag_record_path(&p, &tag).display());
    let shortcut = write_shortcut(&p, read_current(&p)?.as_deref(), &identity)?;
    println!("  Dock: {}", shortcut.display());
    eprintln!("[release] done {}s", clock.seconds());
    Ok(())
}

fn sign_staging(staging: &Path, identity: &Identity) -> anyhow::Result<String> {
    let targets: Vec<(PathBuf, &'static str)> = BINARIES.iter().map(|binary| (staging.join("bin").join(binary.name), binary.identifier)).collect();
    sign::sign_binaries(&targets, &identity)?;
    let signed = BINARIES.iter().map(|binary| format!("bin/{} ({})", binary.name, binary.identifier)).collect::<Vec<_>>().join(", ");
    Ok(format!("signature: {signed} signed with {IDENTITY_NAME} ({}); each designated requirement is its identifier and the certificate leaf, the same from release to release", identity.sha1))
}

fn cargo_build(dir: &Path, what: &str, target: &Path, envs: &[(&str, &str)]) -> anyhow::Result<()> {
    eprintln!("[release] building {what} in {} (target {})", dir.display(), target.display());
    let mut cmd = Command::new("cargo");
    cmd.args(["build", "--release"]).current_dir(dir).env("CARGO_TARGET_DIR", target);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let st = cmd.status().with_context(|| format!("release-build-failed: cannot run cargo in {}", dir.display()))?;
    if !st.success() {
        bail!("release-build-failed: cargo build --release for the {what} exited {} in {}", st.code().unwrap_or(-1), dir.display());
    }
    Ok(())
}

fn copy_file(src: &Path, dst: &Path, what: &str) -> anyhow::Result<()> {
    if !src.is_file() {
        bail!("release-build-missing: {what} was not built at {}", src.display());
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(src, dst).with_context(|| format!("release-build-failed: cannot copy {} to {}", src.display(), dst.display()))?;
    Ok(())
}

fn temporal_binary() -> anyhow::Result<PathBuf> {
    if let Some(b) = std::env::var_os("TEMPORAL_BIN") {
        let b = PathBuf::from(b);
        if !b.is_file() {
            bail!("release-temporal-missing: TEMPORAL_BIN={} is not a file", b.display());
        }
        return Ok(b);
    }
    for d in std::env::var("PATH").unwrap_or_default().split(':') {
        let p = Path::new(d).join("temporal");
        if p.is_file() {
            return Ok(p);
        }
    }
    bail!("release-temporal-missing: the `temporal` binary was not found: set TEMPORAL_BIN or put it on PATH")
}

fn tag_exists(root: &Path, tag: &str) -> anyhow::Result<bool> {
    let out = Command::new("git").args(["rev-parse", "-q", "--verify", &format!("refs/tags/{tag}")]).current_dir(root).output().context("release-git-failed: cannot run git rev-parse")?;
    Ok(out.status.success())
}

fn previous_version_tag(root: &Path, version: &str) -> anyhow::Result<Option<String>> {
    let current = parse_version(version)?;
    let out = git(root, &["tag", "--list", "v*"])?;
    let mut best: Option<((u64, u64, u64), String)> = None;
    for line in out.lines() {
        let Some(v) = line.trim().strip_prefix('v') else { continue };
        let Ok(parsed) = parse_version(v) else { continue };
        if parsed < current && best.as_ref().is_none_or(|(b, _)| parsed > *b) {
            best = Some((parsed, line.trim().to_owned()));
        }
    }
    Ok(best.map(|(_, t)| t))
}

fn commit_subjects(root: &Path, previous: &str, tag: &str) -> anyhow::Result<Vec<String>> {
    let range = format!("{previous}..{tag}");
    let out = git(root, &["log", "--reverse", "--format=%s", &range])?;
    Ok(out.lines().filter(|s| s.starts_with("ticket ")).map(str::to_owned).collect())
}
