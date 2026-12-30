//! `sandbar history backfill <project> [--dry-run]`: add the current front matter to history
//! files written before it existed. The command only edits files in the knowledge checkout;
//! it never stages or commits anything (the reviewer lands the change on record).
#![allow(unreachable_pub)]
use std::path::Path;

use anyhow::{Context as _, bail};

use crate::cli::args::Args;
use crate::cli::paths::Paths;
use crate::knowledge;
use crate::project;
use crate::store::Store;

pub fn backfill(a: Args) -> anyhow::Result<()> {
    a.check(&["dry-run"], &[])?;
    if a.pos.len() > 1 {
        bail!("usage: sandbar history backfill <project> [--dry-run]");
    }
    let Some(id) = a.pos(0) else {
        bail!("usage: sandbar history backfill <project> [--dry-run]");
    };
    let dry = a.has("dry-run");
    let paths = Paths::new()?;
    let store = Store::open_read_only(&paths.home)?;
    let p = store
        .project(id)?
        .with_context(|| format!("project {id:?} is not registered"))?;
    let loaded = project::load_workspace(Path::new(&p.workspace)).map_err(|r| anyhow::anyhow!("{r}"))?;
    let plan = knowledge::plan_backfill(&loaded, &store)?;
    let mut changed = 0;
    for f in &plan {
        match &f.new_text {
            Some(_) => {
                changed += 1;
                if dry {
                    println!("would add front matter to {} (task {}{})", f.path.display(), f.task_id, if f.found { "" } else { ", task record not found" });
                } else {
                    println!("add front matter to {} (task {}{})", f.path.display(), f.task_id, if f.found { "" } else { ", task record not found" });
                }
            }
            None => println!("{}: {}", f.path.display(), f.reason),
        }
    }
    if dry {
        println!("dry run: {} file(s) would change; nothing written", changed);
    } else {
        let written = knowledge::apply_backfill(&plan)?;
        println!("{} file(s) changed; nothing committed", written);
    }
    Ok(())
}
