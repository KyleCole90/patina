//! Wave 30: UI documents no earlier resolver answered
//! (`rust/docs/groups/w29-graphql-coverage-inventory.md`). Each is registered
//! exactly as the browser sends it (`docs/w30.json`, from
//! `rust/scripts/graphql/coverage/extract.py`) and answered by the builders
//! that already serve its fields, cut to its selection with `exec::select`.

mod assignments;
mod course_lists;
mod discussions;
mod rubrics;
mod share;
mod submissions;

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::{Map, Value};

use super::doc::doc_hash;
use super::{GqlRequest, Outcome, Resolver};

/// `Name:form[:variant]` -> document text, as the UI sends it.
fn texts() -> &'static HashMap<String, String> {
    static T: OnceLock<HashMap<String, String>> = OnceLock::new();
    T.get_or_init(|| serde_json::from_str(include_str!("../docs/w30.json")).expect("docs/w30.json"))
}

#[derive(Clone, Copy)]
enum Doc {
    StudentFilter,
    EntriesByStudent,
    SubmissionsByAssignment,
    UpdateTopic,
    ReadState,
    CourseNotifications,
    UpdateCourseNotifications,
    ShareAssignments,
    StudentLoggedOut,
    AccountRubrics,
    SharedAccountRubric,
    FeaturesRubric,
    SubmissionForComments,
    CourseAssignmentGroups,
    CourseModules,
}

/// The documents this module answers, by `docs/w30.json` key.
const PORTED: &[(&str, Doc)] = &[
    ("GetStudentDiscussionQuery:plain", Doc::StudentFilter),
    ("GetDiscussionEntriesByStudentQuery:plain", Doc::EntriesByStudent),
    ("GetDiscussionEntriesByStudentQuery:apollo", Doc::EntriesByStudent),
    ("GetSubmissionByAssignmentQuery:plain", Doc::SubmissionsByAssignment),
    ("GetSubmissionByAssignmentQuery:apollo", Doc::SubmissionsByAssignment),
    ("updateDiscussionTopic:apollo", Doc::UpdateTopic),
    ("UpdateDiscussionReadState:apollo", Doc::ReadState),
    ("GetNotificationPreferences:apollo", Doc::CourseNotifications),
    ("UpdateCourseNotificationPreferences:apollo", Doc::UpdateCourseNotifications),
    ("CourseAndModulePicker_AssignmentsByCourseIdQuery:plain", Doc::ShareAssignments),
    ("CourseAndModulePicker_AssignmentsByCourseIdQuery:apollo", Doc::ShareAssignments),
    ("GetStudentAssignmentLoggedOut:apollo", Doc::StudentLoggedOut),
    ("AccountRubricsQuery:plain", Doc::AccountRubrics),
    ("SharedAccountRubricQuery:plain", Doc::SharedAccountRubric),
    ("FeaturesRubricQuery:plain", Doc::FeaturesRubric),
    ("FeaturesRubricQuery:apollo", Doc::FeaturesRubric),
    ("GetSubmissionForComments:apollo", Doc::SubmissionForComments),
    ("GetCourseAssignmentGroups:plain", Doc::CourseAssignmentGroups),
    ("GetCourseAssignmentGroups:apollo", Doc::CourseAssignmentGroups),
    ("GetCourseModulesDeprecated:plain", Doc::CourseModules),
    ("GetCourseModulesDeprecated:apollo", Doc::CourseModules),
];

/// `(operation name, hash, doc)` for each ported document.
fn hashes() -> &'static [(String, String, Doc)] {
    static H: OnceLock<Vec<(String, String, Doc)>> = OnceLock::new();
    H.get_or_init(|| {
        PORTED
            .iter()
            .map(|(key, doc)| {
                let text = texts().get(*key).unwrap_or_else(|| panic!("docs/w30.json has no {key}"));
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
        Doc::StudentFilter => resolver!(discussions::student_filter),
        Doc::EntriesByStudent => resolver!(discussions::entries_by_student),
        Doc::SubmissionsByAssignment => resolver!(submissions::submissions_by_assignment),
        Doc::UpdateTopic => resolver!(discussions::update_topic),
        Doc::ReadState => resolver!(discussions::read_state),
        Doc::CourseNotifications => resolver!(super::ops_w16_notif::get_course),
        Doc::UpdateCourseNotifications => resolver!(super::ops_w16_notif::update_course),
        Doc::ShareAssignments => resolver!(share::assignments_by_course),
        Doc::StudentLoggedOut => resolver!(assignments::student_logged_out),
        Doc::AccountRubrics => resolver!(rubrics::account_rubrics),
        Doc::SharedAccountRubric => resolver!(rubrics::shared_account_rubric),
        Doc::FeaturesRubric => resolver!(rubrics::features_rubric),
        Doc::SubmissionForComments => resolver!(submissions::for_comments),
        Doc::CourseAssignmentGroups => resolver!(course_lists::assignment_groups),
        Doc::CourseModules => resolver!(course_lists::modules),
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
