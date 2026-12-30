use std::borrow::Cow;

use http::header::CONTENT_TYPE;

use super::{assets, sheet, Kind, Target, FILE_URL, HOST, PAGE, SCHEME, SCRIPT, STYLE};

pub const DOCUMENT: &str = include_str!("../../../assets/viewer/index.html");

const JSON: &str = "application/json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Page,
    Script,
    Style,
    Asset(String),
    File,
}

pub fn parse(uri: &str) -> Option<Ask> {
    let rest = uri.strip_prefix(SCHEME)?.strip_prefix("://")?;
    let (host, path) = rest.split_once('/')?;
    if host != HOST {
        return None;
    }
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let path = path.trim_end_matches('/');
    Some(match path {
        "" | PAGE => Ask::Page,
        "viewer.js" => Ask::Script,
        "viewer.css" => Ask::Style,
        FILE_URL => Ask::File,
        other => Ask::Asset(crate::livehtml::percent_decode(other.strip_prefix("assets/")?)),
    })
}

pub fn respond(target: &Target, uri: &str, asset: &dyn Fn(&str) -> Option<&'static [u8]>) -> http::Response<Cow<'static, [u8]>> {
    let not_found = |body: &'static str| http::Response::builder().status(404).header(CONTENT_TYPE, "text/plain").body(Cow::Borrowed(body.as_bytes())).unwrap();
    let ok = |mime: &'static str, body: Cow<'static, [u8]>| http::Response::builder().status(200).header(CONTENT_TYPE, mime).body(body).unwrap();
    let refused = |reason: &str| http::Response::builder().status(413).header(CONTENT_TYPE, "text/plain").body(Cow::Owned(reason.as_bytes().to_vec())).unwrap();
    match parse(uri) {
        None => not_found("no such page"),
        Some(Ask::Page) => ok(crate::livehtml::mime(PAGE), Cow::Borrowed(DOCUMENT.as_bytes())),
        Some(Ask::Script) => ok(crate::livehtml::mime("viewer.js"), Cow::Borrowed(SCRIPT.as_bytes())),
        Some(Ask::Style) => ok(crate::livehtml::mime("viewer.css"), Cow::Borrowed(STYLE.as_bytes())),
        Some(Ask::Asset(name)) => match assets::listed(&name).then(|| asset(&name)).flatten() {
            Some(bytes) => ok(assets::mime(&name), Cow::Borrowed(bytes)),
            None => not_found("not vendored"),
        },
        Some(Ask::File) => match std::fs::metadata(&target.path).map(|meta| meta.len()).ok().and_then(crate::previews::refusal) {
            Some(reason) => refused(&reason),
            None => match std::fs::read(&target.path) {
                Ok(bytes) if target.kind == Kind::Csv => ok(JSON, Cow::Owned(sheet_json(&bytes))),
                Ok(bytes) => ok(crate::livehtml::mime(&target.name()), Cow::Owned(bytes)),
                Err(_) => not_found("not found"),
            },
        },
    }
}

pub fn sheet_json(bytes: &[u8]) -> Vec<u8> {
    serde_json::to_vec(&sheet::table(bytes)).unwrap_or_default()
}

pub fn stays(uri: &str) -> bool {
    uri == "about:blank" || uri.starts_with(&format!("{SCHEME}://{HOST}/"))
}
