#[test]
fn a_merge_candidate_is_never_sent_to_a_fix_task_nor_landed_for_an_item_no_receipt_decided() {
    let source = include_str!("merge.rs");
    let at = source.lines().map(str::trim_start).collect::<Vec<&str>>();
    let again = at.iter().position(|l| l.starts_with("ItemVerdict::Unmeasured { .. } if lost || (unmeasured_items && runs < UNMEASURED_RUNS) => {")).expect("the verifying starts an item that gave no verdict again, within the bound, and a lost heartbeat first by the rule that landed before it");
    let recorded = at.iter().position(|l| l.starts_with("ItemVerdict::Unmeasured { why, .. } => out.unmeasured.push((item, why)),")).expect("and at the bound the item is unmeasured, neither red nor green");
    let fix = at.iter().position(|l| *l == "if up_to_date && !reds.is_empty() {").expect("a fix task is opened for reds alone");
    let drops = (0..at.len().saturating_sub(2)).find(|&i| at[i] == "if !unmeasured.is_empty() {" && at[i + 1] == "landing = None;" && at[i + 2] == "}").expect("an unmeasured item drops the landing in hand, as a red candidate does");
    let waits = at.iter().position(|l| *l == "if landing.is_none() {").expect("so the approval wait stands behind the landing in hand");
    let continues = (0..at.len().saturating_sub(2)).find(|&i| at[i] == "if !unmeasured.is_empty() {" && at[i + 1].starts_with("reason = Some(unmeasured_reason(&unmeasured));") && at[i + 2] == "continue;").expect("an approval runs the verifying again; the merge never lands on an unmeasured item");
    let lands = at.iter().position(|l| l.starts_with("match ctx.execute_activity(Acts::merge, MergeIn")).expect("the merge lands after the wait");
    assert!(again < recorded && recorded < fix && fix < drops && drops < waits && waits < continues && continues < lands, "the order: run again within the bound, then unmeasured; reds alone open a fix task; the landing in hand is dropped before the wait, and an unmeasured item continues past it");
    assert!(source.contains("}, gate_options_for(timeout_s)).await;"), "the merge schedules verify with the one-attempt policy: the workflow owns the retry");
    assert!(source.contains("let unmeasured_items = ctx.patched(PATCH_MERGE_UNMEASURED_ITEMS);"), "an execution that began before the rule keeps its shape");
    assert!(source.contains("Err(e) if item_again && !again.contains(&step) && verify_runs_again(&e)"), "the verify-again rule of 261221-gqfN still decides a lost heartbeat's first start again, behind its own marker");
    assert_eq!(crate::types::PATCH_MERGE_UNMEASURED_ITEMS, "merge-v6-unmeasured-items");
    assert_eq!(crate::types::PATCH_UNMEASURED_ITEMS, "quickdev-v18-unmeasured-items");
    let quickdev = include_str!("quickdev.rs");
    let reads: Vec<&str> = quickdev.lines().map(str::trim).filter(|l| l.contains("ctx.patched(PATCH_UNMEASURED_ITEMS)")).collect();
    assert_eq!(reads, vec!["let unmeasured = ctx.patched(PATCH_UNMEASURED_ITEMS);"], "the quickdev reads its marker once, after the verify-again marker that landed before it: {reads:#?}");
}
