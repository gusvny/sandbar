pub mod assets;
pub mod serve;
pub mod sheet;

use std::path::{Path, PathBuf};

pub const SCHEME: &str = crate::livehtml::SCHEME;

pub const HOST: &str = "viewer";

pub const PAGE: &str = "index.html";

pub const SCRIPT: &str = include_str!("../../assets/viewer/viewer.js");
pub const STYLE: &str = include_str!("../../assets/viewer/viewer.css");

pub const FILE_URL: &str = "file";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    ThreeMf,
    Stl,
    Obj,
    Glb,
    Gltf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Office {
    Docx,
    Xlsx,
    Pptx,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Svg,
    Model(Model),
    Pdf,
    Office(Office),
    Csv,
    Markdown,
}

impl Kind {
    pub fn of(path: &str) -> Option<Kind> {
        let ext = Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
        Some(match ext.as_str() {
            "svg" => Kind::Svg,
            "3mf" => Kind::Model(Model::ThreeMf),
            "stl" => Kind::Model(Model::Stl),
            "obj" => Kind::Model(Model::Obj),
            "glb" => Kind::Model(Model::Glb),
            "gltf" => Kind::Model(Model::Gltf),
            "pdf" => Kind::Pdf,
            "docx" => Kind::Office(Office::Docx),
            "xlsx" => Kind::Office(Office::Xlsx),
            "pptx" => Kind::Office(Office::Pptx),
            "csv" => Kind::Csv,
            "md" | "markdown" => Kind::Markdown,
            _ => return None,
        })
    }

    pub fn id(&self) -> &'static str {
        match self {
            Kind::Svg => "svg",
            Kind::Model(Model::ThreeMf) => "3mf",
            Kind::Model(Model::Stl) => "stl",
            Kind::Model(Model::Obj) => "obj",
            Kind::Model(Model::Glb) => "glb",
            Kind::Model(Model::Gltf) => "gltf",
            Kind::Pdf => "pdf",
            Kind::Office(Office::Docx) => "docx",
            Kind::Office(Office::Xlsx) => "xlsx",
            Kind::Office(Office::Pptx) => "pptx",
            Kind::Csv => "csv",
            Kind::Markdown => "markdown",
        }
    }

    pub fn word(&self) -> &'static str {
        crate::strings::t(match self {
            Kind::Svg => "file.kind.svg",
            Kind::Model(Model::ThreeMf) => "file.kind.3mf",
            Kind::Model(Model::Stl) => "file.kind.stl",
            Kind::Model(Model::Obj) => "file.kind.obj",
            Kind::Model(Model::Glb) => "file.kind.glb",
            Kind::Model(Model::Gltf) => "file.kind.gltf",
            Kind::Pdf => "file.kind.pdf",
            Kind::Office(Office::Docx) => "file.kind.docx",
            Kind::Office(Office::Xlsx) => "file.kind.xlsx",
            Kind::Office(Office::Pptx) => "file.kind.pptx",
            Kind::Csv => "file.kind.csv",
            Kind::Markdown => "file.kind.markdown",
        })
    }

    pub fn is_paged(&self) -> bool {
        matches!(self, Kind::Pdf | Kind::Office(Office::Docx | Office::Pptx))
    }

    pub fn is_model(&self) -> bool {
        matches!(self, Kind::Model(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    pub kind: Kind,
}

impl Target {
    pub fn of(path: impl Into<PathBuf>) -> Option<Target> {
        let path = path.into();
        let kind = Kind::of(&path.to_string_lossy())?;
        Some(Target { path, kind })
    }

    pub fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.path.to_string_lossy().into_owned())
    }

    pub fn url(&self, theme: &str) -> String {
        format!("{SCHEME}://{HOST}/{PAGE}?kind={}&theme={}", self.kind.id(), theme)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ipc {
    Ready { pages: usize, page: usize },
    Page(usize),
    Rows { shown: usize, total: usize },
    Failed(String),
    Escape,
    Typing(bool),
}

pub fn ipc(body: &str) -> Option<Ipc> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let count = |k: &str| v.get(k)?.as_u64().map(|n| n as usize);
    Some(match v.get("t")?.as_str()? {
        "ready" => Ipc::Ready { pages: count("pages")?, page: count("page")? },
        "page" => Ipc::Page(count("page")?),
        "rows" => Ipc::Rows { shown: count("shown")?, total: count("total")? },
        "failed" => Ipc::Failed(v.get("why")?.as_str()?.to_owned()),
        "esc" => Ipc::Escape,
        "typing" => Ipc::Typing(v.get("v")?.as_bool()?),
        _ => return None,
    })
}

pub fn go(n: usize) -> String {
    format!("window.sandbar.go({n});")
}

pub fn reset() -> String {
    "window.sandbar.reset();".to_owned()
}

pub fn wire(on: bool) -> String {
    format!("window.sandbar.wire({on});")
}

#[cfg(test)]
mod tests;
