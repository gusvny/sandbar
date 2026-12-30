use crate::attach::Uploaded;

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
pub struct SentFile {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub media_type: String,
    #[serde(default, alias = "size")]
    pub bytes: u64,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Text,
    Sheet,
    Archive,
    Model,
    Media,
    File,
}

const TEXT_TYPES: &[&str] = &["text/", "application/json", "application/jsonl", "application/yaml", "application/toml", "application/xml", "application/javascript", "application/x-sh", "application/x-ruby", "application/x-python-code", "application/typescript"];
const CODE_EXTENSIONS: &[&str] = &["rs", "py", "ts", "tsx", "js", "jsx", "mjs", "json", "jsonl", "yaml", "yml", "toml", "sh", "bash", "zsh", "fish", "html", "htm", "css", "csv", "tsv", "md", "markdown", "txt", "log", "c", "h", "cpp", "hpp", "cs", "go", "java", "kt", "rb", "php", "swift", "m", "mm", "sql", "lua", "vim", "ini", "cfg", "conf", "env", "dockerfile", "makefile", "lock", "scad", "gcode", "svg"];
const MODEL_EXTENSIONS: &[&str] = &["3mf", "stl", "obj", "step", "stp", "gltf", "glb", "blend", "fcstd", "iges", "igs", "ply", "fbx", "dae", "sldprt", "sldasm", "ipt", "iam", "catpart", "iges"];
const ARCHIVE_EXTENSIONS: &[&str] = &["zip", "gz", "tgz", "tar", "7z", "rar", "bz2", "xz", "zst"];
const MEDIA_EXTENSIONS: &[&str] = &["mp3", "wav", "flac", "m4a", "ogg", "aac", "mp4", "mov", "webm", "mkv", "avi"];
const SHEET_EXTENSIONS: &[&str] = &["xlsx", "ods", "csv", "tsv", "numbers", "pptx", "odp", "key", "docx", "odt", "doc", "pages", "pdf", "rtf", "epub"];

impl SentFile {
    pub fn is_picture(&self) -> bool {
        matches!(self.media_type.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp")
    }

    pub fn extension(&self) -> String {
        let base = self.name.rsplit(['/']).next().unwrap_or(&self.name);
        match base.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => ext.to_ascii_lowercase(),
            _ if self.media_type == "application/octet-stream" => String::new(),
            _ => self.media_type.rsplit('/').next().unwrap_or("").trim_start_matches("x-").to_ascii_lowercase(),
        }
    }

    pub fn kind(&self) -> Kind {
        if self.is_picture() {
            return Kind::Picture;
        }
        let ext = self.extension();
        if MODEL_EXTENSIONS.contains(&ext.as_str()) {
            Kind::Model
        } else if ARCHIVE_EXTENSIONS.contains(&ext.as_str()) {
            Kind::Archive
        } else if MEDIA_EXTENSIONS.contains(&ext.as_str()) {
            Kind::Media
        } else if SHEET_EXTENSIONS.contains(&ext.as_str()) {
            Kind::Sheet
        } else if TEXT_TYPES.iter().any(|t| self.media_type.starts_with(t)) || CODE_EXTENSIONS.contains(&ext.as_str()) {
            Kind::Text
        } else {
            Kind::File
        }
    }

    pub fn badge(&self) -> String {
        let ext = self.extension();
        let word = if ext.is_empty() { match self.kind() { Kind::Model => "3D".to_owned(), Kind::Archive => "ZIP".to_owned(), Kind::Media => "MEDIA".to_owned(), _ => "FILE".to_owned() } } else { ext.to_ascii_uppercase() };
        word.chars().take(4).collect()
    }

    pub fn is_text(&self) -> bool {
        self.kind() == Kind::Text
    }

    pub fn size_words(&self) -> String {
        crate::attach::size_words(self.bytes)
    }

    pub fn label(&self) -> String {
        let kind = match self.kind() {
            Kind::Picture => "picture",
            Kind::Text => "text",
            Kind::Sheet => "document",
            Kind::Archive => "archive",
            Kind::Model => "model",
            Kind::Media => "media",
            Kind::File => "file",
        };
        format!("{} · {} · {}", self.name, kind, self.size_words())
    }
}

impl From<&Uploaded> for SentFile {
    fn from(u: &Uploaded) -> SentFile {
        SentFile { id: u.id.clone(), name: u.name.clone(), media_type: u.media_type.clone(), bytes: u.bytes, note: u.note.clone(), path: u.path.clone() }
    }
}

pub fn files_of(rows: &[Uploaded]) -> std::collections::BTreeMap<String, SentFile> {
    rows.iter().filter(|u| u.is_sent()).map(|u| (u.id.clone(), SentFile::from(u))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, media_type: &str) -> SentFile {
        SentFile { name: name.into(), media_type: media_type.into(), ..Default::default() }
    }

    #[test]
    fn a_sent_file_reads_from_the_stream_frame_and_from_the_session_row() {
        let from_stream: SentFile = serde_json::from_value(serde_json::json!({"id": "a1", "name": "render.png", "media_type": "image/png", "size": 72, "note": "the render", "path": "/d/a1.png"})).unwrap();
        assert_eq!((from_stream.id.as_str(), from_stream.bytes, from_stream.note.as_deref(), from_stream.path.as_str()), ("a1", 72, Some("the render"), "/d/a1.png"));
        let from_row: SentFile = serde_json::from_value(serde_json::json!({"id": "a1", "name": "n.3mf", "media_type": "model/3mf", "bytes": 9})).unwrap();
        assert_eq!((from_row.bytes, from_row.note.as_deref(), from_row.path.as_str()), (9, None, ""));
        let rows = vec![Uploaded { id: "p".into(), name: "paste.png".into(), media_type: "image/png".into(), bytes: 3, ..Default::default() }, Uploaded { id: "s".into(), name: "lid.3mf".into(), media_type: "model/3mf".into(), bytes: 5, from: "assistant".into(), note: Some("lid".into()), path: "/d/s.3mf".into() }];
        let files = files_of(&rows);
        assert_eq!(files.len(), 1, "only the assistant's rows are sent files");
        assert_eq!((files["s"].name.as_str(), files["s"].note.as_deref(), files["s"].path.as_str()), ("lid.3mf", Some("lid"), "/d/s.3mf"));
    }

    #[test]
    fn kinds_and_badges_follow_the_extension_then_the_media_type() {
        assert_eq!(file("Widget Part.3MF", "model/3mf").kind(), Kind::Model);
        assert_eq!(file("Widget Part.3MF", "model/3mf").badge(), "3MF");
        assert_eq!(file("a.STL", "application/octet-stream").badge(), "STL");
        assert_eq!(file("a.zip", "application/zip").kind(), Kind::Archive);
        assert_eq!(file("clip.mov", "video/quicktime").kind(), Kind::Media);
        assert_eq!(file("costs.xlsx", "application/octet-stream").kind(), Kind::Sheet);
        assert_eq!(file("costs.xlsx", "application/octet-stream").badge(), "XLSX");
        assert_eq!(file("paper.pdf", "application/pdf").kind(), Kind::Sheet);
        assert_eq!(file("notes.txt", "text/plain").kind(), Kind::Text);
        assert_eq!(file("main.rs", "application/octet-stream").kind(), Kind::Text);
        assert_eq!(file("README", "application/octet-stream").kind(), Kind::File);
        assert_eq!(file("README", "application/octet-stream").badge(), "FILE");
        assert_eq!(file("x.longextension", "application/octet-stream").badge(), "LONG", "a badge is at most four characters");
        assert_eq!(file("out/", "model/3mf").badge(), "3MF", "a name that ends in a slash falls back to the media type");
        assert!(file("p.png", "image/png").is_picture() && file("p.svg", "image/svg+xml").kind() == Kind::Text);
        assert!(file("n.md", "text/markdown").is_text() && !file("w.3mf", "model/3mf").is_text());
        let sized = SentFile { bytes: 1_500_000, name: "big.png".into(), media_type: "image/png".into(), ..Default::default() };
        assert_eq!(sized.size_words(), "1.50M");
        assert_eq!(sized.label(), "big.png · picture · 1.50M");
    }
}
