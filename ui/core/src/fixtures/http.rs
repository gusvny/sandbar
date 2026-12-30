use super::*;

pub(super) fn not_found(req: &Request) -> (u16, &'static str, String) {
    (404, "application/json", json!({"error": "no-such-route", "message": format!("{} {}", req.method, req.path)}).to_string())
}

pub(super) fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == name).then(|| super::percent::percent_decode(v))
    })
}
