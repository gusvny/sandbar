use crate::viewer::Kind;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const CAP: u64 = 200 * 1024 * 1024;
pub const SIDE: u32 = 400;
pub const TEXT_LINES: usize = 500;

pub const RENDER_LIMIT: Duration = Duration::from_secs(20);

pub fn wants(path: &str) -> bool {
    matches!(Kind::of(path), Some(Kind::Pdf | Kind::Office(_)))
}

pub fn too_large(bytes: u64) -> bool {
    bytes > CAP
}

pub fn refusal(bytes: u64) -> Option<String> {
    too_large(bytes).then(|| crate::strings::tf("file.preview_too_large", &[("size", &crate::strings::big(bytes)), ("cap", &crate::strings::big(CAP))]))
}

pub fn stamp(time: SystemTime) -> u128 {
    time.duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
}

pub fn key(path: &str, size: u64, mtime: u128) -> String {
    Sha256::digest(format!("{path}\n{size}\n{mtime}")).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn cached(home: &Path, key: &str) -> PathBuf {
    home.join("cache").join("previews").join(format!("{key}.png"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    Missing,
    Size { bytes: u64 },
    Refused { bytes: u64 },
    Load { key: String, bytes: u64 },
    Make { key: String, bytes: u64 },
}

pub fn plan(home: &Path, file: &Path) -> Plan {
    let Ok(meta) = std::fs::metadata(file) else {
        return Plan::Missing;
    };
    let bytes = meta.len();
    let path = file.to_string_lossy();
    if !wants(&path) {
        return Plan::Size { bytes };
    }
    if too_large(bytes) {
        return Plan::Refused { bytes };
    }
    let key = key(&path, bytes, stamp(meta.modified().unwrap_or(UNIX_EPOCH)));
    if cached(home, &key).is_file() {
        Plan::Load { key, bytes }
    } else {
        Plan::Make { key, bytes }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cut<'a> {
    pub shown: &'a str,
    pub more: usize,
}

pub fn cut(text: &str, lines: usize) -> Cut<'_> {
    let mut end = 0;
    let mut seen = 0;
    for part in text.split_inclusive('\n') {
        if seen == lines {
            return Cut { shown: &text[..end], more: text[end..].split_inclusive('\n').count() };
        }
        end += part.len();
        seen += 1;
    }
    Cut { shown: text, more: 0 }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renderer {
    pub program: PathBuf,
    pub limit: Duration,
}

impl Renderer {
    pub fn quick_look() -> Renderer {
        Renderer { program: PathBuf::from("qlmanage"), limit: RENDER_LIMIT }
    }
}

pub fn render(file: &Path, cache: &Path, renderer: &Renderer) -> Option<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!("sandbar-preview-{}-{}", std::process::id(), cache.file_stem()?.to_string_lossy()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).ok()?;
    let mut command = Command::new(&renderer.program);
    command.args(["-t", "-s", &SIDE.to_string(), "-o"]).arg(&dir).arg(file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let data = finish(&mut command, renderer.limit).then(|| the_png(&dir)).flatten().filter(|data| store(cache, data));
    let _ = std::fs::remove_dir_all(&dir);
    data
}

pub fn finish(command: &mut Command, limit: Duration) -> bool {
    let Ok(mut child) = command.spawn() else { return false };
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {}
            Err(_) => return false,
        }
        if Instant::now() >= deadline {
            if child.kill().is_ok() {
                let _ = child.wait();
            }
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn the_png(dir: &Path) -> Option<Vec<u8>> {
    let png = std::fs::read_dir(dir).ok()?.filter_map(Result::ok).map(|entry| entry.path()).find(|path| path.extension().is_some_and(|ext| ext == "png"))?;
    std::fs::read(png).ok()
}

pub fn store(cache: &Path, data: &[u8]) -> bool {
    let Some(dir) = cache.parent() else { return false };
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let part = cache.with_extension("part");
    if std::fs::write(&part, data).is_err() {
        let _ = std::fs::remove_file(&part);
        return false;
    }
    if std::fs::rename(&part, cache).is_err() {
        let _ = std::fs::remove_file(&part);
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const PNG: &[u8] = &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0];

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sandbar previews {name} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path, secs: u64) {
        std::fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
    }

    #[test]
    fn the_key_is_the_digest_of_path_size_and_mtime() {
        assert_eq!(key("/a/paper.pdf", 10, 5), "af4efdfad9435029b74c9b7f6c0604433f0888e8a7aef82e296d66a98cd65497");
        assert_ne!(key("/a/paper.pdf", 10, 5), key("/a/paper.pdf", 10, 6));
        assert_ne!(key("/a/paper.pdf", 10, 5), key("/a/paper.pdf", 11, 5));
        assert_ne!(key("/a/paper.pdf", 10, 5), key("/b/paper.pdf", 10, 5));
        assert_eq!(key("/a/paper.pdf", 10, 5).len(), 64);
    }

    #[test]
    fn the_cached_picture_sits_under_the_home_by_key() {
        let key = key("/a/paper.pdf", 10, 5);
        assert_eq!(cached(Path::new("/home"), &key), PathBuf::from(format!("/home/cache/previews/{key}.png")));
    }

    #[test]
    fn the_same_file_is_one_picture_and_a_changed_file_another() {
        let dir = scratch("same");
        let home = dir.join("home");
        let file = dir.join("paper.pdf");
        std::fs::write(&file, b"%PDF-1.4 first").unwrap();
        touch(&file, 1_700_000_000);
        let Plan::Make { key: first, bytes } = plan(&home, &file) else { panic!("a file never previewed is made") };
        assert_eq!(bytes, 14);
        let png = cached(&home, &first);
        std::fs::create_dir_all(png.parent().unwrap()).unwrap();
        std::fs::write(&png, PNG).unwrap();
        assert_eq!(plan(&home, &file), Plan::Load { key: first.clone(), bytes: 14 }, "the same file again is loaded, not made");
        const SECOND: &[u8] = b"%PDF-1.4 second version";
        std::fs::write(&file, SECOND).unwrap();
        touch(&file, 1_700_000_001);
        let Plan::Make { key: second, bytes } = plan(&home, &file) else { panic!("a changed file is made again") };
        assert_eq!(bytes, SECOND.len() as u64);
        assert_ne!(second, first);
        assert_ne!(cached(&home, &second), png);
        touch(&file, 1_700_000_002);
        assert_eq!(plan(&home, &file), Plan::Make { key: key(&file.to_string_lossy(), SECOND.len() as u64, stamp(UNIX_EPOCH + Duration::from_secs(1_700_000_002))), bytes: SECOND.len() as u64 }, "a new mtime alone is a new picture");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn above_the_cap_no_preview_is_made_or_loaded() {
        let dir = scratch("cap");
        let home = dir.join("home");
        let file = dir.join("big.pdf");
        let spare = std::fs::File::create(&file).unwrap();
        spare.set_len(CAP + 1).unwrap();
        drop(spare);
        assert_eq!(plan(&home, &file), Plan::Refused { bytes: CAP + 1 });
        let spare = std::fs::OpenOptions::new().write(true).open(&file).unwrap();
        spare.set_len(CAP).unwrap();
        drop(spare);
        assert!(matches!(plan(&home, &file), Plan::Make { bytes: CAP, .. }), "at the cap the preview is still made");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_refusal_names_both_sizes_and_comes_only_above_the_cap() {
        assert!(!too_large(CAP));
        assert!(too_large(CAP + 1));
        assert_eq!(refusal(CAP), None);
        assert_eq!(refusal(CAP + 1), Some(format!("No preview: {} is above the {} limit.", crate::strings::big(CAP + 1), crate::strings::big(CAP))));
    }

    #[test]
    fn only_documents_get_a_preview_and_a_missing_file_nothing() {
        for name in ["a.docx", "b.xlsx", "c.pptx", "d.PDF", "/x/y/z.pdf"] {
            assert!(wants(name), "{name}");
        }
        for name in ["a.png", "a.txt", "a.csv", "a.stl", "a.glb", "a.svg", "a.doc", "a.pdf.txt", "pdf"] {
            assert!(!wants(name), "{name}");
        }
        assert_eq!(plan(Path::new("/home"), Path::new("/nowhere/a.pdf")), Plan::Missing);
        let dir = scratch("kinds");
        std::fs::write(dir.join("blob.bin"), b"abc").unwrap();
        assert_eq!(plan(&dir.join("home"), &dir.join("blob.bin")), Plan::Size { bytes: 3 }, "a file of another kind learns its size and gets no preview");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_text_within_the_lines_is_shown_whole() {
        assert_eq!(cut("a\nb\n", 1000), Cut { shown: "a\nb\n", more: 0 });
        assert_eq!(cut("a\nb", 2), Cut { shown: "a\nb", more: 0 });
        assert_eq!(cut("", 1000), Cut { shown: "", more: 0 });
        assert_eq!(cut("a\nb\n", 2), Cut { shown: "a\nb\n", more: 0 });
    }

    #[test]
    fn a_longer_text_is_cut_at_the_lines_and_the_rest_is_counted() {
        let text: String = (1..=2500).map(|n| format!("line {n}\n")).collect();
        let Cut { shown, more } = cut(&text, TEXT_LINES);
        assert_eq!(shown.lines().count(), TEXT_LINES);
        assert!(shown.ends_with(&format!("line {TEXT_LINES}\n")));
        assert!(!shown.contains(&format!("line {}\n", TEXT_LINES + 1)));
        assert_eq!(more, 2500 - TEXT_LINES);
        assert_eq!(cut("a\r\nb\r\nc", 2), Cut { shown: "a\r\nb\r\n", more: 1 });
        assert_eq!(cut("a\nb\nc", 0), Cut { shown: "", more: 3 });
        assert_eq!(cut("a\nb\nc", 3), Cut { shown: "a\nb\nc", more: 0 });
    }

    #[cfg(unix)]
    mod quick_look {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        const PNG_1X1: &[u8] = &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0xd, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89, 0, 0, 0, 0xd, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0xfc, 0xff, 0xff, 0x3f, 0x3, 0x3, 0x5, 0x37, 0x5, 0, 0xc, 0x2a, 0x2, 0x7b, 0, 0, 0, 0, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82];

        struct Scene {
            dir: PathBuf,
            file: PathBuf,
            cache: PathBuf,
        }

        fn scene(name: &str) -> Scene {
            let dir = scratch(name);
            let file = dir.join("paper.docx");
            std::fs::write(&file, "a document").unwrap();
            let cache = dir.join("home").join("cache").join("previews").join(format!("{name}.png"));
            Scene { dir, file, cache }
        }

        fn quoted(path: &Path) -> String {
            format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
        }

        fn fake(scene: &Scene, note: &Path, body: &str) -> Renderer {
            let program = scene.dir.join("qlmanage");
            let note = quoted(note);
            let script = format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > {note}\nout= file=\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    -o) out=\"$2\"; shift 2 ;;\n    -s) shift 2 ;;\n    -t) shift ;;\n    *) file=\"$1\"; shift ;;\n  esac\ndone\nprintf '%s\\n' \"$out\" \"$file\" >> {note}\n[ -d \"$out\" ] && echo dir >> {note} || echo nodir >> {note}\n{body}\n"
            );
            std::fs::write(&program, script).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            Renderer { program, limit: Duration::from_secs(60) }
        }

        fn private_dir(scene: &Scene) -> PathBuf {
            std::env::temp_dir().join(format!("sandbar-preview-{}-{}", std::process::id(), scene.cache.file_stem().unwrap().to_string_lossy()))
        }

        fn gone(scene: &Scene) -> bool {
            !private_dir(scene).exists()
        }

        #[test]
        fn a_renderer_that_writes_a_picture_has_it_stored_under_the_cache_path() {
            let scene = scene("made");
            let note = scene.dir.join("args");
            let png = scene.dir.join("picture.png");
            std::fs::write(&png, PNG_1X1).unwrap();
            let renderer = fake(&scene, &note, &format!("cp {} \"$out/$(basename \"$file\").png\"", quoted(&png)));
            let data = render(&scene.file, &scene.cache, &renderer).unwrap();
            assert_eq!(data, PNG_1X1);
            assert_eq!(std::fs::read(&scene.cache).unwrap(), PNG_1X1, "the picture is stored where the cache key says");
            assert!(!scene.cache.with_extension("part").exists(), "and no part of it is left beside");
            assert!(gone(&scene), "the renderer's private directory is gone: {}", private_dir(&scene).display());
            let args: Vec<String> = std::fs::read_to_string(&note).unwrap().lines().map(str::to_owned).collect();
            assert_eq!(args[..3], ["-t", "-s", &SIDE.to_string()], "a thumbnail, at the card's side");
            assert_eq!(args[3], "-o", "into a directory");
            assert_eq!(args[5], scene.file.display().to_string(), "and for the file");
            let dir = Path::new(&args[4]);
            assert!(dir.starts_with(std::env::temp_dir()) && dir.to_string_lossy().contains("sandbar-preview-"), "a private directory under the temp one: {}", args[4]);
            assert_eq!(args[6..].join(" "), format!("{} {} dir", args[4], args[5]), "the directory is there when the renderer runs, and is the one it was told");
            std::fs::remove_dir_all(&scene.dir).unwrap();
        }

        #[test]
        fn the_picture_is_taken_whatever_its_name() {
            let scene = scene("named");
            let png = scene.dir.join("picture.png");
            std::fs::write(&png, PNG_1X1).unwrap();
            let note = scene.dir.join("args");
            let renderer = fake(&scene, &note, &format!("cp {} \"$out/preview.png\"", quoted(&png)));
            let got = render(&scene.file, &scene.cache, &renderer);
            assert_eq!(got, Some(PNG_1X1.to_vec()), "Quick Look names the picture after the file, but any one PNG in the directory is taken; the renderer's note: {:?}", std::fs::read_to_string(&note));
            std::fs::remove_dir_all(&scene.dir).unwrap();
        }

        #[test]
        fn a_renderer_that_makes_nothing_or_fails_stores_nothing() {
            for (name, body) in [("empty", "exit 0"), ("failing", "exit 3"), ("other", "echo not a picture > \"$out/out.txt\"")] {
                let scene = scene(name);
                let renderer = fake(&scene, &scene.dir.join("args"), body);
                assert_eq!(render(&scene.file, &scene.cache, &renderer), None, "{name}: no picture");
                assert!(!scene.cache.exists() && !scene.cache.with_extension("part").exists(), "{name}: and nothing in its place");
                assert!(gone(&scene), "{name}: the private directory is gone");
                std::fs::remove_dir_all(&scene.dir).unwrap();
            }
            let scene = scene("absent");
            let renderer = Renderer { program: scene.dir.join("no-such-qlmanage"), limit: Duration::from_secs(1) };
            assert_eq!(render(&scene.file, &scene.cache, &renderer), None, "a program that is not there makes nothing");
            std::fs::remove_dir_all(&scene.dir).unwrap();
        }

        #[test]
        fn a_renderer_past_its_limit_is_killed_and_stores_nothing() {
            let scene = scene("slow");
            let pid_file = scene.dir.join("pid");
            let renderer = Renderer { program: scene.dir.join("qlmanage"), limit: Duration::from_millis(300) };
            std::fs::write(&renderer.program, format!("#!/bin/sh\necho $$ > {}\nexec sleep 30\n", quoted(&pid_file))).unwrap();
            std::fs::set_permissions(&renderer.program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let started = Instant::now();
            assert_eq!(render(&scene.file, &scene.cache, &renderer), None, "a renderer that does not end in time makes nothing");
            assert!(started.elapsed() < Duration::from_secs(10), "and is not waited for to the end of its sleep: {:?}", started.elapsed());
            assert!(!scene.cache.exists(), "nothing is stored");
            assert!(gone(&scene), "the private directory is gone");
            let until = Instant::now() + Duration::from_secs(10);
            let pid = loop {
                match std::fs::read_to_string(&pid_file) {
                    Ok(pid) => break Some(pid),
                    Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
                    Err(_) => break None,
                }
            };
            if let Some(pid) = pid {
                let alive = Command::new("kill").args(["-0", pid.trim()]).stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
                assert!(!alive, "the renderer is killed, not left running (pid {pid})");
            }
            std::fs::remove_dir_all(&scene.dir).unwrap();
        }

        #[test]
        fn the_command_is_quick_look_s() {
            let renderer = Renderer::quick_look();
            assert_eq!((renderer.program.as_path(), renderer.limit), (Path::new("qlmanage"), RENDER_LIMIT));
            assert_eq!(RENDER_LIMIT, Duration::from_secs(20));
        }

        #[test]
        fn a_picture_is_stored_whole_or_not_at_all() {
            let dir = scratch("store");
            let cache = dir.join("cache").join("previews").join("k.png");
            assert!(store(&cache, PNG_1X1));
            assert_eq!(std::fs::read(&cache).unwrap(), PNG_1X1);
            assert!(store(&cache, b"again"), "a newer picture replaces the older one");
            assert_eq!(std::fs::read(&cache).unwrap(), b"again");
            assert!(!dir.join("cache").join("previews").join("k.part").exists());
            let blocked = dir.join("block");
            std::fs::write(&blocked, "a file where the directory should be").unwrap();
            assert!(!store(&blocked.join("k.png"), PNG_1X1), "a cache path whose directory cannot be made is not stored");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
}
