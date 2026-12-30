#![cfg(feature = "ui-tests")]

use std::rc::Rc;

use gpui::{EntityInputHandler, TestAppContext};
use sandbar_ui::harness::Harness;
use sandbar_ui::panic_log;
use sandbar_ui::state::{Msg, RailTab};
use sandbar_ui::ui::input::TextField;

const W: f32 = 1440.;
const H: f32 = 900.;

fn knowledge_field(h: &mut Harness) -> gpui::Entity<TextField> {
    h.read(|shell| shell.knowledge_field.clone())
}

#[gpui::test]
fn a_range_past_the_end_replaces_only_what_is_there(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "input-past-end", W, H);
    let field = knowledge_field(&mut h);
    let (shown, actual, text) = h.with_window(|window, cx| {
        field.update(cx, |f, cx| {
            f.set_text("hello", cx);
            let mut actual = None;
            let shown = f.text_for_range(3..20, &mut actual, window, cx);
            f.replace_text_in_range(Some(3..20), "X", window, cx);
            (shown, actual, f.text())
        })
    });
    assert_eq!(shown.as_deref(), Some("lo"), "the text asked for past the end is the text that is there");
    assert_eq!(actual, Some(3..5), "and the range the field says it answered with is inside the text");
    assert_eq!(text, "helX", "the replacement kept what was before and after the clamped range");
}

#[gpui::test]
fn a_range_inside_a_multi_byte_character_never_splits_it(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "input-inside-char", W, H);
    let field = knowledge_field(&mut h);
    let text = h.with_window(|window, cx| {
        field.update(cx, |f, cx| {
            f.replace_and_mark_text_in_range(None, "a", None, window, cx);
            f.set_text("é", cx);
            f.replace_text_in_range(None, "X", window, cx);
            f.text()
        })
    });
    assert_eq!(text, "éX", "the mark left from the shorter text fell inside the character and was dropped");
}

#[gpui::test]
fn an_inverted_range_is_empty(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "input-inverted", W, H);
    let field = knowledge_field(&mut h);
    let (shown, actual, text) = h.with_window(|window, cx| {
        field.update(cx, |f, cx| {
            f.set_text("hello", cx);
            let mut actual = None;
            let shown = f.text_for_range(4..1, &mut actual, window, cx);
            f.replace_text_in_range(Some(4..1), "X", window, cx);
            (shown, actual, f.text())
        })
    });
    assert_eq!(shown.as_deref(), Some(""), "an inverted range holds no text");
    assert_eq!(actual, Some(4..4), "and is reported as empty at its start");
    assert_eq!(text, "hellXo", "the replacement inserted at the start of the empty range");
}

#[gpui::test]
fn a_marked_range_that_no_longer_fits_the_text_is_dropped(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "input-stale-mark", W, H);
    let field = knowledge_field(&mut h);
    let (typed, marked) = h.with_window(|window, cx| {
        field.update(cx, |f, cx| {
            f.replace_and_mark_text_in_range(None, "review", None, window, cx);
            f.set_text("hi", cx);
            f.replace_text_in_range(None, "X", window, cx);
            let typed = f.text();
            f.replace_and_mark_text_in_range(None, "Y", None, window, cx);
            (typed, f.text())
        })
    });
    assert_eq!(typed, "hiX", "the mark from the longer text no longer fits and the caret's place is used");
    assert_eq!(marked, "hiXY", "a composition that follows is marked at the caret too");
}

#[gpui::test]
fn a_marked_range_the_replaced_text_no_longer_fits_is_not_reported_to_the_platform(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "input-mark-reported", W, H);
    let field = knowledge_field(&mut h);
    let (composing, after_set, after_clear) = h.with_window(|window, cx| {
        field.update(cx, |f, cx| {
            f.replace_and_mark_text_in_range(None, "abc", None, window, cx);
            let composing = f.marked_text_range(window, cx);
            f.set_text("", cx);
            let after_set = f.marked_text_range(window, cx);
            f.replace_and_mark_text_in_range(None, "abc", None, window, cx);
            f.clear(cx);
            let after_clear = f.marked_text_range(window, cx);
            (composing, after_set, after_clear)
        })
    });
    assert_eq!(composing, Some(0..3), "the composition is reported while the text it was marked in is there");
    assert_eq!(after_set, None, "replacing the text ends it: the platform is not told of a mark in text that is gone");
    assert_eq!(after_clear, None, "and clearing the field ends it too");
}

#[gpui::test]
fn a_composition_the_frame_reset_wiped_does_not_kill_the_field(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "input-composition-reset", W, H);
    h.dispatch(Msg::ShowRail(RailTab::Knowledge));
    h.click("know-search");
    let field = knowledge_field(&mut h);
    h.with_window(|window, cx| field.update(cx, |f, cx| f.replace_and_mark_text_in_range(None, "r", None, window, cx)));
    h.pump();
    assert_eq!(h.with_window(|_, cx| field.read(cx).text()), "", "the frame reset the field to the draft the composition never reached");
    h.with_window(|window, cx| field.update(cx, |f, cx| f.replace_text_in_range(None, "r", window, cx)));
    assert_eq!(h.read(|shell| shell.state.knowledge.draft.clone()), "r", "the commit that followed went in at the caret");
}

#[gpui::test]
fn one_letter_typed_into_an_empty_field_is_taken(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "input-one-letter", W, H);
    let field = knowledge_field(&mut h);
    let (typed, marked) = h.with_window(|window, cx| {
        field.update(cx, |f, cx| {
            assert_eq!(f.text(), "", "the field starts empty");
            f.replace_text_in_range(None, "r", window, cx);
            let typed = f.text();
            f.replace_and_mark_text_in_range(None, "e", None, window, cx);
            (typed, f.text())
        })
    });
    assert_eq!(typed, "r", "the letter went in at the caret");
    assert_eq!(marked, "re", "and a composition on top of it");
}

#[gpui::test]
fn a_panic_in_the_text_input_callback_is_logged_and_the_window_stays_up(cx: &mut TestAppContext) {
    let log = std::env::temp_dir().join(format!("sandbar-ui-panic-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&log);
    let previous = std::panic::take_hook();
    panic_log::install(log.clone());
    let mut h = Harness::open(cx, "input-panic", W, H);
    h.dispatch(Msg::ShowRail(RailTab::Knowledge));
    h.click("know-search");
    let field = knowledge_field(&mut h);
    h.with_window(|_, cx| field.update(cx, |f, _| f.on_change = Some(Rc::new(|_, _| panic!("forced panic in the text-input callback")))));
    h.type_text("r");
    std::panic::set_hook(previous);
    let logged = std::fs::read_to_string(&log).unwrap_or_default();
    let _ = std::fs::remove_file(&log);

    assert!(logged.contains("forced panic in the text-input callback"), "the instance log holds the panic message: {logged:?}");
    assert!(logged.contains("input_handler.rs:"), "the instance log holds the location of the panic: {logged:?}");
    assert!(logged.lines().count() > 2, "the instance log holds a backtrace under the message and the location: {logged:?}");

    h.click("know-search");
    assert!(h.has_text("Unrelated notes"), "the window still takes a click and paints after the panic:\n{}", h.text_snapshot());
    h.type_text("e");
    assert_eq!(h.read(|shell| shell.state.knowledge.draft.clone()), "e", "the field still takes the next letter");
}
