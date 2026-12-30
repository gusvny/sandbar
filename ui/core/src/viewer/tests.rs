use http::header::CONTENT_TYPE;

use super::*;

fn assets_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/viewer/assets")
}

fn walk(dir: &std::path::Path, prefix: &str, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let name = format!("{prefix}{}", path.file_name().unwrap().to_string_lossy());
        if path.is_dir() {
            walk(&path, &format!("{name}/"), out);
        } else {
            out.push(name);
        }
    }
}

fn the_fake_asset(name: &str) -> Option<&'static [u8]> {
    (name == "three/three.module.js").then_some(&b"export {}"[..])
}

#[test]
fn kind_of_an_extension() {
    let cases: &[(&str, Kind)] = &[
        ("logo.svg", Kind::Svg),
        ("cube.3mf", Kind::Model(Model::ThreeMf)),
        ("part.stl", Kind::Model(Model::Stl)),
        ("model.obj", Kind::Model(Model::Obj)),
        ("scene.glb", Kind::Model(Model::Glb)),
        ("scene.gltf", Kind::Model(Model::Gltf)),
        ("paper.pdf", Kind::Pdf),
        ("letter.docx", Kind::Office(Office::Docx)),
        ("books.xlsx", Kind::Office(Office::Xlsx)),
        ("deck.pptx", Kind::Office(Office::Pptx)),
        ("rows.csv", Kind::Csv),
        ("C:/data/ROWS.CSV", Kind::Csv),
    ];
    for (path, kind) in cases {
        assert_eq!(Kind::of(path), Some(*kind), "{path}");
        assert!(!kind.word().is_empty());
    }
    let mut pages: Vec<(Kind, &str)> = Vec::new();
    for (_, kind) in cases {
        if !pages.iter().any(|(seen, _)| seen == kind) {
            pages.push((*kind, kind.id()));
        }
    }
    let ids: std::collections::BTreeSet<&str> = pages.iter().map(|(_, id)| *id).collect();
    assert_eq!(ids.len(), pages.len(), "every kind the page shows has an id of its own: {ids:?}");
    for path in ["README.txt", "main.rs", "data.tsv", "a.tar.gz", "noext", ".png", "x.doc", "x.xls", "x.ppt", ""] {
        assert_eq!(Kind::of(path), None, "{path}");
    }
    for picture in ["photo.png", "PHOTO.JPG", "a/b/c.jpeg", "anim.gif", "x.webp", "x.bmp", "x.tif"] {
        assert_eq!(Kind::of(picture), None, "{picture}: a picture is shown inline by the chat and the Files tab, not by the page");
    }
    for paged in [Kind::Pdf, Kind::Office(Office::Docx), Kind::Office(Office::Pptx)] {
        assert!(paged.is_paged());
    }
    for unpaged in [Kind::Svg, Kind::Office(Office::Xlsx), Kind::Csv] {
        assert!(!unpaged.is_paged());
    }
    assert!(Kind::Model(Model::Stl).is_model() && !Kind::Pdf.is_model());
}

#[test]
fn a_target_by_its_path() {
    let t = Target::of("/Users/me/Files/Report final.PDF").unwrap();
    assert_eq!(t.name(), "Report final.PDF");
    assert_eq!(t.kind, Kind::Pdf);
    assert_eq!(t.url("dark"), "sandbar://viewer/index.html?kind=pdf&theme=dark");
    assert_eq!(Target::of("/x/y/logo.svg").unwrap().url("light"), "sandbar://viewer/index.html?kind=svg&theme=light");
    assert_eq!(Target::of("/x/y/part.STL").unwrap().kind, Kind::Model(Model::Stl));
    assert!(Target::of("/x/y/notes.txt").is_none());
    assert!(Target::of("/x/y/archive.zip").is_none());
    assert!(Target::of("/x/y/photo.png").is_none(), "a picture is not the page's");
}

#[test]
fn what_a_uri_asks_for() {
    assert_eq!(serve::parse("sandbar://viewer/index.html?kind=pdf&theme=light"), Some(serve::Ask::Page));
    assert_eq!(serve::parse("sandbar://viewer/index.html"), Some(serve::Ask::Page));
    assert_eq!(serve::parse("sandbar://viewer/"), Some(serve::Ask::Page));
    assert_eq!(serve::parse("sandbar://viewer/viewer.js"), Some(serve::Ask::Script));
    assert_eq!(serve::parse("sandbar://viewer/viewer.css"), Some(serve::Ask::Style));
    assert_eq!(serve::parse("sandbar://viewer/file"), Some(serve::Ask::File));
    assert_eq!(serve::parse("sandbar://viewer/assets/three/three.module.js"), Some(serve::Ask::Asset("three/three.module.js".into())));
    assert_eq!(serve::parse("sandbar://viewer/assets/ooxml/docx%20viewer.mjs"), Some(serve::Ask::Asset("ooxml/docx viewer.mjs".into())));
    assert_eq!(serve::parse("sandbar://viewer/assets/../../etc/passwd"), Some(serve::Ask::Asset("../../etc/passwd".into())));
    assert_eq!(serve::parse("sandbar://viewer/other.html"), None);
    assert_eq!(serve::parse("sandbar://viewer/assetsX/three.module.js"), None);
    assert_eq!(serve::parse("sandbar://ws/etc/passwd"), None);
    assert_eq!(serve::parse("https://viewer/index.html"), None);
    assert_eq!(serve::parse("file:///etc/passwd"), None);
    assert_eq!(serve::parse("sandbar://viewer"), None);
}

#[test]
fn the_page_gets_the_page_the_listed_assets_and_only_its_file() {
    let dir = std::env::temp_dir().join(format!("sandbar-viewer-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("doc.pdf");
    std::fs::write(&file, b"%PDF-1.4 test").unwrap();
    let target = Target::of(&file).unwrap();
    let get = |uri: &str| serve::respond(&target, uri, &the_fake_asset);
    let page = get("sandbar://viewer/index.html?kind=pdf&theme=dark");
    assert_eq!(page.status().as_u16(), 200);
    assert_eq!(page.headers().get(CONTENT_TYPE).unwrap(), "text/html; charset=utf-8");
    assert_eq!(page.body().as_ref(), serve::DOCUMENT.as_bytes());
    let script = get("sandbar://viewer/viewer.js");
    assert_eq!(script.status().as_u16(), 200);
    assert_eq!(script.body().as_ref(), SCRIPT.as_bytes());
    assert_eq!(get("sandbar://viewer/viewer.css").body().as_ref(), STYLE.as_bytes());
    let asset = get("sandbar://viewer/assets/three/three.module.js");
    assert_eq!((asset.status().as_u16(), asset.body().as_ref()), (200, &b"export {}"[..]));
    assert_eq!(asset.headers().get(CONTENT_TYPE).unwrap(), "text/javascript; charset=utf-8");
    assert_eq!(get("sandbar://viewer/assets/three/three.core.js").status().as_u16(), 404, "a listed file the bundle has no bytes for is not served");
    assert_eq!(get("sandbar://viewer/assets/nope.js").status().as_u16(), 404);
    assert_eq!(get("sandbar://viewer/assets/../../etc/passwd").status().as_u16(), 404);
    assert_eq!(get("sandbar://viewer/../etc/passwd").status().as_u16(), 404);
    let shown = get("sandbar://viewer/file");
    assert_eq!((shown.status().as_u16(), shown.body().as_ref()), (200, &b"%PDF-1.4 test"[..]));
    assert_eq!(shown.headers().get(CONTENT_TYPE).unwrap(), "application/pdf");
    std::fs::remove_file(&file).unwrap();
    assert_eq!(get("sandbar://viewer/file").status().as_u16(), 404, "the file is read when asked for, so one that is gone is not served");
    std::fs::remove_dir(&dir).unwrap();
}

#[test]
fn a_file_above_the_preview_cap_is_refused_with_the_reason() {
    let dir = std::env::temp_dir().join(format!("sandbar-viewer-cap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("big.pdf");
    let spare = std::fs::File::create(&file).unwrap();
    spare.set_len(crate::previews::CAP + 1).unwrap();
    drop(spare);
    let target = Target::of(&file).unwrap();
    let shown = serve::respond(&target, "sandbar://viewer/file", &the_fake_asset);
    assert_eq!(shown.status().as_u16(), 413);
    assert_eq!(shown.body().as_ref(), crate::previews::refusal(crate::previews::CAP + 1).unwrap().as_bytes());
    let spare = std::fs::OpenOptions::new().write(true).open(&file).unwrap();
    spare.set_len(64).unwrap();
    drop(spare);
    assert_eq!(serve::respond(&target, "sandbar://viewer/file", &the_fake_asset).status().as_u16(), 200, "a file within the cap is still served");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_mime_for_every_vendored_kind() {
    assert_eq!(assets::mime("ooxml/docx_parser_bg.wasm"), "application/wasm");
    assert_eq!(assets::mime("three/three.module.js"), "text/javascript; charset=utf-8");
    assert_eq!(assets::mime("pdfjs/pdf.mjs"), "text/javascript; charset=utf-8");
    assert_eq!(assets::mime("pdfjs/wasm/openjpeg.wasm"), "application/wasm");
    assert!(assets::mime("pdfjs/standard_fonts/FoxitSans.pfb").starts_with("application/x-font"));
    assert!(assets::mime("ooxml/LICENSE").is_ascii());
}

#[test]
fn every_vendored_file_is_listed_and_every_listed_file_is_vendored() {
    let mut on_disk = Vec::new();
    walk(&assets_dir(), "", &mut on_disk);
    on_disk.sort();
    let listed: Vec<String> = assets::NAMES.iter().map(|s| s.to_string()).collect();
    assert_eq!(on_disk, listed, "the directory and the list differ");
    for name in listed {
        assert!(!name.contains("..") && name.is_ascii() && !name.starts_with('/'), "{name}");
        assert!(assets::listed(name.as_str()), "{name}");
        let size = std::fs::metadata(assets_dir().join(&name)).unwrap().len();
        assert!(size > 0, "{name} is empty");
    }
    assert!(!assets::listed("nope.js"));
}

#[test]
fn the_page_names_no_remote_url_and_only_vendored_files() {
    for (what, text) in [("index.html", serve::DOCUMENT), ("viewer.js", SCRIPT), ("viewer.css", STYLE)] {
        assert!(!text.contains("http:") && !text.contains("https:") && !text.contains("://"), "{what} names a remote URL");
    }
    assert!(serve::DOCUMENT.contains("default-src 'self'"), "the page's content policy keeps every load local");
    let mut tokens = Vec::new();
    for text in [serve::DOCUMENT, SCRIPT, STYLE] {
        let mut rest = text;
        while let Some(at) = rest.find("assets/") {
            rest = &rest[at..];
            let token: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || "_.-/".contains(*c)).collect();
            let token = token.trim_end_matches('/');
            if !token.is_empty() {
                tokens.push(token.to_owned());
            }
            rest = &rest[token.len().min(rest.len())..];
        }
    }
    assert!(tokens.iter().any(|t| t == "assets/three/three.module.js"));
    assert!(tokens.iter().any(|t| t == "assets/ooxml/docx.mjs"));
    assert!(tokens.iter().any(|t| t == "assets/pdfjs/cmaps"));
    for token in &tokens {
        let name = token.strip_prefix("assets/").unwrap();
        let file = assets::listed(name);
        let directory = assets::NAMES.iter().any(|n| n.starts_with(&format!("{name}/")));
        assert!(file || directory, "the page names {token}, which is not vendored");
    }
}

#[test]
fn the_pages_messages() {
    assert_eq!(ipc(r#"{"t":"ready","pages":12,"page":0}"#), Some(Ipc::Ready { pages: 12, page: 0 }));
    assert_eq!(ipc(r#"{"t":"page","page":3}"#), Some(Ipc::Page(3)));
    assert_eq!(ipc(r#"{"t":"rows","shown":500,"total":20000}"#), Some(Ipc::Rows { shown: 500, total: 20000 }));
    assert_eq!(ipc(r#"{"t":"rows","shown":500}"#), None, "a count without its total says nothing");
    assert_eq!(ipc(r#"{"t":"failed","why":"not a pdf"}"#), Some(Ipc::Failed("not a pdf".into())));
    assert_eq!(ipc(r#"{"t":"esc"}"#), Some(Ipc::Escape));
    assert_eq!(ipc(r#"{"t":"typing","v":true}"#), Some(Ipc::Typing(true)));
    assert_eq!(ipc(r#"{"t":"wheel","dy":12}"#), None, "the bridge's wheel is not the viewer's");
    assert_eq!(ipc("not json"), None);
    assert_eq!(ipc(r#"{"t":"ready","pages":"x"}"#), None);
}

#[test]
fn the_scripts_the_window_sends() {
    assert_eq!(go(2), "window.sandbar.go(2);");
    assert_eq!(reset(), "window.sandbar.reset();");
    assert_eq!(wire(true), "window.sandbar.wire(true);");
    for name in ["go", "reset", "wire"] {
        let call = format!("{}(", name);
        assert!(SCRIPT.contains(&call), "the page has no {name}");
    }
}

#[test]
fn where_the_page_may_go() {
    assert!(serve::stays("sandbar://viewer/index.html?kind=pdf&theme=light"));
    assert!(serve::stays("about:blank"));
    assert!(!serve::stays("sandbar://ws/secret"));
    assert!(!serve::stays("https://example.org/"));
    assert!(!serve::stays("file:///etc/passwd"));
    assert!(!serve::stays("sandbar://viewer-other/x"));
}

#[test]
fn a_csv_is_served_as_the_table_the_page_draws_cut_at_the_rows() {
    let dir = std::env::temp_dir().join(format!("sandbar-viewer-csv-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("rows.csv");
    let mut text = String::from("id,note\n");
    for n in 0..20_000 {
        text.push_str(&format!("{n},\"row, {n}\"\n"));
    }
    std::fs::write(&file, &text).unwrap();
    let target = Target::of(&file).unwrap();
    assert_eq!(target.kind, Kind::Csv);
    let shown = serve::respond(&target, "sandbar://viewer/file", &the_fake_asset);
    assert_eq!(shown.status().as_u16(), 200);
    assert_eq!(shown.headers().get(CONTENT_TYPE).unwrap(), "application/json", "the page reads a table, not the file's text");
    let sheet: sheet::Sheet = serde_json::from_slice(shown.body().as_ref()).unwrap();
    assert_eq!(sheet.header, ["id", "note"]);
    assert_eq!(sheet.rows.len(), sheet::ROWS);
    assert_eq!(sheet.total, 20_000);
    assert_eq!(crate::strings::rows_line(sheet.rows.len(), sheet.total).as_deref(), Some("first 500 rows of 20000"));
    assert_eq!(target.url("light"), "sandbar://viewer/index.html?kind=csv&theme=light", "the page is asked for the csv kind");

    std::fs::write(&file, "a;b\n1;2\n").unwrap();
    let whole = serve::respond(&target, "sandbar://viewer/file", &the_fake_asset);
    let small: sheet::Sheet = serde_json::from_slice(whole.body().as_ref()).unwrap();
    assert_eq!(small.header, ["a", "b"], "a short sheet is whole, with its separator read off the header");
    assert_eq!(small.rows, [vec!["1".to_owned(), "2".to_owned()]]);
    assert_eq!(small.total, 1);
    assert_eq!(crate::strings::rows_line(small.rows.len(), small.total), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn markdown_extensions_are_a_native_viewer_kind() {
    for name in ["notes.md", "notes.MD", "notes.markdown", "notes.MaRkDoWn"] {
        assert_eq!(Kind::of(name), Some(Kind::Markdown), "{name} is markdown");
        let target = Target::of(format!("/tmp/{name}")).expect("markdown has a target");
        assert_eq!(target.kind.id(), "markdown");
        assert_eq!(target.kind.word(), crate::strings::t("file.kind.markdown"));
        assert!(!target.kind.is_paged() && !target.kind.is_model());
    }
    assert_eq!(Kind::of("notes.txt"), None);
    assert_eq!(Kind::of("notes.zip"), None);
}
