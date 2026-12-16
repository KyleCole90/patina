//! Header detection follows ImportRefactored::IMPORTERS order. File names do
//! not identify CSV types. Diff keys come from each importer's identifying_fields.
use std::collections::HashMap;

pub(super) const TYPES: &[(&str, &str)] = &[
    ("change_sis_id", "old_id old_integration_id"),
    ("account", "account_id"),
    ("term", "term_id"),
    ("abstract_course", "abstract_course_id"),
    ("course", "course_id"),
    ("section", "section_id"),
    ("xlist", "section_id"),
    ("user", "user_id"),
    ("login", "user_id"),
    (
        "enrollment",
        "course_id section_id user_id user_integration_id role role_id associated_user_id temporary_enrollment_source_user_id",
    ),
    ("admin", "user_id account_id role_id role"),
    ("group_category", "group_id"),
    ("differentiation_tag_set", "tag_set_id"),
    ("group", "group_id"),
    ("differentiation_tag", "tag_id"),
    ("group_membership", "group_id user_id"),
    ("differentiation_tag_membership", "tag_id user_id"),
    ("institutional_tag_category", "category_id"),
    ("institutional_tag", "institutional_tag_id"),
    (
        "institutional_tag_association",
        "institutional_tag_id user_id",
    ),
    ("grade_publishing_results", ""),
    ("user_observer", "observer_id student_id"),
];

fn detect(headers: &[String], tags: bool) -> Option<&'static str> {
    let has = |field: &str| headers.iter().any(|h| h == field);
    let login =
        has("existing_user_id") || has("existing_integration_id") || has("existing_canvas_user_id");
    TYPES.iter().map(|t| t.0).find(|&kind| match kind {
        "change_sis_id" => has("old_id") || has("old_integration_id"),
        "account" => has("account_id") && has("parent_account_id"),
        "term" => has("term_id") && has("name"),
        "abstract_course" => has("abstract_course_id") && !has("course_id") && has("short_name"),
        "course" => has("course_id") && has("short_name"),
        "section" => has("section_id") && has("name"),
        "xlist" => has("xlist_course_id") && has("section_id"),
        "user" => has("user_id") && has("login_id") && !login,
        "login" => login,
        "enrollment" => {
            (has("course_id") || has("section_id"))
                && (has("user_id") || has("user_integration_id"))
        }
        "admin" => has("account_id") && has("user_id"),
        "group_category" => has("group_category_id") && has("category_name"),
        "differentiation_tag_set" => has("tag_set_id") && has("set_name"),
        "group" => has("group_id") && has("name"),
        "differentiation_tag" => has("tag_id") && has("name"),
        "group_membership" => has("group_id") && has("user_id"),
        "differentiation_tag_membership" => has("tag_id") && has("user_id"),
        "institutional_tag_category" => {
            tags && has("category_id")
                && has("name")
                && !has("tag_id")
                && !has("institutional_tag_id")
        }
        "institutional_tag" => {
            tags && has("institutional_tag_id") && has("category_id") && has("name")
        }
        "institutional_tag_association" => tags && has("institutional_tag_id") && has("user_id"),
        "grade_publishing_results" => has("enrollment_id") && has("grade_publishing_status"),
        "user_observer" => has("observer_id") && has("student_id"),
        _ => false,
    })
}

#[derive(Debug)]
pub(super) struct File {
    pub kind: &'static str,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl File {
    pub fn parse(input: &[u8], tags: bool) -> Result<Option<Self>, &'static str> {
        std::str::from_utf8(input).map_err(|_| "Invalid UTF-8")?;
        // csv::Reader permits unmatched quotes and text after closing quotes.
        // Ruby CSV rejects both before creating any segments for this file.
        let mut quoted = false;
        let mut start = true;
        let mut bytes = input
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(input)
            .iter()
            .copied()
            .peekable();
        while let Some(b) = bytes.next() {
            if quoted {
                if b == b'"' {
                    if bytes.peek() == Some(&b'"') {
                        bytes.next();
                    } else if matches!(bytes.peek(), None | Some(b',' | b'\r' | b'\n')) {
                        quoted = false;
                    } else {
                        return Err("Malformed CSV");
                    }
                }
            } else if b == b'"' {
                if !start {
                    return Err("Malformed CSV");
                }
                quoted = true;
            } else {
                start = matches!(b, b',' | b'\r' | b'\n');
            }
        }
        if quoted {
            return Err("Malformed CSV");
        }
        let mut reader = csv::ReaderBuilder::new().flexible(true).from_reader(input);
        let headers: Vec<_> = reader
            .headers()
            .map_err(|_| "Malformed CSV")?
            .iter()
            .map(str::to_lowercase)
            .collect();
        if headers.is_empty() {
            return Ok(None);
        }
        let kind = detect(&headers, tags).ok_or("Couldn't find Canvas CSV import headers")?;
        let mut rows = Vec::new();
        for record in reader.records() {
            rows.push(
                record
                    .map_err(|_| "Malformed CSV")?
                    .iter()
                    .map(|v| v.trim().to_owned())
                    .collect(),
            );
        }
        Ok(Some(Self {
            kind,
            headers,
            rows,
        }))
    }

    pub fn value<'a>(&self, row: &'a [String], name: &str) -> &'a str {
        self.headers
            .iter()
            .position(|h| h == name)
            .and_then(|i| row.get(i))
            .map_or("", String::as_str)
    }

    // CsvDiff::Diff uses INSERT OR REPLACE, then emits changed rows in
    // current order and removed rows in previous order. Last duplicate wins.
    pub fn diff(&self, previous: &File, status: &str) -> Result<Vec<Vec<String>>, &'static str> {
        let mut headers = self.headers.clone();
        let mut old = previous.headers.clone();
        headers.sort();
        old.sort();
        if headers != old {
            return Err("CSV headers do not match, cannot diff");
        }
        let keys = TYPES.iter().find(|t| t.0 == self.kind).unwrap().1;
        if !keys
            .split_whitespace()
            .any(|k| headers.iter().any(|h| h == k))
        {
            return Err("At least one primary key field must be present");
        }
        let index = |file: &File| {
            let mut by_key = HashMap::new();
            for (i, row) in file.rows.iter().enumerate() {
                let key: Vec<_> = keys
                    .split_whitespace()
                    .map(|k| file.value(row, k).to_owned())
                    .collect();
                let values: Vec<_> = self
                    .headers
                    .iter()
                    .map(|h| file.value(row, h).to_owned())
                    .collect();
                by_key.insert(key, (i, values));
            }
            by_key
        };
        let current = index(self);
        let prev = index(previous);
        let mut rows: Vec<_> = current
            .iter()
            .filter(|(k, (_, v))| prev.get(*k).is_none_or(|(_, old)| v != old))
            .map(|(_, r)| r.clone())
            .collect();
        rows.sort_by_key(|r| r.0);
        let mut removed: Vec<_> = prev
            .into_iter()
            .filter(|(k, _)| !current.contains_key(k))
            .map(|(_, r)| r)
            .collect();
        removed.sort_by_key(|r| r.0);
        let col = self.headers.iter().position(|h| h == "status");
        for (_, row) in &mut removed {
            if let Some(i) = col {
                row[i] = status.into();
            } else {
                row.push(status.into());
            }
        }
        Ok(rows.into_iter().chain(removed).map(|r| r.1).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_malformed_input_before_dispatch() {
        for bytes in [
            b"term_id,name\n1,\"bad".as_slice(),
            b"term_id,name\n2,a\"b",
            b"term_id,name\n1,\"a\"x",
        ] {
            assert_eq!(File::parse(bytes, false).unwrap_err(), "Malformed CSV");
        }
        assert_eq!(
            File::parse(b"term_id,name\n1,\xff", false).unwrap_err(),
            "Invalid UTF-8"
        );
        assert!(File::parse(b"category_id,name\n1,Test", false).is_err());
    }

    #[test]
    fn diffs_reordered_headers_and_removes_missing_memberships() {
        let old = File::parse(b"group_id,user_id,status\n1,2,active\n1,3,active\n", false)
            .unwrap()
            .unwrap();
        let current = File::parse(
            b"USER_ID,group_id,status\n 2 ,1,active\n4,1,deleted\n4,1,active\n",
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            current.diff(&old, "deleted").unwrap(),
            [["4", "1", "active"], ["3", "1", "deleted"]]
        );
    }
}

#[test]
#[ignore = "requires SIS_IMPORT_ORACLE from rust/scripts/w28-jobs-sis-import/import.rb"]
fn header_selection_and_diff_match_rails_segments() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let log = std::fs::read_to_string(std::env::var("SIS_IMPORT_ORACLE").unwrap()).unwrap();
    let tables: HashMap<String, String> =
        serde_json::from_str(log.lines().find_map(|s| s.strip_prefix("RESULT=")).unwrap()).unwrap();
    let segments: Vec<serde_json::Value> =
        serde_json::from_str(&tables["parallel_importers"]).unwrap();
    let mut files = HashMap::new();
    for line in log.lines().filter_map(|s| s.strip_prefix("FILE=")) {
        let (id, _, data): (i64, String, String) = serde_json::from_str(line).unwrap();
        files.insert(id, STANDARD.decode(data).unwrap());
    }
    let inputs: Vec<(String, i64, i64, String)> = log
        .lines()
        .filter_map(|s| s.strip_prefix("INPUT="))
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let mut previous = None;
    assert!(!inputs.is_empty());
    for (name, batch, id, _) in inputs {
        let actual = File::parse(&files[&id], false).unwrap().unwrap();
        let segment = segments
            .iter()
            .find(|s| s["sis_batch_id"] == batch)
            .unwrap();
        assert_eq!(
            actual.kind,
            segment["importer_type"].as_str().unwrap(),
            "{name}"
        );
        match name.as_str() {
            "remaster" => previous = Some(actual),
            "diff" => {
                let expected =
                    File::parse(&files[&segment["attachment_id"].as_i64().unwrap()], false)
                        .unwrap()
                        .unwrap();
                assert_eq!(actual.headers, expected.headers);
                assert_eq!(
                    actual.diff(previous.as_ref().unwrap(), "deleted").unwrap(),
                    expected.rows
                );
            }
            _ => assert_eq!(segment["attachment_id"], id),
        }
    }
}
