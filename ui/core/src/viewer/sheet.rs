use serde::Serialize;

pub const ROWS: usize = 500;

pub const CELL_CHARS: usize = 1000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Sheet {
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub total: usize,
}

pub fn table(bytes: &[u8]) -> Sheet {
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    let mut sheet = Sheet::default();
    let mut reader = Reader::new(bytes, delimiter(bytes));
    let mut header_seen = false;
    while let Some(record) = reader.record() {
        let Some(record) = record else { continue };
        if header_seen {
            sheet.total += 1;
            if sheet.rows.len() < ROWS {
                sheet.rows.push(record);
            }
        } else {
            sheet.header = record;
            header_seen = true;
        }
    }
    sheet
}

fn delimiter(bytes: &[u8]) -> u8 {
    let (mut commas, mut semicolons, mut tabs) = (0usize, 0usize, 0usize);
    let mut quoted = false;
    let mut at = 0;
    while let Some(&b) = bytes.get(at) {
        at += 1;
        match b {
            b'"' => {
                if quoted && bytes.get(at) == Some(&b'"') {
                    at += 1;
                } else {
                    quoted = !quoted;
                }
            }
            b'\n' | b'\r' if !quoted => break,
            b',' if !quoted => commas += 1,
            b';' if !quoted => semicolons += 1,
            b'\t' if !quoted => tabs += 1,
            _ => {}
        }
    }
    if semicolons > commas && semicolons >= tabs {
        b';'
    } else if tabs > commas && tabs > semicolons {
        b'\t'
    } else {
        b','
    }
}

fn cell(bytes: Vec<u8>) -> String {
    let text = String::from_utf8_lossy(&bytes);
    if text.chars().count() <= CELL_CHARS {
        return text.into_owned();
    }
    let mut cut: String = text.chars().take(CELL_CHARS).collect();
    cut.push('…');
    cut
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    delimiter: u8,
    field: Vec<u8>,
    record: Vec<String>,
    quoted: bool,
    closed: bool,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8], delimiter: u8) -> Reader<'a> {
        Reader { bytes, at: 0, delimiter, field: Vec::new(), record: Vec::new(), quoted: false, closed: false }
    }

    fn field_end(&mut self) {
        let field = std::mem::take(&mut self.field);
        self.record.push(cell(field));
    }

    fn close(&mut self) -> Option<Vec<String>> {
        self.field_end();
        self.quoted = false;
        self.closed = false;
        let record = std::mem::take(&mut self.record);
        record.iter().any(|c| !c.is_empty()).then_some(record)
    }

    fn record(&mut self) -> Option<Option<Vec<String>>> {
        while let Some(&b) = self.bytes.get(self.at) {
            self.at += 1;
            if self.quoted {
                match b {
                    b'"' => {
                        if self.bytes.get(self.at) == Some(&b'"') {
                            self.at += 1;
                            self.field.push(b'"');
                        } else {
                            self.quoted = false;
                            self.closed = true;
                        }
                    }
                    b'\r' | b'\n' => {
                        if b == b'\r' && self.bytes.get(self.at) == Some(&b'\n') {
                            self.at += 1;
                        }
                        self.field.push(b'\n');
                    }
                    _ => self.field.push(b),
                }
                continue;
            }
            match b {
                b'\r' | b'\n' => {
                    if b == b'\r' && self.bytes.get(self.at) == Some(&b'\n') {
                        self.at += 1;
                    }
                    return Some(self.close());
                }
                b if b == self.delimiter => {
                    self.field_end();
                    self.closed = false;
                }
                b'"' if !self.closed && self.field.is_empty() => self.quoted = true,
                _ => {
                    self.field.push(b);
                    self.closed = false;
                }
            }
        }
        if self.field.is_empty() && self.record.is_empty() {
            None
        } else {
            Some(self.close())
        }
    }
}

#[cfg(test)]
#[path = "tests_sheet.rs"]
mod tests;
