//! The part of `routes::courses::horizon` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/courses/horizon.rs.

use canvas_db::courses_rows as cdb;
use canvas_jobs::ruby::RubyValue;

pub const HORIZON_SUBMISSION_TYPES: &[&str] = &["online_text_entry", "online_upload", "external_tool"];

pub fn active_model_error(class: &str, id: i64, attr: &str, msg: &str) -> RubyValue {
    RubyValue::Object {
        class: "ActiveModel::Error".into(),
        ivars: vec![
            (
                RubyValue::Str("base".into()),
                RubyValue::ActiveRecord { class: class.into(), id },
            ),
            (RubyValue::Str("attribute".into()), RubyValue::Symbol(attr.into())),
            (RubyValue::Str("raw_type".into()), RubyValue::Str(msg.into())),
            (RubyValue::Str("type".into()), RubyValue::Str(msg.into())),
            (RubyValue::Str("options".into()), RubyValue::Hash(Vec::new())),
        ],
    }
}

pub fn error_entry(
    class: &str,
    id: i64,
    name: Option<&str>,
    link: String,
    attrs: Vec<(&str, String)>,
) -> RubyValue {
    let errors_hash = attrs
        .into_iter()
        .map(|(attr, msg)| {
            (
                RubyValue::Symbol(attr.into()),
                RubyValue::Array(vec![active_model_error(class, id, attr, &msg)]),
            )
        })
        .collect();
    RubyValue::Hash(vec![
        (RubyValue::Symbol("id".into()), RubyValue::Int(id)),
        (
            RubyValue::Symbol("name".into()),
            name.map(|s| RubyValue::Str(s.into())).unwrap_or(RubyValue::Nil),
        ),
        (RubyValue::Symbol("link".into()), RubyValue::Str(link)),
        (RubyValue::Symbol("errors".into()), RubyValue::Hash(errors_hash)),
    ])
}

/// Both Horizon actions run the same validators. Conversion serializes
/// ActiveModel errors into a job, validation renders them as JSON.
pub fn validation_errors<T>(
    cid: i64,
    data: &cdb::HorizonValidationData,
    error_entry: impl Fn(&str, i64, Option<&str>, String, Vec<(&str, String)>) -> T,
) -> Vec<(&'static str, Vec<T>)> {
    let mut assignments_errs = Vec::new();
    for a in &data.assignments {
        let mut errs: Vec<(&str, String)> = Vec::new();
        if a.group_category_id.is_some() {
            errs.push(("group_category", "Group category should not exist".into()));
        }
        let invalid: Vec<&str> = a
            .submission_types
            .as_deref()
            .unwrap_or("")
            .split(',')
            .filter(|s| !s.is_empty() && !HORIZON_SUBMISSION_TYPES.contains(s))
            .collect();
        if !invalid.is_empty() {
            let formatted = invalid
                .iter()
                .map(|s| format!("\"{s}\""))
                .collect::<Vec<_>>()
                .join(", ");
            errs.push((
                "submission_types",
                format!("Invalid submission types for Canvas Career course: [{formatted}]"),
            ));
        }
        if a.peer_reviews.unwrap_or(false) || a.peer_reviews_assigned.unwrap_or(false) {
            errs.push(("peer_reviews", "Peer reviews are not supported".into()));
        }
        if a.has_active_rubric {
            errs.push(("rubric", "Rubric is not supported".into()));
        }
        if a.workflow_state == "published" && !a.has_published_module {
            errs.push(("workflow_state", "Assignment must have a published module".into()));
        }
        if !errs.is_empty() {
            assignments_errs.push(error_entry(
                "Assignment",
                a.id,
                a.title.as_deref(),
                format!("/courses/{cid}/assignments/{}", a.id),
                errs,
            ));
        }
    }

    let groups_errs: Vec<T> = data
        .groups
        .iter()
        .map(|g| {
            error_entry(
                "Group",
                g.id,
                g.name.as_deref(),
                // `course_groups_url(course, entity.id)` uses format separator `.`
                format!("/courses/{cid}/groups.{}", g.id),
                vec![("groups", "Groups are not supported".into())],
            )
        })
        .collect();

    let discussions_errs: Vec<T> = data
        .discussions
        .iter()
        .map(|d| {
            error_entry(
                "DiscussionTopic",
                d.id,
                d.name.as_deref(),
                format!("/courses/{cid}/discussion_topics/{}", d.id),
                vec![("discussion_type", "Discussions are not supported".into())],
            )
        })
        .collect();

    let quizzes_errs = data.quizzes.iter()
        .filter(|q| q.workflow_state == "available")
        .map(|q| error_entry(
            "Quizzes::Quiz",
            q.id,
            q.title.as_deref(),
            format!("/courses/{cid}/quizzes/{}", q.id),
            vec![("quiz_type", "Published classic quizzes are not supported in Canvas Career courses.".into())],
        ))
        .collect();

    let collaborations_errs: Vec<T> = data
        .collaborations
        .iter()
        .map(|c| {
            error_entry(
                "Collaboration",
                c.id,
                c.name.as_deref(),
                format!("/courses/{cid}/collaborations/{}", c.id),
                vec![("collaborations", "Collaborations are not supported".into())],
            )
        })
        .collect();

    let outcomes_errs: Vec<T> = data
        .outcomes
        .iter()
        .map(|o| {
            error_entry(
                "LearningOutcome",
                o.id,
                o.name.as_deref(),
                format!("/courses/{cid}/outcomes/{}", o.id),
                vec![("outcomes", "Outcomes are not supported".into())],
            )
        })
        .collect();

    [
        ("assignments", assignments_errs),
        ("groups", groups_errs),
        ("discussions", discussions_errs),
        ("quizzes", quizzes_errs),
        ("collaborations", collaborations_errs),
        ("outcomes", outcomes_errs),
    ].into_iter().filter(|(_, errors)| !errors.is_empty()).collect()
}
