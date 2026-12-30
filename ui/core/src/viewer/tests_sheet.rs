use super::*;

fn rows(text: &str) -> Sheet {
    table(text.as_bytes())
}

#[test]
fn the_first_record_is_the_header_and_the_rest_are_the_rows() {
    let sheet = rows("name,size\nlid,12\nbox,30\n");
    assert_eq!(sheet.header, ["name", "size"]);
    assert_eq!(sheet.rows, [["lid", "12"], ["box", "30"]]);
    assert_eq!(sheet.total, 2, "the count is of the rows, not the header");
}

#[test]
fn quotes_quotes_and_line_breaks_inside_quotes() {
    let sheet = rows("a,b\r\n\"x, y\",\"say \"\"hi\"\"\"\r\n\"two\nlines\",2\r\nlast,no newline");
    assert_eq!(sheet.header, ["a", "b"]);
    assert_eq!(sheet.rows, [["x, y", "say \"hi\""], ["two\nlines", "2"], ["last", "no newline"]]);
    assert_eq!(sheet.total, 3);
    assert_eq!(rows("a,b\rc,d\r").rows, [["c", "d"]], "a lone carriage return ends the record too");
}

#[test]
fn a_blank_record_is_skipped_and_a_quoted_empty_cell_is_a_cell() {
    let sheet = rows("a,b\n\n1,\n\"\",2\n,,\n3,4\n\n");
    assert_eq!(sheet.rows, [["1", ""], ["", "2"], ["3", "4"]], "blank lines and rows of nothing but empty cells are not rows");
    assert_eq!(sheet.total, 3);
}

#[test]
fn the_separator_is_read_off_the_first_record() {
    assert_eq!(rows("a;b\n1;2\n").rows, [["1", "2"]]);
    assert_eq!(rows("a\tb\n1\t2\n").rows, [["1", "2"]]);
    assert_eq!(rows("a;b,c\nd;e,f\n").rows, [["d;e", "f"]], "a tie goes to the comma: the semicolon is a letter of a cell");
    assert_eq!(rows("\"a,b\";c\n1;2\n").rows, [["1", "2"]], "a comma inside quotes does not count, so the semicolon wins");
    assert_eq!(rows("\"a,b\";c\n1;2\n").header, ["a,b", "c"]);
    assert_eq!(delimiter(b"\"a,b\";c\n"), b';');
    assert_eq!(delimiter(b"a\tb\tc\nd;e\n"), b'\t', "the most of the three");
    assert_eq!(delimiter(b"a\n"), b',', "a single column is a comma file");
}

#[test]
fn the_byte_order_mark_is_dropped_and_bad_utf8_is_replaced() {
    let mut bytes = vec![0xef, 0xbb, 0xbf];
    bytes.extend_from_slice("a,b\n1,2\n".as_bytes());
    assert_eq!(table(&bytes).header, ["a", "b"]);
    let sheet = table(b"a,b\n1,\xff\xfe\n");
    assert_eq!(sheet.rows, [["1", "\u{fffd}\u{fffd}"]]);
}

#[test]
fn a_ragged_row_keeps_its_own_cells() {
    let sheet = rows("a,b,c\n1\n1,2,3,4\n");
    let ragged: Vec<Vec<String>> = vec![vec!["1".into()], vec!["1".into(), "2".into(), "3".into(), "4".into()]];
    assert_eq!(sheet.rows, ragged);
    assert_eq!(sheet.header, ["a", "b", "c"], "the header is not padded");
}

#[test]
fn the_table_is_cut_at_the_rows_and_the_rest_is_counted() {
    let mut text = String::from("n,note\n");
    for n in 0..20_000 {
        text.push_str(&format!("{n},\"row, {n}\"\n"));
    }
    let sheet = rows(&text);
    assert_eq!(sheet.rows.len(), ROWS, "the first {ROWS} rows are shown");
    assert_eq!(sheet.rows[0], ["0", "row, 0"]);
    assert_eq!(sheet.rows[ROWS - 1], [format!("{}", ROWS - 1), format!("row, {}", ROWS - 1)]);
    assert_eq!(sheet.total, 20_000, "every record after the header is counted, commas inside quotes and all");
    assert_eq!(crate::strings::rows_line(sheet.rows.len(), sheet.total).as_deref(), Some("first 500 rows of 20000"));

    let whole = rows("a\n1\n2\n");
    assert_eq!((whole.rows.len(), whole.total), (2, 2), "a sheet under the rows is whole");
    assert_eq!(crate::strings::rows_line(whole.rows.len(), whole.total), None, "so there is no line to say what is shown");
}

#[test]
fn a_huge_cell_is_cut_with_an_ellipsis() {
    let long: String = "x".repeat(CELL_CHARS + 7);
    let sheet = rows(&format!("a,b\n{long},short\n"));
    assert_eq!(sheet.rows[0][0].chars().count(), CELL_CHARS + 1);
    assert!(sheet.rows[0][0].ends_with('…'));
    assert_eq!(sheet.rows[0][1], "short", "the cells after it are whole");
    let exact: String = "y".repeat(CELL_CHARS);
    assert_eq!(rows(&format!("a\n{exact}\n")).rows[0][0], exact, "a cell at the limit is not cut");
}

#[test]
fn nothing_and_a_header_alone() {
    assert_eq!(table(b""), Sheet::default());
    assert_eq!(table(b"\n\n"), Sheet::default());
    assert_eq!(rows("a,b\n"), Sheet { header: vec!["a".into(), "b".into()], rows: Vec::new(), total: 0 });
    let json = serde_json::to_string(&rows("a,b\n1,2\n")).unwrap();
    assert_eq!(json, r#"{"header":["a","b"],"rows":[["1","2"]],"total":1}"#, "the page reads these three fields");
}
