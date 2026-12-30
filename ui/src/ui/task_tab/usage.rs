use super::*;


pub(super) fn usage_rows(usage: &crate::usage::TaskUsage, t: &Theme) -> AnyElement {
    let mut col = div().flex().flex_col().gap(SPACE_1).debug_selector(|| "task-usage-rows".to_owned());
    for (i, bucket) in usage.buckets.iter().enumerate() {
        let selector = format!("task-usage-{i}");
        let colour = if bucket.over_cap { t.warn } else { t.text };
        col = col.child(kit::small(bucket.words(), colour).debug_selector(move || selector.clone()));
    }
    col.child(kit::small(usage.total_words(), t.muted).debug_selector(|| "task-usage-total".to_owned())).into_any_element()
}
