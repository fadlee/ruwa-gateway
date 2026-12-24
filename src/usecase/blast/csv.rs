//! Recipient CSV and message template (GOWA `validations/blast_csv.go`).
//! Records are read the way Go's `encoding/csv` reads them.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

use serde::Serialize;

use crate::{
    error::{ApiError, ApiResult},
    storage::blast::NewRecipient,
};

pub const MAX_CSV_BYTES: usize = 10 << 20;
const MAX_COLUMNS: usize = 256;
const MAX_RECORD_BYTES: usize = 256 << 10;
const MAX_RECORDS: usize = 100_000;
const MAX_MESSAGE_BYTES: usize = 64 << 10;
const MAX_SNAPSHOT_BYTES: usize = 32 << 20;
const MAX_SAMPLES: usize = 3;
const MAX_ERRORS: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Sample {
    pub phone: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RowError {
    pub row: i32,
    pub message: String,
}

/// GOWA `BlastPreview`.
#[derive(Debug, Default, Serialize)]
pub struct Preview {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sender_ref: String,
    pub total: usize,
    pub valid: usize,
    pub invalid: usize,
    pub estimated_duration_seconds: usize,
    pub variables: Vec<String>,
    pub previews: Vec<Sample>,
    pub errors: Vec<RowError>,
}

fn invalid<T>(message: impl Into<String>) -> ApiResult<T> {
    Err(ApiError::validation(message))
}

/// Blast text is UTF-8 without NUL bytes.
pub fn valid_text(bytes: &[u8]) -> bool {
    !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok()
}

struct Record {
    /// Physical line the record starts on.
    line: i32,
    fields: Vec<Vec<u8>>,
}

struct Reader<'a> {
    rest: &'a [u8],
    line: i32,
    /// Field count of the first record; every other one must match it.
    width: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            rest: bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes),
            line: 0,
            width: 0,
        }
    }

    /// The next line with `\r\n` read as `\n`; `None` at the end. A lone
    /// `\r` before the end of the file is dropped.
    fn next_line(&mut self) -> Option<Cow<'a, [u8]>> {
        if self.rest.is_empty() {
            return None;
        }
        let end = self.rest.iter().position(|b| *b == b'\n');
        let (line, rest) = self.rest.split_at(end.map_or(self.rest.len(), |i| i + 1));
        self.rest = rest;
        self.line += 1;
        Some(match (line.strip_suffix(b"\r\n"), end) {
            (Some(text), _) => Cow::Owned([text, b"\n"].concat()),
            (None, None) => Cow::Borrowed(line.strip_suffix(b"\r").unwrap_or(line)),
            _ => Cow::Borrowed(line),
        })
    }

    fn next(&mut self) -> ApiResult<Option<Record>> {
        let mut line = loop {
            match self.next_line() {
                None => return Ok(None),
                Some(line) if line.is_empty() || *line == *b"\n" => {}
                Some(line) => break line,
            }
        };
        let start = self.line;
        // The first line is already consumed; count from before it.
        let mut used = line.len();
        let mut fields = Vec::new();
        let mut pos = 0;
        let parsed = 'record: loop {
            let text = &line[pos..];
            if text.first() != Some(&b'"') {
                let comma = text.iter().position(|b| *b == b',');
                let field = &text[..comma.unwrap_or(text.len())];
                let field = match comma {
                    Some(_) => field,
                    None => field.strip_suffix(b"\n").unwrap_or(field),
                };
                if field.contains(&b'"') {
                    break false;
                }
                fields.push(field.to_vec());
                match comma {
                    Some(i) => pos += i + 1,
                    None => break true,
                }
                continue;
            }
            pos += 1;
            let mut field = Vec::new();
            loop {
                let text = &line[pos..];
                let Some(quote) = text.iter().position(|b| *b == b'"') else {
                    // The quoted field continues on the next line.
                    field.extend_from_slice(text);
                    if used > MAX_RECORD_BYTES {
                        break 'record false;
                    }
                    match self.next_line() {
                        Some(next) => {
                            used += next.len();
                            line = next;
                            pos = 0;
                            continue;
                        }
                        None => break 'record false,
                    }
                };
                field.extend_from_slice(&text[..quote]);
                pos += quote + 1;
                match line.get(pos) {
                    Some(b'"') => {
                        field.push(b'"');
                        pos += 1;
                    }
                    Some(b',') => {
                        pos += 1;
                        fields.push(field);
                        break;
                    }
                    None | Some(b'\n') => {
                        fields.push(field);
                        break 'record true;
                    }
                    Some(_) => break 'record false,
                }
            }
        };
        if used > MAX_RECORD_BYTES {
            return invalid("recipients_csv record exceeds 256 KiB");
        }
        if self.width == 0 {
            self.width = fields.len();
        }
        if !parsed || fields.len() != self.width {
            return invalid(format!("invalid CSV structure at row {start}"));
        }
        Ok(Some(Record {
            line: start,
            fields,
        }))
    }
}

/// Trimmed header names and where they are.
fn columns(headers: &[Vec<u8>]) -> ApiResult<(Vec<String>, HashMap<String, usize>)> {
    if headers.len() > MAX_COLUMNS {
        return invalid("recipients_csv may contain at most 256 columns");
    }
    let mut names = Vec::with_capacity(headers.len());
    let mut index = HashMap::new();
    for (i, header) in headers.iter().enumerate() {
        let name = match std::str::from_utf8(header) {
            Ok(name) => name.trim(),
            Err(_) => "",
        };
        if name.is_empty() || name.contains(['{', '}', '\0']) {
            return invalid(format!("invalid CSV header at column {}", i + 1));
        }
        if index.insert(name.to_owned(), i).is_some() {
            return invalid(format!("duplicate CSV header at column {}", i + 1));
        }
        names.push(name.to_owned());
    }
    if !index.contains_key("phone") {
        return invalid("recipients_csv requires a phone column");
    }
    Ok((names, index))
}

fn phone(value: &str, seen: &mut HashSet<String>) -> Result<String, String> {
    let value = value.trim();
    let digits = value.strip_prefix('+').unwrap_or(value);
    // A country calling code alone can take up to three digits.
    if !(4..=15).contains(&digits.len())
        || digits.starts_with('0')
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(
            "phone must be an international number with 4 to 15 digits and an optional leading +"
                .into(),
        );
    }
    if !seen.insert(digits.to_owned()) {
        return Err("duplicate phone number".into());
    }
    Ok(digits.to_owned())
}

#[derive(Debug)]
enum Part {
    Text(String),
    Column(usize),
}

/// A template with `{{column}}` tags resolved to CSV columns.
#[derive(Debug, Default)]
struct Template(Vec<Part>);

impl Template {
    fn compile(mut text: &str, columns: &HashMap<String, usize>) -> ApiResult<Self> {
        const MALFORMED: &str = "malformed blast template tag; use {{column_name}}";
        if text.len() > MAX_MESSAGE_BYTES {
            return invalid("blast template exceeds 64 KiB");
        }
        if !valid_text(text.as_bytes()) {
            return invalid("blast template must be UTF-8 without NUL bytes");
        }
        let mut parts = Vec::new();
        while !text.is_empty() {
            let (start, end) = match (text.find("{{"), text.find("}}")) {
                (None, None) => {
                    parts.push(Part::Text(text.to_owned()));
                    break;
                }
                (Some(start), Some(end)) if start < end => (start, end),
                _ => return invalid(MALFORMED),
            };
            if start > 0 {
                parts.push(Part::Text(text[..start].to_owned()));
            }
            let key = text[start + 2..end].trim();
            if key.is_empty() || key.contains(['{', '}']) {
                return invalid(MALFORMED);
            }
            // Form data has CRLF where a quoted CSV header has LF.
            let Some(column) = columns.get(&key.replace("\r\n", "\n")) else {
                return invalid("blast template references a column absent from the CSV header");
            };
            parts.push(Part::Column(*column));
            text = &text[end + 2..];
        }
        Ok(Self(parts))
    }

    /// The message for one record, or why the row is invalid.
    fn render(&self, record: &[&str]) -> Result<String, String> {
        let used: std::collections::BTreeSet<usize> = self
            .0
            .iter()
            .filter_map(|part| match part {
                Part::Column(i) => Some(*i),
                Part::Text(_) => None,
            })
            .collect();
        if let Some(i) = used.iter().find(|i| record[**i].trim().is_empty()) {
            return Err(format!("template value is empty in CSV column {}", i + 1));
        }
        let value = |part: &'_ Part| match part {
            Part::Text(text) => text.len(),
            Part::Column(i) => record[*i].len(),
        };
        // Checked before building: one long value can repeat many times.
        if self.0.iter().map(value).sum::<usize>() > MAX_MESSAGE_BYTES {
            return Err("rendered message exceeds 64 KiB".into());
        }
        Ok(self
            .0
            .iter()
            .map(|part| match part {
                Part::Text(text) => text.as_str(),
                Part::Column(i) => record[*i],
            })
            .collect())
    }
}

/// Validate every record and render its message. `template` is `None` for
/// the first, CSV-only preview. Rows are returned only when `collect` is set.
pub fn parse(
    bytes: &[u8],
    template: Option<&str>,
    interval: usize,
    collect: bool,
) -> ApiResult<(Preview, Vec<NewRecipient>)> {
    if bytes.len() > MAX_CSV_BYTES {
        return invalid("recipients_csv exceeds 10 MiB");
    }
    let mut reader = Reader::new(bytes);
    let Some(headers) = reader.next()? else {
        return invalid("recipients_csv must start with a valid CSV header");
    };
    let (variables, index) = columns(&headers.fields)?;
    let template = template.map(|t| Template::compile(t, &index)).transpose()?;
    let phone_column = index["phone"];

    let mut preview = Preview {
        variables,
        ..Default::default()
    };
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let mut snapshot = 0;
    while let Some(Record { line, fields }) = reader.next()? {
        if preview.total == MAX_RECORDS {
            return invalid("recipients_csv may contain at most 100,000 recipient rows");
        }
        let mut record = Vec::with_capacity(fields.len());
        for field in &fields {
            match std::str::from_utf8(field) {
                Ok(text) if !field.contains(&0) => record.push(text),
                _ => {
                    return invalid(format!(
                        "recipients_csv must be UTF-8 without NUL bytes (row {line})"
                    ));
                }
            }
        }
        preview.total += 1;
        let rendered = phone(record[phone_column], &mut seen).and_then(|digits| {
            let Some(template) = &template else {
                return Ok((digits, None));
            };
            let mut values: Vec<&str> = record.clone();
            values[phone_column] = &digits;
            let message = template.render(&values)?;
            Ok((digits, Some(message)))
        });
        let (phone, message) = match rendered {
            Ok(rendered) => rendered,
            Err(message) => {
                preview.invalid += 1;
                if preview.errors.len() < MAX_ERRORS {
                    preview.errors.push(RowError { row: line, message });
                }
                continue;
            }
        };
        preview.valid += 1;
        let Some(message) = message else { continue };
        snapshot += message.len();
        if snapshot > MAX_SNAPSHOT_BYTES {
            return invalid("rendered blast messages exceed 32 MiB in total");
        }
        if preview.previews.len() < MAX_SAMPLES {
            preview.previews.push(Sample {
                phone: phone.clone(),
                message: message.clone(),
            });
        }
        if collect {
            rows.push(NewRecipient {
                row: line,
                phone,
                message,
            });
        }
    }
    preview.estimated_duration_seconds = preview.valid.saturating_sub(1) * interval;
    Ok((preview, rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full(csv: &str, template: &str) -> (Preview, Vec<NewRecipient>) {
        parse(csv.as_bytes(), Some(template), 5, true).unwrap()
    }

    fn refused(csv: &[u8], template: Option<&str>) -> String {
        parse(csv, template, 2, false).unwrap_err().message
    }

    #[test]
    fn renders_rows_and_keeps_physical_lines() {
        let csv = "\u{feff}phone, name ,time\r\n\r\n+12025550101,Sam,\"09:30\r\nsharp\"\r\n12025550102,\"A \"\"B\"\", C\",10:00";
        let (p, rows) = full(csv, "Hi {{name}}, {{ time }} ({{phone}})");
        assert_eq!(p.variables, ["phone", "name", "time"]);
        assert_eq!((p.total, p.valid, p.invalid), (2, 2, 0));
        assert_eq!(p.estimated_duration_seconds, 5);
        assert_eq!(rows[0].row, 3);
        assert_eq!(rows[0].message, "Hi Sam, 09:30\nsharp (12025550101)");
        // The quoted newline above takes a line of its own.
        assert_eq!(rows[1].row, 5);
        assert_eq!(rows[1].message, "Hi A \"B\", C, 10:00 (12025550102)");
    }

    #[test]
    fn row_errors_are_counted_and_capped() {
        let mut csv = "phone,name\n0812,A\n1555000001,\n1555000001,B\n+1555000002,C\n".to_owned();
        let (p, rows) = full(&csv, "Hi {{name}}");
        assert_eq!((p.total, p.valid, p.invalid), (4, 1, 3));
        let errors: Vec<_> = p
            .errors
            .iter()
            .map(|e| (e.row, e.message.as_str()))
            .collect();
        assert_eq!(
            errors,
            [
                (
                    2,
                    "phone must be an international number with 4 to 15 digits and an optional leading +"
                ),
                (3, "template value is empty in CSV column 2"),
                (4, "duplicate phone number"),
            ]
        );
        assert_eq!(rows.len(), 1);
        csv.push_str(&"0,x\n".repeat(30));
        let (p, _) = full(&csv, "x");
        assert_eq!(p.errors.len(), 20);
        assert_eq!(p.invalid, 32);
    }

    #[test]
    fn a_csv_only_preview_has_no_messages() {
        let (p, rows) = parse(b"phone,name\n12025550101,\n", None, 2, false).unwrap();
        assert_eq!((p.valid, p.invalid), (1, 0));
        assert!(p.previews.is_empty() && rows.is_empty());
    }

    #[test]
    fn broken_files_are_refused() {
        for (csv, message) in [
            (
                &b""[..],
                "recipients_csv must start with a valid CSV header",
            ),
            (b"name\nA\n", "recipients_csv requires a phone column"),
            (b"phone,phone\n", "duplicate CSV header at column 2"),
            (b"phone,{a}\n", "invalid CSV header at column 2"),
            (b"phone,\n", "invalid CSV header at column 2"),
            (b"phone,a\n1555,b,c\n", "invalid CSV structure at row 2"),
            (b"phone,a\n\n1555,b\"c\n", "invalid CSV structure at row 3"),
            (b"phone,a\n1555,\"b\"c\n", "invalid CSV structure at row 2"),
            (b"phone,a\n1555,\"b\n\n", "invalid CSV structure at row 2"),
            (
                b"phone,a\n1555,\xff\n",
                "recipients_csv must be UTF-8 without NUL bytes (row 2)",
            ),
            (
                b"phone,a\n1555,\0\n",
                "recipients_csv must be UTF-8 without NUL bytes (row 2)",
            ),
        ] {
            assert_eq!(
                refused(csv, None),
                message,
                "{:?}",
                String::from_utf8_lossy(csv)
            );
        }
    }

    #[test]
    fn limits() {
        let long = "x".repeat(MAX_RECORD_BYTES);
        for csv in [
            format!("phone,a\n1555,{long}\n"),
            format!("phone,a\n1555,\"{long}\n"),
        ] {
            assert_eq!(
                refused(csv.as_bytes(), None),
                "recipients_csv record exceeds 256 KiB"
            );
        }
        let wide = format!("phone{}\n", ",a".repeat(256));
        assert_eq!(
            refused(wide.as_bytes(), None),
            "recipients_csv may contain at most 256 columns"
        );
        let value = "x".repeat(40 << 10);
        let (p, _) = full(&format!("phone,a\n1555,{value}\n"), "{{a}}{{a}}");
        assert_eq!(p.errors[0].message, "rendered message exceeds 64 KiB");
        assert_eq!(
            refused(&vec![b'a'; MAX_CSV_BYTES + 1], None),
            "recipients_csv exceeds 10 MiB"
        );
    }

    #[test]
    fn template_tags() {
        const MALFORMED: &str = "malformed blast template tag; use {{column_name}}";
        let csv = b"phone,name\n1555,A\n";
        for bad in [
            "{{name",
            "name}}",
            "}}{{name}}",
            "{{}}",
            "{{ {name}}",
            "{{{name}}}",
        ] {
            assert_eq!(refused(csv, Some(bad)), MALFORMED, "{bad}");
        }
        assert_eq!(
            refused(csv, Some("{{nama}}")),
            "blast template references a column absent from the CSV header"
        );
        // Values are inserted once, never expanded again.
        let (_, rows) = full("phone,name\n1555,{{phone}}\n", "{a} {{name}}");
        assert_eq!(rows[0].message, "{a} {{phone}}");
    }
}
