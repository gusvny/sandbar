use super::*;

fn diff_has_files(tt: &TaskTab, repo: &str) -> bool {
    tt.diffs.get(repo).and_then(|d| d.as_ref().ok()).is_some_and(|d| !diff::files(d).is_empty())
}

struct FileRow {
    path: String,
    additions: Option<u64>,
    deletions: Option<u64>,
    letter: Option<&'static str>,
}

pub(super) fn changes_section(app: &mut Shell, id: &str, task: &Task, changes: &[ChangeSummary], tt: &TaskTab, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let shown = taskpane::changes_shown(task);
    let moved_on = taskpane::candidate_moved_on(task);
    if shown == taskpane::ChangesShown::Worktree {
        let worktree = taskpane::worktree_changes(task);
        let repos: Vec<&crate::model::LiveChange> = worktree.iter().filter(|c| !c.files.is_empty() || diff_has_files(tt, &c.repo)).collect();
        let mut col = div().flex().flex_col().gap(SPACE_2);
        let repo = tt.diff_repo.as_ref().filter(|r| repos.iter().any(|c| &c.repo == *r)).cloned().or_else(|| repos.first().map(|c| c.repo.clone())).unwrap_or_default();
        if repos.len() > 1 {
            col = col.child(repo_picker(id, &repos.iter().map(|c| c.repo.clone()).collect::<Vec<_>>(), &repo, t, cx));
        }
        let Some(c) = repos.into_iter().find(|c| c.repo == repo) else { return div().into_any_element() };
        let rows: Vec<FileRow> = c.files.iter().map(|f| FileRow { path: f.path.clone(), additions: f.additions, deletions: f.deletions, letter: Some(live::status_letter(&f.status)) }).collect();
        if moved_on {
            col = col.child(kit::small(strings::t("task.changes_moved_on"), t.warn).whitespace_normal());
        }
        if let Some(wt) = task.worktree.as_ref().and_then(|ws| ws.iter().find(|w| w.repo == c.repo)).filter(|w| w.truncated || w.total_files > w.files.len()) {
            let total = wt.total_files.max(wt.files.len());
            col = col.child(kit::small(strings::tf("task.changes_capped", &[("shown", &rows.len().to_string()), ("total", &total.to_string())]), t.muted).whitespace_normal());
        }
        col = col.child(panes(app, id, &repo, &rows, c.additions, c.deletions, strings::t("task.changes_so_far"), tt, t, cx));
        return col.into_any_element();
    }
    if shown == taskpane::ChangesShown::Candidate {
        let repos: Vec<String> = changes.iter().map(|c| c.repo.clone()).collect();
        let repo = tt.diff_repo.as_ref().filter(|r| repos.contains(r)).cloned().or_else(|| repos.first().cloned()).unwrap_or_default();
        let Some(c) = changes.iter().find(|c| c.repo == repo) else { return div().into_any_element() };
        let mut col = div().flex().flex_col().gap(SPACE_2);
        if repos.len() > 1 {
            col = col.child(repo_picker(id, &repos, &repo, t, cx));
        }
        let rows: Vec<FileRow> = c.files.iter().map(|f| FileRow { path: f.path.clone(), additions: Some(f.additions), deletions: Some(f.deletions), letter: None }).collect();
        col = col.child(kit::small(strings::t("task.changes_candidate_note"), t.muted).whitespace_normal());
        if moved_on {
            col = col.child(kit::small(strings::t("task.changes_moved_on"), t.warn).whitespace_normal());
        }
        col = col.child(panes(app, id, &repo, &rows, c.additions, c.deletions, strings::t("task.changes"), tt, t, cx));
        return col.into_any_element();
    }
    let title = if shown == taskpane::ChangesShown::RoundNotYet { strings::t("task.changes_so_far") } else { strings::t("task.changes") };
    let words = taskpane::changes_note(task).unwrap_or_else(|| {
        if !task.is_open() {
            return strings::t("task.no_changes").to_owned();
        }
        match shown {
            taskpane::ChangesShown::RoundNotYet => strings::t("task.changes_round_not_yet").to_owned(),
            _ => strings::t("task.changes_candidate_empty").to_owned(),
        }
    });
    div()
        .id("task-changes")
        .debug_selector(|| "task-changes".to_owned())
        .flex()
        .flex_col()
        .gap(SPACE_1)
        .child(kit::group_header("task-changes", title, None, None, t))
        .child(kit::body(words, t.muted))
        .into_any_element()
}

fn repo_picker(id: &str, repos: &[String], shown: &str, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let mut picker = div().flex().items_center().gap(SPACE_2).child(kit::small(strings::t("tab.menu.repositories"), t.muted));
    for r in repos {
        let on = r == shown;
        let (id2, r2) = (id.to_owned(), r.clone());
        let selector = format!("diff-repo-{r}");
        picker = picker.child(
            div()
                .id(ElementId::Name(format!("diff-repo-{}", r).into()))
                .debug_selector(move || selector.clone())
                .px(SPACE_2)
                .py(px(2.))
                .rounded_md()
                .border_1()
                .border_color(if on { t.accent } else { t.line })
                .bg(if on { t.tint(t.accent, 0.12) } else { t.bg })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::SelectDiffRepo(id2.clone(), r2.clone()), cx)))
                .child(kit::mono(r.clone(), TYPE_SMALL, if on { t.text } else { t.muted })),
        );
    }
    picker.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn panes(app: &mut Shell, id: &str, repo: &str, rows: &[FileRow], adds: u64, dels: u64, title: &'static str, tt: &TaskTab, t: &Theme, cx: &mut Context<Shell>) -> AnyElement {
    let sections = match tt.diffs.get(repo) {
        Some(Ok(d)) => diff::files(d),
        _ => Vec::new(),
    };
    let mut paths: Vec<String> = rows.iter().map(|f| f.path.clone()).filter(|p| !p.trim().is_empty()).collect();
    for (p, _) in &sections {
        if !paths.iter().any(|x| x == p) {
            paths.push(p.clone());
        }
    }
    let picked = tt.diff_file.get(repo).filter(|p| paths.iter().any(|x| x == *p)).cloned().or_else(|| paths.first().cloned());
    let counts = (!rows.is_empty()).then(|| {
        let files_word = strings::count("n.files", rows.len() as u64, "file", "files");
        strings::tf("task.changes_counts", &[("add", &adds.to_string()), ("del", &dels.to_string()), ("files", &files_word)])
    });

    let mut list = div().w(px(260.)).flex_shrink_0().flex().flex_col().bg(t.panel).border_r_1().border_color(t.line);
    list = list.child(
        div()
            .flex()
            .items_center()
            .gap(SPACE_2)
            .px(SPACE_3)
            .py(SPACE_2)
            .border_b_1()
            .border_color(t.line)
            .child(kit::small(title, t.muted).font_weight(FontWeight::SEMIBOLD))
            .child(div().flex_1())
            .children(counts.map(|c| kit::mono(c, TYPE_SMALL, t.muted))),
    );
    for path in &paths {
        let row = rows.iter().find(|f| &f.path == path);
        let (add, del) = row.map(|f| (f.additions, f.deletions)).unwrap_or((None, None));
        let selected = picked.as_deref() == Some(path.as_str());
        let (id_task, id_repo, id_path) = (id.to_owned(), repo.to_owned(), path.clone());
        let row_id = format!("diff-file-{repo}-{path}");
        let counts = |v: Option<u64>, sign: &'static str, colour: Hsla| match v {
            Some(n) => kit::mono(format!("{sign}{n}"), TYPE_SMALL, colour),
            None => kit::mono("·", TYPE_SMALL, colour),
        };
        let row = div()
            .id(ElementId::Name(format!("row-{row_id}").into()))
            .debug_selector({
                let row_id = row_id.clone();
                move || row_id.clone()
            })
            .flex()
            .items_center()
            .gap(SPACE_2)
            .px(SPACE_3)
            .py(SPACE_1)
            .cursor_pointer()
            .hover(|s| s.bg(t.bg))
            .when(selected, |d| d.bg(t.tint(t.accent, 0.10)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dispatch(Msg::SelectDiffFile(id_task.clone(), id_repo.clone(), id_path.clone()), cx)))
            .children(row.and_then(|f| f.letter).map(|l| kit::mono(l.to_owned(), TYPE_SMALL, status_colour(l, t)).flex_shrink_0()))
            .child(kit::mono(path.clone(), TYPE_SMALL, if selected { t.text } else { t.muted }).flex_1().min_w_0().whitespace_nowrap().overflow_hidden())
            .child(div().flex().items_center().gap(SPACE_1).flex_shrink_0().child(counts(add, "+", t.ok)).child(counts(del, "−", t.bad)));
        list = list.child(row);
    }

    let mut pane = div().flex_1().min_w_0().flex().flex_col().bg(t.bg).overflow_hidden();
    let shown: Option<Vec<AnyElement>> = match tt.diffs.get(repo) {
        Some(Ok(d)) if !d.trim().is_empty() => match picked.as_ref().and_then(|p| sections.iter().find(|(x, _)| x == p)) {
            Some((_, text)) => Some(diff_lines(text, t)),
            None if sections.is_empty() => Some(diff_lines(d, t)),
            None => None,
        },
        _ => None,
    };
    match (shown, tt.diffs.get(repo)) {
        (Some(lines), _) => {
            pane = pane.child(
                div().flex().items_center().gap(SPACE_2).px(SPACE_3).py(SPACE_1).border_b_1().border_color(t.line).bg(t.panel)
                    .child(kit::mono(picked.clone().unwrap_or_default(), TYPE_SMALL, t.muted))
                    .child(div().flex_1())
                    .child(div().id("diff-copy").debug_selector(|| "diff-copy".to_owned()).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.write_clipboard(Some(Source::TaskDiff), cx))).child(kit::secondary(rail::flash_word(app, Source::TaskDiff), t).text_size(TYPE_SMALL))),
            );
            pane = pane.children(lines);
        }
        (_, Some(Ok(_))) => pane = pane.child(div().p(SPACE_3).child(kit::small(strings::t("task.no_diff"), t.muted))),
        (_, Some(Err(e))) => pane = pane.child(div().p(SPACE_3).child(kit::small(e.clone(), t.bad).whitespace_normal())),
        (_, None) => pane = pane.child(div().p(SPACE_3).child(kit::small(strings::t("rail.loading"), t.muted))),
    }
    div()
        .id("task-changes")
        .debug_selector(|| "task-changes".to_owned())
        .w_full()
        .flex()
        .rounded_md()
        .border_1()
        .border_color(t.line)
        .overflow_hidden()
        .bg(t.bg)
        .child(list)
        .child(pane)
        .into_any_element()
}

fn status_colour(letter: &str, t: &Theme) -> Hsla {
    match letter {
        "A" => t.ok,
        "D" => t.bad,
        _ => t.accent,
    }
}

pub fn diff_lines(d: &str, t: &Theme) -> Vec<AnyElement> {
    let mut old = 0i64;
    let mut new = 0i64;
    d.lines()
        .enumerate()
        .map(|(i, l)| {
            let row = div().id(i).flex().items_start();
            if l.starts_with("@@") {
                let (o, n) = hunk_start(l);
                old = o;
                new = n;
                return row.bg(t.panel).px(SPACE_3).py(px(1.)).child(kit::mono(l.to_owned(), TYPE_SMALL, t.muted)).into_any_element();
            }
            if l.starts_with("---") || l.starts_with("+++") || l.starts_with("diff") || l.starts_with("index") {
                return row.bg(t.panel).px(SPACE_3).py(px(1.)).child(kit::mono(l.to_owned(), TYPE_SMALL, t.muted)).into_any_element();
            }
            let (bg, color, old_no, new_no, code) = if let Some(code) = l.strip_prefix('-') {
                let n = old.to_string();
                old += 1;
                (t.tint(t.bad, 0.15), t.text, n, String::new(), strings::tf("diff.removed", &[("code", code)]))
            } else if let Some(code) = l.strip_prefix('+') {
                let n = new.to_string();
                new += 1;
                (t.tint(t.ok, 0.15), t.text, String::new(), n, strings::tf("diff.added", &[("code", code)]))
            } else {
                let code = l.strip_prefix(' ').unwrap_or(l);
                let (o, n) = (old.to_string(), new.to_string());
                old += 1;
                new += 1;
                (t.bg, t.text, o, n, code.to_owned())
            };
            row.bg(bg)
                .child(div().w(px(38.)).flex_shrink_0().pr(px(6.)).text_right().child(kit::mono(old_no, TYPE_SMALL, t.muted.opacity(0.55))))
                .child(div().w(px(38.)).flex_shrink_0().pr(px(6.)).text_right().child(kit::mono(new_no, TYPE_SMALL, t.muted.opacity(0.55))))
                .child(div().flex_1().min_w_0().child(kit::mono(code, TYPE_SMALL, color)))
                .into_any_element()
        })
        .collect()
}

fn hunk_start(l: &str) -> (i64, i64) {
    let mut old = 0;
    let mut new = 0;
    for part in l.split_whitespace() {
        let start = |p: &str| p[1..].split(',').next().unwrap_or("0").parse::<i64>().unwrap_or(0);
        if let Some(rest) = part.strip_prefix('-') {
            if !rest.is_empty() {
                old = start(part);
            }
        } else if let Some(rest) = part.strip_prefix('+') {
            if !rest.is_empty() {
                new = start(part);
            }
        }
    }
    (old, new)
}
