//! Wave 31: the gradebook and dashboard UI documents no earlier resolver
//! answered (`rust/docs/groups/w30-graphql-coverage.md`, "What's left").
//! Each is registered exactly as the browser sends it
//! (`docs/w31_gradebook.json`) and answered with the full data its
//! selection names, cut to that selection with `exec::select`.

pub(super) mod dashboard;
mod gradebook;
pub(super) mod people;
mod scheme;

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::{Map, Value};

use super::doc::doc_hash;
use super::{GqlRequest, Outcome, Resolver};

/// `Name:form[:variant]` -> document text, as the UI sends it.
fn texts() -> &'static HashMap<String, String> {
    static T: OnceLock<HashMap<String, String>> = OnceLock::new();
    T.get_or_init(|| serde_json::from_str(include_str!("../docs/w31_gradebook.json")).expect("docs/w31_gradebook.json"))
}

#[derive(Clone, Copy)]
enum Doc {
    Gradebook,
    AssignmentGroups,
    Assignments,
    Enrollments,
    Users,
    Cards { full: bool },
    StreamSummary { full: bool },
    CoursesWithGrades,
}

/// The documents this module answers, by `docs/w31_gradebook.json` key.
/// `GradebookQuery:apollo` is the plain document plus `__typename`s: the
/// projection answers it from `GradebookQuery:plain`.
const PORTED: &[(&str, Doc)] = &[
    ("GradebookQuery:plain", Doc::Gradebook),
    ("Gradebook__GetAssignmentGroups:plain", Doc::AssignmentGroups),
    ("Gradebook__GetAssignments:plain", Doc::Assignments),
    ("Gradebook__GetEnrollments:plain", Doc::Enrollments),
    ("Gradebook__GetUsers:plain", Doc::Users),
    ("GetDashboardCards:plain:[dashcard_query_enabled=true]", Doc::Cards { full: true }),
    ("GetDashboardCards:plain:[dashcard_query_enabled=false]", Doc::Cards { full: false }),
    ("GetDashboardActivityStreamSummary:plain:[dashcard_query_enabled=true]", Doc::StreamSummary { full: true }),
    ("GetDashboardActivityStreamSummary:plain:[dashcard_query_enabled=false]", Doc::StreamSummary { full: false }),
    ("GetUserCoursesWithGradesConnection:plain", Doc::CoursesWithGrades),
    ("GetUserCoursesWithGradesConnection:apollo", Doc::CoursesWithGrades),
];

/// `(operation name, hash, doc)` for each ported document.
fn hashes() -> &'static [(String, String, Doc)] {
    static H: OnceLock<Vec<(String, String, Doc)>> = OnceLock::new();
    H.get_or_init(|| {
        PORTED
            .iter()
            .map(|(key, doc)| {
                let text = texts().get(*key).unwrap_or_else(|| panic!("docs/w31_gradebook.json has no {key}"));
                let name = key.split(':').next().unwrap_or_default().to_string();
                (name, doc_hash(text), *doc)
            })
            .collect()
    })
}

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
}

pub(super) fn lookup(req: super::Operation) -> Option<Resolver> {
    let (_, _, doc) = hashes()
        .iter()
        .find(|(name, hash, _)| *hash == req.doc_hash && (req.op_name.is_empty() || req.op_name == name))?;
    Some(match *doc {
        Doc::Gradebook => resolver!(gradebook::gradebook),
        Doc::AssignmentGroups => resolver!(gradebook::assignment_groups),
        Doc::Assignments => resolver!(gradebook::assignments),
        Doc::Enrollments => resolver!(people::enrollments),
        Doc::Users => resolver!(people::users),
        Doc::Cards { full } => resolver!(dashboard::cards, full),
        Doc::StreamSummary { full } => resolver!(dashboard::stream_summary, full),
        Doc::CoursesWithGrades => resolver!(dashboard::courses_with_grades),
    })
}

/// `data` cut to the request document's selection, as a 200 answer.
fn answer(req: &GqlRequest, data: Value, errors: Option<Value>) -> Outcome {
    let data = super::exec::select(&req.raw_query, &req.variables, &[], &data)
        .map_err(crate::api::Fallback::after_write)?;
    let mut body = Map::new();
    if let Some(errors) = errors {
        body.insert("errors".into(), errors);
    }
    body.insert("data".into(), data);
    Ok(req.call.json(Value::Object(body)))
}

/// A resolver's 200 answer as JSON, or its non-200 response.
async fn body_of(res: axum::response::Response) -> Result<Result<Value, axum::response::Response>, crate::api::Fallback> {
    if res.status() != axum::http::StatusCode::OK {
        return Ok(Err(res));
    }
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .map_err(|_| crate::api::Fallback::after_write("graphql: resolver body"))?;
    serde_json::from_slice(&bytes)
        .map(Ok)
        .map_err(|_| crate::api::Fallback::after_write("graphql: resolver json"))
}
