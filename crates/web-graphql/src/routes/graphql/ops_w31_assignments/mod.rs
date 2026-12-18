//! Wave 31: the teacher assignment page documents
//! (`ui/shared/assignments/graphql/teacher`,
//! `ui/features/assignments_show_teacher_deprecated`), the student
//! `createSubmission` and SpeedGrader's `createSubmissionComment`. Each is
//! registered exactly as the browser sends it (`docs/w31_assignments.json`)
//! and answered with a superset of its fields, cut to its selection with
//! `exec::select`.

mod search;
mod submit;
mod teacher;
mod update;

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::{Map, Value};

use super::doc::doc_hash;
use super::{GqlRequest, Outcome, Resolver};

/// `Name:form` -> document text, as the UI sends it.
fn texts() -> &'static HashMap<String, String> {
    static T: OnceLock<HashMap<String, String>> = OnceLock::new();
    T.get_or_init(|| serde_json::from_str(include_str!("../docs/w31_assignments.json")).expect("docs/w31_assignments.json"))
}

#[derive(Clone, Copy)]
enum Doc {
    TeacherAssignment,
    SearchStudents,
    SetWorkflow,
    SaveAssignment,
    CreateSubmission,
    SpeedGraderComment,
}

/// The documents this module answers, by `docs/w31_assignments.json` key.
const PORTED: &[(&str, Doc)] = &[
    ("GetTeacherAssignment:apollo", Doc::TeacherAssignment),
    ("GetTeacherAssignment:plain", Doc::TeacherAssignment),
    ("GetTeacherAssignmentDeprecated:apollo", Doc::TeacherAssignment),
    ("GetTeacherAssignmentDeprecated:plain", Doc::TeacherAssignment),
    ("SearchStudents:apollo", Doc::SearchStudents),
    ("SearchStudents:plain", Doc::SearchStudents),
    ("SetWorkflow:apollo", Doc::SetWorkflow),
    ("SetWorkflow:plain", Doc::SetWorkflow),
    ("SaveAssignment:apollo", Doc::SaveAssignment),
    ("SaveAssignment:plain", Doc::SaveAssignment),
    ("CreateSubmission:apollo", Doc::CreateSubmission),
    ("CreateSubmission:plain", Doc::CreateSubmission),
    ("CreateSpeedGraderSubmissionComment:apollo", Doc::SpeedGraderComment),
    ("CreateSpeedGraderSubmissionComment:plain", Doc::SpeedGraderComment),
];

/// `(operation name, hash, doc)` for each ported document.
fn hashes() -> &'static [(String, String, Doc)] {
    static H: OnceLock<Vec<(String, String, Doc)>> = OnceLock::new();
    H.get_or_init(|| {
        PORTED
            .iter()
            .map(|(key, doc)| {
                let text = texts().get(*key).unwrap_or_else(|| panic!("docs/w31_assignments.json has no {key}"));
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
    Some(match doc {
        Doc::TeacherAssignment => resolver!(teacher::teacher_assignment),
        Doc::SearchStudents => resolver!(teacher::search_students),
        Doc::SetWorkflow => resolver!(update::update_assignment, true),
        Doc::SaveAssignment => resolver!(update::update_assignment, false),
        Doc::CreateSubmission => resolver!(submit::create_submission),
        Doc::SpeedGraderComment => resolver!(super::ops_wave6::handle_create_student_submission_comment, true, super::ops_wave6::CommentDoc::SpeedGrader),
    })
}

/// `data` cut to the request document's selection, as a 200 answer.
pub(super) fn answer(req: &GqlRequest, data: Value, errors: Option<Value>) -> Outcome {
    let data = super::exec::select(&req.raw_query, &req.variables, &[], &data)
        .map_err(crate::api::Fallback::after_write)?;
    let mut body = Map::new();
    if let Some(errors) = errors {
        body.insert("errors".into(), errors);
    }
    body.insert("data".into(), data);
    Ok(req.call.json(Value::Object(body)))
}
