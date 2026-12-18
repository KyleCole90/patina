//! Read uploaded gradebook and rubric CSVs. Rating headers may repeat,
//! and an unquoted empty cell is nil whereas "" is a present empty string.
use super::{Env, JobError};
use canvas_web_core::file_store;
use std::path::Path;
pub(super) type Row = Vec<Option<String>>;

pub(super) async fn load(env: &Env<'_>, id: i64) -> Result<Vec<Row>, JobError> {
    read(env, id, Format::Rubric).await
}

pub(super) async fn gradebook(env: &Env<'_>, id: i64) -> Result<Vec<Row>, JobError> {
    read(env, id, Format::Gradebook).await
}

pub(super) async fn outcomes(env: &Env<'_>, id: i64) -> Result<Vec<Row>, JobError> {
    read(env, id, Format::Outcomes).await
}
enum Format {
    Rubric,
    Gradebook,
    Outcomes,
}
async fn read(env: &Env<'_>, id: i64, format: Format) -> Result<Vec<Row>, JobError> {
    let att = canvas_db::files_store::attachment_by_id(env.pool, id)
        .await?
        .ok_or_else(|| JobError::not_found("Attachment"))?;
    let (path_id, name) = file_store::resolve_storage_location(env.pool, &att)
        .await?
        .ok_or_else(|| JobError::new("Missing attachment filename"))?;
    if Path::new(&name).file_name().and_then(|s| s.to_str()) != Some(name.as_str()) {
        return Err(JobError::new("Invalid attachment filename"));
    }
    let store = file_store::LocalStore::from_env(env.local).map_err(|e| JobError::new(e.0))?;
    tokio::task::spawn_blocking(move || {
        let bytes = store
            .read(path_id, &name)
            .map_err(|e| JobError::new(e.to_string()))?;
        let text = std::str::from_utf8(&bytes).map_err(|e| JobError::new(e.to_string()))?;
        let text = text.trim_start_matches('\u{feff}');
        let width = |delimiter: char| {
            let mut widths = text.lines().take(3).map(|line| {
                parse(line, delimiter)
                    .ok()
                    .and_then(|r| r.first().map(Vec::len))
                    .unwrap_or(0)
            });
            let width = widths.next().unwrap_or(0);
            if widths.all(|w| w == width) { width } else { 0 }
        };
        let header = text.lines().next().unwrap_or_default();
        let semicolon = match format {
            Format::Outcomes => header.matches(';').count() > header.matches(',').count(),
            Format::Gradebook => width(';') > width(','),
            Format::Rubric => false,
        };
        let delimiter = if semicolon { ';' } else { ',' };
        parse(text, delimiter).map_err(|e| JobError::raised("CSV::MalformedCSVError", e))
    })
    .await
    .map_err(|e| JobError::new(e.to_string()))?
}

/// Ruby's `CSV.parse`; errors carry `CSV::MalformedCSVError#message`,
/// which names the 1-based row being read.
fn parse(text: &str, delimiter: char) -> Result<Vec<Row>, String> {
    let malformed = |what: &str, rows: &[Row]| format!("{what} in line {}.", rows.len() + 1);
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut chars = text.chars().peekable();
    while chars.peek().is_some() {
        let mut field = String::new();
        let quoted = chars.next_if_eq(&'"').is_some();
        if quoted {
            loop {
                match chars.next() {
                    Some('"') if chars.next_if_eq(&'"').is_some() => field.push('"'),
                    Some('"') => break,
                    Some(c) => field.push(c),
                    None => return Err(malformed("Unclosed quoted field", &rows)),
                }
            }
        } else {
            while let Some(c) = chars.next_if(|c| *c != delimiter && !matches!(*c, '\r' | '\n')) {
                if c == '"' {
                    return Err(malformed("Illegal quoting", &rows));
                }
                field.push(c);
            }
        }
        row.push((quoted || !field.is_empty()).then_some(field));
        match chars.next() {
            Some(c) if c == delimiter => {
                if chars.peek().is_none() {
                    row.push(None)
                }
            }
            Some(c @ ('\n' | '\r')) => {
                if c == '\r' {
                    chars.next_if_eq(&'\n');
                }
                rows.push(std::mem::take(&mut row));
            }
            None => break,
            _ => return Err(malformed("Any value after quoted field isn't allowed", &rows)),
        }
    }
    if !row.is_empty() {
        rows.push(row);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    #[test]
    fn csv_quoting() {
        let rows = super::parse("a,,\"\"\r\n\"b,\nc\"\"d\",", ',').unwrap();
        assert_eq!(
            rows,
            vec![
                vec![Some("a".into()), None, Some(String::new())],
                vec![Some("b,\nc\"d".into()), None]
            ]
        );
        assert_eq!(super::parse("\"unclosed", ',').unwrap_err(), "Unclosed quoted field in line 1.");
        assert_eq!(super::parse("a\nun\"quoted", ',').unwrap_err(), "Illegal quoting in line 2.");
        assert_eq!(
            super::parse("a\nb\n\"x \"y\",z", ',').unwrap_err(),
            "Any value after quoted field isn't allowed in line 3."
        );
    }
}
