const BUBBLE_PAD_X: f32 = 13.;

const BUBBLE_PAD_Y: f32 = 9.;

fn cjk_and_latin(n: usize) -> String {
    let mut text = String::new();
    while text.chars().count() < n {
        text.push_str("中文与Latin混排individual个mock，");
    }
    text.chars().take(n).collect()
}

fn wrapped_conversation(h: &mut Harness) -> (String, String) {
    let cjk = cjk_and_latin(180);
    let ascii = "a".repeat(300);
    let paragraph = "The transcript wraps this paragraph with `cargo test --locked --features ui-tests` inline, and keeps every following word on a line that fits inside the assistant column, never past its right edge.";
    h.fake.push_message("s-kelp", "user", &cjk, None);
    h.fake.push_message("s-kelp", "user", &ascii, None);
    h.fake.push_message("s-kelp", "assistant", paragraph, Some("done"));
    h.fake.push_message("s-kelp", "user", "ok", None);
    h.dispatch(Msg::PickSession("harbor".into(), "s-kelp".into()));
    (cjk, ascii)
}

fn assert_user_message_inside_its_bubble(h: &mut Harness, where_: &str, bubble_id: &str, needle: &str) {
    let text = h.text_bounds(needle).unwrap_or_else(|| panic!("{where_}: the message is drawn:\n{}", h.text_snapshot()));
    let bubble = h.bounds(bubble_id);
    assert!(text.is_contained_within(&bubble), "{where_}: every line lies inside the bubble: text {text:?} bubble {bubble:?}");
    assert!(text.size.height >= px(40.), "{where_}: the message wraps to two or more lines: text {text:?}");
    let inner_width = f32::from(bubble.size.width) - 2. * BUBBLE_PAD_X;
    assert!((f32::from(text.size.width) - inner_width).abs() <= 1., "{where_}: the text wraps at the bubble's inner width: text {text:?} bubble {bubble:?}");
    let inner_height = f32::from(bubble.size.height) - 2. * BUBBLE_PAD_Y;
    assert!((f32::from(text.size.height) - inner_height).abs() <= 1., "{where_}: the bubble's height is the text's plus the vertical padding: text {text:?} bubble {bubble:?}");
}

fn assert_assistant_message_inside_its_column(h: &mut Harness, where_: &str, needle: &str, code: &str) {
    let text = h.text_bounds(needle).unwrap_or_else(|| panic!("{where_}: the assistant paragraph is drawn:\n{}", h.text_snapshot()));
    let column = h.bounds("assistant-msg-2");
    assert!(text.is_contained_within(&column), "{where_}: every line lies inside the column: text {text:?} column {column:?}");
    assert!(text.size.height >= px(40.), "{where_}: the paragraph wraps to two or more lines: text {text:?}");
    assert!((f32::from(text.size.width) - f32::from(column.size.width)).abs() <= 1., "{where_}: the paragraph takes the column's width: text {text:?} column {column:?}");
    assert!(h.has_text(code), "{where_}: the inline code is drawn in the paragraph:\n{}", h.text_snapshot());
}

#[gpui::test]
fn a_wrapped_message_stays_inside_its_bubble_at_the_hosts_window(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "wrapped-1440", W, H);
    let (cjk, ascii) = wrapped_conversation(&mut h);

    assert_user_message_inside_its_bubble(&mut h, "at 1440 × 900, the CJK+Latin message", "user-bubble-0", &cjk);
    assert_user_message_inside_its_bubble(&mut h, "at 1440 × 900, the word-free ASCII message", "user-bubble-1", &ascii);
    assert_assistant_message_inside_its_column(&mut h, "at 1440 × 900", "The transcript wraps this paragraph", "cargo test --locked --features ui-tests");
    assert!(h.bounds("user-bubble-3").size.width < px(200.), "a one-line message keeps a compact bubble");
}

#[gpui::test]
fn a_wrapped_message_stays_inside_its_bubble_at_the_smallest_window(cx: &mut TestAppContext) {
    let mut h = Harness::open(cx, "wrapped-900", 900., 700.);
    h.dispatch(Msg::RailResize(360.0, 900.0));
    let (cjk, ascii) = wrapped_conversation(&mut h);

    assert_user_message_inside_its_bubble(&mut h, "at 900 × 700, the CJK+Latin message", "user-bubble-0", &cjk);
    assert_user_message_inside_its_bubble(&mut h, "at 900 × 700, the word-free ASCII message", "user-bubble-1", &ascii);
    assert_assistant_message_inside_its_column(&mut h, "at 900 × 700", "The transcript wraps this paragraph", "cargo test --locked --features ui-tests");
    assert!(h.bounds("user-bubble-3").size.width < px(200.), "a one-line message keeps a compact bubble");
}

const PARAGRAPH: &str = "The divider between the centre and the rail follows the mouse";

fn assert_column(h: &mut Harness, where_: &str) {
    use sandbar_ui::ui::chat::{COLUMN_MAX, GUTTER_LEFT, GUTTER_RIGHT};
    let pane = h.bounds("chat-pane");
    let sidebar = h.bounds("session-sidebar");
    let column = h.bounds("chat-column");
    assert!((pane.left() - sidebar.right()).abs() <= px(0.5), "{where_}: the pane starts where the sidebar ends: pane {pane:?} sidebar {sidebar:?}");
    let room = f32::from(pane.size.width) - GUTTER_LEFT - GUTTER_RIGHT;
    assert!((f32::from(column.size.width) - room.min(COLUMN_MAX)).abs() <= 0.5, "{where_}: the column is the pane minus its gutters, never past the maximum: column {column:?} pane {pane:?}");
    assert!((column.left() - (pane.left() + px(GUTTER_LEFT))).abs() <= px(0.5), "{where_}: the column starts a fixed gutter after the sidebar, on the left: column {column:?} pane {pane:?}");
    assert!(pane.right() - column.right() >= px(GUTTER_RIGHT) - px(0.5), "{where_}: the right gutter holds the Copy control: column {column:?} pane {pane:?}");

    let painted = h.painted();
    let prose = painted.iter().find(|p| p.text.contains(PARAGRAPH)).unwrap_or_else(|| panic!("{where_}: the paragraph is drawn:\n{}", h.text_snapshot()));
    let hundred: String = prose.text.chars().take(100).collect();
    let hundred = h.text_width(&hundred, 14.);
    assert!(prose.bounds.size.width <= hundred + px(0.5), "{where_}: the paragraph's measure is under 100 characters of its own text: {} vs {hundred:?}", f32::from(prose.bounds.size.width));
    assert!(prose.bounds.size.width <= sandbar_ui::ui::markdown::PROSE_MEASURE + px(0.5), "{where_}: …and under the measure: {} vs {:?}", f32::from(prose.bounds.size.width), f32::from(sandbar_ui::ui::markdown::PROSE_MEASURE));
    assert!((prose.bounds.left() - column.left()).abs() <= px(0.5), "{where_}: the paragraph starts at the column's left edge (nothing to its left): prose {:?} column {:?}", prose.bounds, column);
    assert!(prose.bounds.right() <= column.right() + px(0.5), "{where_}: …and stays inside it: prose {:?} column {:?}", prose.bounds, column);

    let copy = h.bounds("copy-Assistant(1)");
    assert!(copy.left() >= prose.bounds.right(), "{where_}: the Copy control is to the right of the text: copy {copy:?} prose {:?}", prose.bounds);
    assert!((copy.top() - prose.bounds.top()).abs() <= px(1.), "{where_}: …at the block's top: copy {copy:?} prose {:?}", prose.bounds);
    assert!(copy.right() <= pane.right(), "{where_}: …and inside the pane: copy {copy:?} pane {pane:?}", );
    assert_no_text_under(h, copy, where_);

    let code = h.bounds("code-md-1-0-1");
    assert!((code.size.width - column.size.width).abs() <= px(0.5) && (code.left() - column.left()).abs() <= px(0.5), "{where_}: the code block spans the column: code {code:?} column {column:?}");

    let composer = h.bounds("chat-composer");
    assert!((composer.size.width - pane.size.width).abs() <= px(0.5) && (composer.bottom() - pane.bottom()).abs() <= px(0.5), "{where_}: the composer lies over the pane's foot, as wide as the pane: composer {composer:?} pane {pane:?}");
    let field = h.bounds("chat-box");
    let card = h.bounds("composer-card");
    let inset = f32::from(field.left() - column.left());
    assert!((card.left() - column.left()).abs() <= px(0.5) && inset > 0. && inset <= 12., "{where_}: the composer's card is flush with the column and the field sits just inside it: field {field:?} card {card:?} column {column:?}");
    assert!(field.right() > column.center().x, "{where_}: the composer's field runs across the column: field {field:?} column {column:?}");
}

#[gpui::test]
fn the_chat_column_fills_the_middle_pane_at_both_window_sizes(cx: &mut TestAppContext) {
    let mut h = open_orca(cx, "chat-column", W, H);
    assert_column(&mut h, "at 1440 × 900");
    let narrow = h.bounds("chat-column").size.width;

    h.resize(2200., 1300.);
    assert_column(&mut h, "at 2200 × 1300");
    let wide = h.bounds("chat-column").size.width;
    assert!((wide - narrow - px(2200. - 1440.)).abs() <= px(1.), "the pane follows the window: the column grew by the window's 760 px: {narrow:?} -> {wide:?}");

    h.resize(3000., 1800.);
    assert_column(&mut h, "at 3000 × 1800");
    let column = h.bounds("chat-column");
    let pane = h.bounds("chat-pane");
    assert!((column.size.width - px(sandbar_ui::ui::chat::COLUMN_MAX)).abs() <= px(0.5), "the column stops at its maximum however wide the pane is: {column:?}");
    assert!(pane.right() - column.right() > px(400.), "…and the rest of the pane on the right stays empty: column {column:?} pane {pane:?}");
}

#[gpui::test]
fn the_chat_column_takes_the_room_the_rail_gives_up(cx: &mut TestAppContext) {
    let mut h = open_orca(cx, "rail-room", W, H);
    let before = h.bounds("chat-column");
    let pane_before = h.bounds("chat-pane");

    let grip = h.bounds("rail-grip");
    let from = grip.center();
    h.drag(from, point(from.x + px(120.), from.y));
    assert_eq!(h.read(|s| s.state.rail_width()), 520.0, "the rail is 120 px narrower while dragged");

    let after = h.bounds("chat-column");
    let pane_after = h.bounds("chat-pane");
    assert!((after.size.width - before.size.width - px(120.)).abs() <= px(1.), "the column widened by the 120 px the rail gave up: before {before:?} after {after:?}");
    assert!((pane_after.right() - pane_before.right() - px(120.)).abs() <= px(1.), "…because the pane's right edge moved with the divider: before {pane_before:?} after {pane_after:?}");
    assert!((after.left() - before.left()).abs() <= px(0.5), "…and its left edge stayed a fixed gutter after the sidebar: before {before:?} after {after:?}");
    assert_column(&mut h, "with the rail narrower");
}

#[gpui::test]
fn a_wide_table_scrolls_sideways_with_the_wheel_and_keeps_its_header_and_column_minimums(cx: &mut TestAppContext) {
    let mut h = open_orca(cx, "table-scroll", W, H);
    let table = h.bounds("table-md-1-0-2");
    let content = h.bounds("table-content-md-1-0-2");
    let column = h.bounds("chat-column");
    assert!(content.size.width > table.size.width + px(100.), "the six-column table is wider than its box: content {content:?} box {table:?}");
    assert!((table.size.width - (column.size.width - px(2.))).abs() <= px(1.) && (table.left() - column.left() - px(1.)).abs() <= px(1.), "the box is the column (inside the table's own border): box {table:?} column {column:?}");

    let six = h.text_width("000000", 12.5);
    let headers = ["Part", "File", "Lines", "Before", "After", "Notes"];
    let painted = h.painted();
    let in_table = |p: &sandbar_ui::ui::record::PaintedText| p.bounds.top() >= table.top() - px(1.) && p.bounds.bottom() <= table.bottom() + px(1.);
    for word in headers {
        let cell = painted.iter().find(|p| in_table(p) && p.text == word).unwrap_or_else(|| panic!("the header cell {word:?} is drawn:\n{}", h.text_snapshot()));
        assert_eq!(cell.weight, FontWeight::BOLD, "the header row is bold: {word:?}");
        assert!(cell.bounds.size.width + px(0.5) >= six, "no cell is narrower than six characters: {word:?} is {:?} wide, six are {six:?}", cell.bounds.size.width);
    }
    let face = |text: &str| painted.iter().find(|p| in_table(p) && p.text == text).map(|p| p.family.to_string()).unwrap_or_else(|| panic!("{text:?} is drawn"));
    assert_eq!(face("ui/core/src/railgrip.rs"), "Menlo", "a path is monospace");
    assert_eq!(face("66"), "Menlo", "a number is monospace");
    assert_eq!(face("clamp"), ".AppleSystemUIFont", "a word is in the text face");
    assert_eq!(face("Before"), ".AppleSystemUIFont", "…as is the header");
    let wrapped = painted.iter().find(|p| in_table(p) && p.text.starts_with("The width stays between")).expect("the long cell wraps");
    assert_eq!(wrapped.family.as_ref(), ".AppleSystemUIFont");
    let leading = sandbar_ui::ui::markdown::CELL_LEADING;
    assert!(wrapped.bounds.size.height >= px(leading * 2. - 1.) && wrapped.bounds.size.height <= px(leading * 2. + 1.), "two lines at the table's line height: {:?}", wrapped.bounds.size.height);

    let notes = painted.iter().find(|p| in_table(p) && p.text == "Notes").expect("the last header is drawn");
    assert!(notes.bounds.right() > table.right() + px(100.), "the last column is cut off by the box's right edge: {:?} box {table:?}", notes.bounds);
    let shade = h.mark_bounds("table-shade-md-1-0-2").unwrap_or_else(|| panic!("the shade is drawn while more is to the right:\n{}", h.text_snapshot()));
    let shade_width = sandbar_ui::ui::markdown::SHADE_WIDTH;
    assert!((shade.right() - table.right()).abs() <= px(1.) && (table.right() - shade.left() - px(shade_width)).abs() <= px(1.), "the shade sits at the box's right edge, as wide as the view draws it: {shade:?} box {table:?}");
    let today_before = h.text_bounds("Today").expect("Today is drawn");

    let over = point(table.left() + px(60.), table.top() + px(30.));
    h.wheel(over, 1, 2.0);
    let x = h.read(|s| s.table_scroll("md-1-0-2").offset().x);
    assert!(x < px(0.) && x > h.read(|s| -s.table_scroll("md-1-0-2").max_offset().width), "a plain wheel tick over the table scrolled it sideways, part of the way: offset {x:?}");
    let today_after = h.text_bounds("Today").expect("Today is drawn");
    assert!(today_after.top() == today_before.top(), "…and the chat list under it stayed where it was: before {today_before:?} after {today_after:?}");

    let notes_before = h.text_bounds("Notes").expect("the last header is drawn");
    assert!(notes_before.right() > h.bounds("table-md-1-0-2").right(), "before the ticks the last column is still cut off: {notes_before:?}");
    h.wheel_x(over, 3, 10.0);
    let table = h.bounds("table-md-1-0-2");
    let notes = h.text_bounds("Notes").expect("the last header is drawn");
    assert!(notes.left() >= table.left() - px(1.) && notes.right() <= table.right() + px(1.), "three horizontal wheel ticks brought the last column into view: {notes:?} box {table:?}");
    assert!(h.mark_bounds("table-shade-md-1-0-2").is_none(), "no shade once nothing is left to the right:\n{}", h.text_snapshot());
    let today_end = h.text_bounds("Today").expect("Today is drawn");
    assert!(today_end.top() == today_before.top(), "the chat list still has not moved: before {today_before:?} after {today_end:?}");
}

#[gpui::test]
fn the_table_copies_as_markdown(cx: &mut TestAppContext) {
    let mut h = open_orca(cx, "table-copy", W, H);
    let at = h.bounds("table-copy-md-1-0-2").center();
    let said = click_and_wait_for_word(&mut h, at, "Copied", "Copy as Markdown", copy_flash_wait());
    let copied = h.clipboard_text().expect("the click put the table on the clipboard");
    assert!(copied.starts_with("| Part | File | Lines | Before | After | Notes |\n| --- | --- | --- | --- | --- | --- |\n| clamp | `ui/core/src/railgrip.rs` | 66 | 31 | 35 | The width stays between the rail's minimum and the centre's |\n"), "the table as Markdown, spans kept:\n{copied}");
    assert!(copied.lines().count() == 5, "three rows, a header and a separator:\n{copied}");
    assert!(said, "the control says so, instead of its word:\n{}", h.text_snapshot());
}
