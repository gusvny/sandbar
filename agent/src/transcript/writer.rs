use super::*;
use rpi_harness::error::{SessionError, SessionErrorCode};
use rpi_harness::session::jsonl::{metadata_from_header, parse_mutation};
use rpi_harness::session::types::SessionMutation;

const OPEN_ATTEMPTS: usize = 100;

const OPEN_WAIT: Duration = Duration::from_millis(50);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Damage {
    pub no_header: bool,
    pub conflicting: Vec<usize>,
}

impl Damage {
    pub fn any(&self) -> bool {
        self.no_header || !self.conflicting.is_empty()
    }
}

pub fn damage_of(lines: &[&str]) -> Damage {
    let mut damage = Damage { no_header: lines.first().is_none_or(|line| !is_header(line)), conflicting: Vec::new() };
    let mut last = 0u64;
    let mut first: BTreeMap<u64, SessionMutation> = BTreeMap::new();
    for (at, line) in lines.iter().enumerate().skip(usize::from(!damage.no_header)) {
        let Ok(mutation) = parse_mutation(line) else { continue };
        let seq = mutation.seq();
        if seq > last {
            last = seq;
            first.insert(seq, mutation);
        } else if !first.get(&seq).is_some_and(|seen| *seen == mutation) {
            damage.conflicting.push(at + 1);
        }
    }
    damage
}

fn is_header(line: &str) -> bool {
    serde_json::from_str::<Value>(line).is_ok_and(|value| value.get("kind").and_then(Value::as_str) == Some("header"))
}

pub(crate) async fn lines_of(path: &Path) -> anyhow::Result<Vec<String>> {
    let bytes = tokio::fs::read(path).await.map_err(|e| anyhow::anyhow!("cannot read transcript {}: {e}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
    if lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    Ok(lines)
}

pub async fn open_transcript_writer(path: &Path, cwd: &Path) -> anyhow::Result<JsonlSessionStorage> {
    let fs = transcript_fs(cwd);
    let name = path.to_string_lossy().into_owned();
    let mut repaired = false;
    for attempt in 1..=OPEN_ATTEMPTS {
        let prepared = match JsonlSessionStorage::prepare_restore(fs.clone(), &name, Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new())).await {
            Ok(prepared) => prepared,
            Err(error) => {
                if !repaired && error.code == SessionErrorCode::InvalidEntry {
                    repaired = true;
                    if repair(path, cwd).await? {
                        continue;
                    }
                }
                return Err(anyhow::anyhow!("cannot open transcript {}: {error}", path.display()));
            }
        };
        match prepared.commit().await {
            Ok(storage) => return Ok(storage),
            Err(error) if attempt < OPEN_ATTEMPTS && another_attempt_worthwhile(&error) => tokio::time::sleep(OPEN_WAIT).await,
            Err(error) => return Err(anyhow::anyhow!("cannot open transcript {}: {error}", path.display())),
        }
    }
    Err(anyhow::anyhow!("cannot open transcript {} after {OPEN_ATTEMPTS} attempts", path.display()))
}

fn another_attempt_worthwhile(error: &SessionError) -> bool {
    error.message.contains("session history changed during restore preparation") || error.message.contains("writer lease is already held")
}

async fn repair(path: &Path, cwd: &Path) -> anyhow::Result<bool> {
    let lines = lines_of(path).await?;
    if !damage_of(&refs_of(&lines)).any() {
        return Ok(false);
    }
    let lease = hold_the_lease(path, cwd).await?;
    let lines = lines_of(path).await?;
    let damage = damage_of(&refs_of(&lines));
    if !damage.any() {
        lease.release_writer_lease();
        return Ok(false);
    }
    let outcome = if damage.no_header { set_aside(path).await } else { drop_lines(path, &lines, &damage.conflicting).await };
    lease.release_writer_lease();
    drop(lease);
    outcome?;
    if damage.no_header {
        create_transcript(path, &session_id_of(path), cwd).await?;
    }
    Ok(true)
}

fn refs_of(lines: &[String]) -> Vec<&str> {
    lines.iter().map(String::as_str).collect()
}

async fn hold_the_lease(path: &Path, cwd: &Path) -> anyhow::Result<JsonlSessionStorage> {
    let name = path.to_string_lossy().into_owned();
    let metadata = metadata_from_header(&transcript_header("", cwd), &name, 0);
    let guard = JsonlSessionStorage::new(transcript_fs(cwd), metadata, Arc::new(SystemClock), Arc::new(DefaultIdGenerator::new()));
    for attempt in 1..=OPEN_ATTEMPTS {
        match guard.acquire_writer_lease().await {
            Ok(()) => return Ok(guard),
            Err(error) if attempt < OPEN_ATTEMPTS && another_attempt_worthwhile(&error) => tokio::time::sleep(OPEN_WAIT).await,
            Err(error) => return Err(anyhow::anyhow!("cannot open transcript {}: {error}", path.display())),
        }
    }
    Err(anyhow::anyhow!("cannot open transcript {}: its writer lease stays held", path.display()))
}

async fn set_aside(path: &Path) -> anyhow::Result<()> {
    let name = path.to_string_lossy();
    let stamp = now_ms();
    let aside = PathBuf::from(format!("{name}.bak-{stamp}"));
    tokio::fs::rename(path, &aside).await.map_err(|e| anyhow::anyhow!("cannot set transcript {} aside as {}: {e}", path.display(), aside.display()))?;
    let companion = PathBuf::from(format!("{name}.progress.jsonl"));
    if companion.exists() {
        let _ = tokio::fs::rename(&companion, PathBuf::from(format!("{}.bak-{stamp}", companion.to_string_lossy()))).await;
    }
    eprintln!("[sessions] {} has no header line: set it aside as {} so the session goes on with a fresh transcript", path.display(), aside.display());
    Ok(())
}

fn session_id_of(path: &Path) -> String {
    match path.file_name().and_then(|n| n.to_str()) {
        Some("transcript.jsonl") => path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("session").to_owned(),
        _ => path.file_stem().and_then(|n| n.to_str()).unwrap_or("session").to_owned(),
    }
}

async fn drop_lines(path: &Path, lines: &[String], conflicting: &[usize]) -> anyhow::Result<()> {
    let name = path.to_string_lossy();
    let kept: Vec<&str> = lines.iter().enumerate().filter(|(at, _)| !conflicting.contains(&(at + 1))).map(|(_, line)| line.as_str()).collect();
    let dropped: Vec<&str> = lines.iter().enumerate().filter(|(at, _)| conflicting.contains(&(at + 1))).map(|(_, line)| line.as_str()).collect();
    let staged = PathBuf::from(format!("{name}.repair-{}", std::process::id()));
    write_new(&staged, &format!("{}\n", kept.join("\n"))).await?;
    if let Err(e) = tokio::fs::rename(&staged, path).await {
        let _ = tokio::fs::remove_file(&staged).await;
        return Err(anyhow::anyhow!("cannot rewrite transcript {}: {e}", path.display()));
    }
    let sidecar = PathBuf::from(format!("{name}.dropped-{}", now_ms()));
    write_new(&sidecar, &format!("{}\n", dropped.join("\n"))).await?;
    eprintln!(
        "[sessions] {} line(s) {} repeat a sequence an earlier line already used: left them out (kept in {}) so the harness opens the file",
        path.display(),
        conflicting.iter().map(usize::to_string).collect::<Vec<_>>().join(", "),
        sidecar.display()
    );
    Ok(())
}

async fn write_new(path: &Path, text: &str) -> anyhow::Result<()> {
    use tokio::io::AsyncWriteExt as _;
    let mut file = tokio::fs::File::create(path).await.map_err(|e| anyhow::anyhow!("cannot write {}: {e}", path.display()))?;
    file.write_all(text.as_bytes()).await.map_err(|e| anyhow::anyhow!("cannot write {}: {e}", path.display()))?;
    file.sync_all().await.map_err(|e| anyhow::anyhow!("cannot write {}: {e}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> String {
        rpi_harness::session::jsonl::encode_header(&transcript_header("s", Path::new("/ws")))
    }

    fn line(seq: u64, id: &str, text: &str) -> String {
        let mut line = json!({"kind": "entry", "lane": "main", "type": "message", "id": id, "seq": seq, "parentId": null, "timestamp": 0, "message": {"kind": "user", "role": "user", "content": text, "timestamp": 0}}).to_string();
        line.push('\n');
        line
    }

    fn damage(text: &str) -> Damage {
        let lines: Vec<String> = text.split('\n').filter(|line| !line.is_empty()).map(str::to_owned).collect();
        damage_of(&refs_of(&lines))
    }

    #[test]
    fn the_scan_names_the_lines_that_reuse_a_sequence_and_keeps_the_first_of_them() {
        let text = format!("{}{}{}{}", header(), line(1, "a", "one"), line(2, "b", "two"), line(2, "c", "two again"));
        assert_eq!(damage(&text), Damage { no_header: false, conflicting: vec![4] }, "the later line with a sequence is the one that conflicts");
        let again = format!("{}{}{}", header(), line(1, "a", "one"), line(2, "b", "two"));
        let again = format!("{again}{}", line(2, "b", "two"));
        assert_eq!(damage(&again), Damage { no_header: false, conflicting: Vec::new() }, "a line repeated word for word is a duplicate the harness drops itself, not a conflict");
        let older = format!("{}{}{}{}", header(), line(3, "c", "three"), line(1, "a", "one"), line(4, "d", "four"));
        assert_eq!(damage(&older).conflicting, vec![3], "a later line with an older sequence conflicts whatever order they were written in");
        let skipped = format!("{}{}{}{}", header(), line(1, "a", "one"), line(4, "d", "four"), line(2, "b", "two"));
        assert_eq!(damage(&skipped).conflicting, vec![4], "a later line with a sequence the file never used is refused by the harness like a reused one, so it is named too");
        let gap = format!("{}{}{}", header(), line(1, "a", "one"), line(5, "e", "five"));
        assert!(!damage(&gap).any(), "a gap in the sequences is the harness's own to resync");
    }

    #[test]
    fn a_file_that_does_not_start_with_a_header_is_named_and_an_empty_one_counts() {
        assert_eq!(damage(&line(11, "k", "eleven")), Damage { no_header: true, conflicting: Vec::new() });
        let two = format!("{}{}", line(11, "k", "eleven"), line(11, "l", "eleven again"));
        assert_eq!(damage(&two), Damage { no_header: true, conflicting: vec![2] }, "without a header the first line is an entry like the rest");
        assert!(damage("").no_header, "an empty file has no header either");
        assert!(!damage(&header()).any());
        let other_version = header().replace("\"version\":4", "\"version\":5");
        assert!(!damage(&other_version).no_header, "a header of another version is a header: that file is not this fault and is not set aside");
    }
}
