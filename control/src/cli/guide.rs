#![allow(unreachable_pub)]
use anyhow::bail;

use crate::guide::Guide;

pub(crate) fn text(guide: &Guide, rest: &[String]) -> anyhow::Result<String> {
    if rest.len() > 1 {
        bail!("usage: sandbar guide [topic]");
    }
    crate::guide::text(guide, rest.first().map(String::as_str))
}

pub fn run(rest: &[String]) -> anyhow::Result<()> {
    print!("{}", text(&crate::guide::resolve(), rest)?);
    Ok(())
}
