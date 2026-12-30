//! `sandbar events [-f]`: the event stream, one line per event. Without `-f` it prints what
//! happened so far; with `-f` it keeps following (the API long-polls).
#![allow(unreachable_pub)]
use anyhow::bail;

use crate::cli::args::Args;
use crate::cli::client::{Api, arr, change_pairs};

fn one_line(e: &serde_json::Value) -> String {
    let at = e.get("at").and_then(serde_json::Value::as_str).unwrap_or("");
    let hm = at.get(11..19).unwrap_or(at);
    format!("#{:>4} {hm}  {:<12} {:<8} {}", e.get("id").and_then(serde_json::Value::as_u64).unwrap_or(0), e.get("task").and_then(serde_json::Value::as_str).unwrap_or(""), e.get("kind").and_then(serde_json::Value::as_str).unwrap_or(""), change_pairs(e.get("change").unwrap_or(&serde_json::Value::Null)))
}

pub async fn run(a: Args, api: &Api) -> anyhow::Result<()> {
    a.check(&["f", "since"], &[])?;
    let since: u64 = a.value("since").map(|s| s.parse()).transpose().map_err(|_| anyhow::anyhow!("--since must be an event id"))?.unwrap_or(0);
    if !a.has("f") {
        let v = api.events(since).await?;
        for e in arr(&v, "events") {
            println!("{}", one_line(e));
        }
        return Ok(());
    }
    let mut next = since;
    loop {
        let v = api.events(next).await?;
        for e in arr(&v, "events") {
            println!("{}", one_line(e));
            next = e.get("id").and_then(serde_json::Value::as_u64).unwrap_or(next);
        }
        if api.status_or_none().await.is_none() {
            bail!("the control plane went away");
        }
    }
}
