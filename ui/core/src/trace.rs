use crate::state::AssistantPart;
use crate::toolrow::{is_job_row, ToolGroup};

pub const LIVE_ROWS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoldRow {
    pub steps: usize,
    pub settled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fold {
    pub hide: usize,
    pub row: Option<FoldRow>,
}

pub fn anchors(parts: &[AssistantPart], groups: &[ToolGroup]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < parts.len() {
        if let Some(group) = groups.iter().find(|g| g.first_part == at) {
            out.push(at);
            at = group.end_part;
            continue;
        }
        if matches!(parts.get(at), Some(AssistantPart::Tool(tool)) if !is_job_row(tool)) {
            out.push(at);
        }
        at += 1;
    }
    out
}

pub fn any_failed(parts: &[AssistantPart]) -> bool {
    parts.iter().any(|part| matches!(part, AssistantPart::Tool(tool) if tool.failed))
}

pub fn fold(live: bool, anchors: usize, failed: bool, opened: bool) -> Fold {
    if failed || anchors < 2 {
        return Fold { hide: 0, row: None };
    }
    if live {
        if anchors <= LIVE_ROWS {
            return Fold { hide: 0, row: None };
        }
        let hidden = anchors - LIVE_ROWS;
        return Fold { hide: if opened { 0 } else { hidden }, row: Some(FoldRow { steps: hidden, settled: false }) };
    }
    Fold { hide: if opened { 0 } else { anchors }, row: Some(FoldRow { steps: anchors, settled: true }) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ToolRow;

    fn ended(name: &str, arg: &str, result: &str) -> AssistantPart {
        let mut row = ToolRow::start(name, arg, 1_000);
        row.finish(result, 2_000);
        AssistantPart::Tool(row)
    }

    fn job() -> AssistantPart {
        AssistantPart::Tool(ToolRow::start("job 7", "cargo test", 1_000))
    }

    fn text(body: &str) -> AssistantPart {
        AssistantPart::Text(body.to_owned())
    }

    fn settled(steps: usize) -> Fold {
        fold(false, steps, false, false)
    }

    #[test]
    fn a_trace_of_one_step_is_not_folded() {
        assert_eq!(settled(1), Fold { hide: 0, row: None });
        assert_eq!(settled(0), Fold { hide: 0, row: None });
    }

    #[test]
    fn a_settled_turn_folds_every_step_into_one_row() {
        assert_eq!(settled(2), Fold { hide: 2, row: Some(FoldRow { steps: 2, settled: true }) }, "two rows are the least a trace folds at");
        let f = settled(4);
        assert_eq!(f.hide, 4, "nothing of a settled trace shows until it is opened");
        assert_eq!(f.row, Some(FoldRow { steps: 4, settled: true }));
    }

    #[test]
    fn opening_a_settled_trace_shows_its_rows_and_keeps_the_row() {
        let f = fold(false, 4, false, true);
        assert_eq!(f.hide, 0);
        assert_eq!(f.row, Some(FoldRow { steps: 4, settled: true }), "the row is the way back");
    }

    #[test]
    fn a_failure_is_never_folded() {
        assert_eq!(fold(false, 4, true, false), Fold { hide: 0, row: None });
        assert_eq!(fold(true, 9, true, false), Fold { hide: 0, row: None });
        assert_eq!(fold(false, 4, true, true), Fold { hide: 0, row: None });
    }

    #[test]
    fn a_running_turn_keeps_its_last_three_rows_live() {
        assert_eq!(fold(true, 3, false, false), Fold { hide: 0, row: None });
        assert_eq!(fold(true, 4, false, false), Fold { hide: 1, row: Some(FoldRow { steps: 1, settled: false }) }, "the fourth row is the first the running turn folds");
        let f = fold(true, 6, false, false);
        assert_eq!(f.hide, 3);
        assert_eq!(f.row, Some(FoldRow { steps: 3, settled: false }));
        let opened = fold(true, 6, false, true);
        assert_eq!(opened.hide, 0);
        assert_eq!(opened.row, Some(FoldRow { steps: 3, settled: false }));
    }

    #[test]
    fn anchors_count_a_folded_group_once_and_skip_jobs() {
        let parts = vec![
            text("reading"),
            ended("read", "a.rs", "ok"),
            ended("read", "b.rs", "ok"),
            ended("bash", "ls", "27 files"),
            job(),
            AssistantPart::Thinking("hmm".into()),
            ended("open_task", "Design the fold", "{\"id\": \"261205-1io6\"}"),
        ];
        let groups = crate::toolrow::tool_groups(&parts);
        let at = anchors(&parts, &groups);
        assert_eq!(at, vec![1, 6], "the finished calls fold into the group at 1; the job and the thinking are no rows; the opened task's row is one");
    }

    #[test]
    fn an_opened_task_is_a_step_row_and_folds_with_its_turn() {
        let opened = "{\"id\": \"261205-1io6\", \"title\": \"Design the fold\", \"state\": \"running\"}";
        let parts = vec![ended("open_task", "Design the fold", opened), ended("open_task", "Design the fold", opened)];
        let groups = crate::toolrow::tool_groups(&parts);
        assert_eq!(anchors(&parts, &groups), vec![0, 1], "a turn that only opened tasks is two rows of its trace");
        assert_eq!(fold(false, 2, any_failed(&parts), false), Fold { hide: 2, row: Some(FoldRow { steps: 2, settled: true }) }, "and folds into one summary row like any other");
    }

    #[test]
    fn a_failed_call_inside_a_message_is_seen() {
        let mut row = ToolRow::start("bash", "cargo test", 1_000);
        row.finish("error: expected one of `!` or `::`, found `)`", 2_000);
        assert!(any_failed(&[text("run"), AssistantPart::Tool(row)]));
        assert!(!any_failed(&[text("run"), ended("bash", "ls", "27 files")]));
    }
}
