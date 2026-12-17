//! Posting and hiding grades share the same visibility rules. The two
//! section-only mutations additionally reject missing and duplicate sections.
use super::*;
use crate::routes::outcomes_rubrics::common::{ContextObj, Perm, scope_for_context};
use canvas_db::{graphql_w12_writes as db, outcomes_rubrics_rows as ordb};
use canvas_jobs::{
    progress,
    ruby::{self, RubyValue},
};
use canvas_policy::coursework_facts::{self, CourseworkScope};
use canvas_policy::ids::UserId;
use canvas_policy::outcomes_rubrics_facts::OutcomesRubricsScope;

fn ids(
    req: &GqlRequest,
    field: &Sel,
    input: &mut Value,
    key: &str,
    kind: &str,
) -> Result<Option<Vec<i64>>, Outcome> {
    let Some(values) = input.get_mut(key).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let mut result = Vec::new();
    let mut prepared = Vec::new();
    for value in values
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(std::slice::from_ref(values))
    {
        let raw = helpers::id_text(value);
        let Some(text) = helpers::prepared_root_id(req, &raw, kind, &field.key)? else {
            return Err(Err(helpers::prepared_list_error()));
        };
        result.push(crate::api::find::where_id(&text).unwrap_or(crate::api::find::NO_ROW));
        prepared.push(Value::String(text));
    }
    *values = Value::Array(prepared);
    Ok(Some(result))
}

pub(super) async fn apply(
    req: &GqlRequest,
    field: &Sel,
    mut input: Value,
    payload: &mut Value,
) -> Result<(), Outcome> {
    let pool = req.call.ctx.app.db.default_pool();
    let now = req.call.ctx.clock.now_naive();
    let hide = field.name.starts_with("hide");
    let by_section = field.name.ends_with("ForSections");
    let graded = input["gradedOnly"].as_bool().unwrap_or(false);
    let fail = |message: &str| settings::failure(req, field, message);
    let missing = || fail("not found");
    let raw = helpers::id_text(&input["assignmentId"]);
    let Some(text) = helpers::prepared_root_id(req, &raw, "Assignment", &field.key)? else {
        return Err(missing());
    };
    let id = crate::api::find::where_id(&text).ok_or_else(missing)?;
    input["assignmentId"] = Value::String(text);
    let section_ids = ids(req, field, &mut input, "sectionIds", "Section")?;
    let only = ids(req, field, &mut input, "onlyStudentIds", "User")?;
    let skip = ids(req, field, &mut input, "skipStudentIds", "User")?;
    let asg = db::assignment_brief(pool, id)
        .await
        .map_err(|e| Err(db_err(e)))?
        .filter(|a| {
            matches!(
                a.assignment_type.as_str(),
                "Assignment" | "PeerReviewSubAssignment"
            ) && a.context_type == "Course"
        })
        .ok_or_else(missing)?;
    let course = ordb::find_course(pool, asg.context_id)
        .await
        .map_err(|e| Err(db_err(e)))?
        .ok_or_else(missing)?;
    let ctx = ContextObj::Course(course);
    let me = Some(UserId(req.user_id));
    let mut perm = Perm::load(
        &req.call,
        scope_for_context(&ctx, me),
        &OutcomesRubricsScope::default(),
    )
    .await
    .map_err(Err)?;
    if asg.assignment_type == "PeerReviewSubAssignment"
        && !perm
            .course_feature_enabled(asg.context_id, "peer_review_allocation_and_grading")
            .await
            .map_err(Err)?
    {
        return Err(missing());
    }
    let scope = CourseworkScope {
        assignments: vec![id],
        ..Default::default()
    };
    coursework_facts::load(pool, &mut perm.facts, &scope)
        .await
        .map_err(|e| Err(db_err(e)))?;
    if !perm
        .ask(|p| {
            p.facts
                .coursework
                .assignments
                .get(&id)
                .is_some_and(|a| p.grants(a, me, "grade"))
        })
        .await
        .map_err(Err)?
    {
        return Err(missing());
    }
    if asg.moderated_grading == Some(true) && asg.grades_published_at.is_none() {
        let action = if hide { "hidden" } else { "posted" };
        let restriction = if by_section { " by section" } else { "" };
        return Err(fail(&format!(
            "Assignments under moderation cannot be {action}{restriction} before grades are published"
        )));
    }
    if section_ids.is_some() && asg.anonymous_grading == Some(true) {
        if by_section && hide {
            if !canvas_db::graphql_grading::unposted_anonymous_assignment_ids(pool, &[id])
                .await
                .map_err(|e| Err(db_err(e)))?
                .is_empty()
            {
                return Err(fail("Anonymous assignments cannot be hidden by section"));
            }
        } else {
            return Err(fail("Anonymous assignments cannot be posted by section"));
        }
    }
    if graded && asg.anonymous_grading == Some(true) {
        return Err(fail(
            "Anonymous assignments cannot be posted by graded only",
        ));
    }
    if only.is_some() && skip.is_some() {
        let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None)
            .await
            .map_err(Err)?;
        return Err(fail(&crate::i18n::t_inferred(
            &locale,
            "{a} and {b} cannot be used together",
            &[("a", "only_student_ids"), ("b", "skip_student_ids")],
        )));
    }
    let course = asg.context_id;
    let sections = if let Some(wanted) = &section_ids {
        let mut sections = rows::active_course_sections(pool, course)
            .await
            .map_err(|e| Err(db_err(e)))?;
        sections.retain(|s| wanted.contains(&s.id));
        if by_section && (sections.is_empty() || sections.len() != wanted.len()) {
            return Err(fail("Invalid section ids"));
        }
        Some(sections)
    } else {
        None
    };
    let mut visible = sections
        .as_ref()
        .map(|rows| rows.iter().map(|s| s.id).collect::<Vec<_>>());
    if !db::full_visibility_instructor(pool, course, req.user_id)
        .await
        .map_err(|e| Err(db_err(e)))?
    {
        let vis = canvas_db::graphql_reads::user_section_visibilities(pool, course, req.user_id)
            .await
            .map_err(|e| Err(db_err(e)))?;
        if !vis.is_empty() && vis.iter().all(|(_, limited)| *limited) {
            visible = Some(
                vis.into_iter()
                    .map(|(id, _)| id)
                    .filter(|id| {
                        visible
                            .as_ref()
                            .is_none_or(|sections| sections.contains(id))
                    })
                    .collect(),
            );
        }
    }
    let submissions = db::posting_submission_ids(
        pool,
        id,
        course,
        graded,
        visible.as_deref(),
        only.as_deref(),
        skip.as_deref(),
    )
    .await
    .map_err(|e| Err(db_err(e)))?;
    let (tag, mutation) = match (hide, by_section) {
        (true, true) => (
            "hide_assignment_grades_for_sections",
            "HideAssignmentGradesForSections",
        ),
        (true, false) => ("hide_assignment_grades", "HideAssignmentGrades"),
        (false, true) => (
            "post_assignment_grades_for_sections",
            "PostAssignmentGradesForSections",
        ),
        (false, false) => ("post_assignment_grades", "PostAssignmentGrades"),
    };
    if field.children.iter().any(|c| c.name == "assignment") {
        if let Some(row) = canvas_db::serializer_assignment_rows::assignments(pool, &[id])
            .await
            .map_err(|e| Err(db_err(e)))?
            .pop()
        {
            payload["assignment"] =
                super::super::objects::assignment_attributes(req, "Assignment", &row);
        }
    }
    if let Some(rows) = &sections {
        payload["sections"]=Value::Array(rows.iter().map(|s|json!({"__typename":"Section","_id":s.id.to_string(),"id":helpers::encode_relay_id("Section",s.id),"name":s.name})).collect());
    }
    let shard = canvas_db::default_shard_id(pool)
        .await
        .map_err(|e| Err(db_err(e)))?;
    let mut conn = pool.acquire().await.map_err(|e| Err(db_err(e)))?;
    let progress = progress::create(&mut conn, tag, "Course", course, None, now)
        .await
        .map_err(|e| Err(db_err(e)))?;
    let mut opts = ruby::progress_job_options(ruby::shard_id_from_default(shard));
    opts.priority = canvas_jobs::queue::priority::HIGH;
    let mut kwargs = vec![
        (
            "progress".to_string(),
            RubyValue::ActiveRecord {
                class: "Progress".into(),
                id: progress.id,
            },
        ),
        (
            "submission_ids".to_string(),
            RubyValue::Array(submissions.into_iter().map(RubyValue::Int).collect()),
        ),
    ];
    if !hide {
        let names = sections.as_ref().map_or(RubyValue::Nil, |rows| {
            RubyValue::Array(rows.iter().map(|s| RubyValue::Str(s.name.clone())).collect())
        });
        kwargs.push((
            "posting_params".to_string(),
            RubyValue::Hash(vec![
                (
                    RubyValue::Symbol("graded_only".into()),
                    RubyValue::Bool(graded),
                ),
                (RubyValue::Symbol("section_names".into()), names),
            ]),
        ));
    }
    kwargs.push((
        "skip_content_participation_refresh".into(),
        RubyValue::Bool(false),
    ));
    ruby::progress_process_job(
        &mut conn,
        &progress,
        ruby::Target::ActiveRecord {
            class: asg.assignment_type,
            id,
        },
        if hide {
            "hide_submissions"
        } else {
            "post_submissions"
        },
        vec![],
        kwargs,
        opts,
        true,
        now,
    )
    .await
    .map_err(|e| Err(Fallback::after_write(e)))?;
    drop(conn);
    if let Some(root) = asg.root_account_id {
        let mut entries = vec![
            (root, format!("assignment_{id}")),
            (root, format!("progress_{}", progress.id)),
        ];
        for section in sections.into_iter().flatten() {
            entries.push((root, format!("course_section_{}", section.id)));
        }
        super::super::audit::log(req, mutation, &input, &entries)
            .await
            .map_err(Err)?;
    }
    payload["progress"] = json!({"__typename":"Progress","_id":progress.id.to_string(),"id":helpers::encode_relay_id("Progress",progress.id),"tag":progress.tag,"state":progress.workflow_state,"message":progress.message,"completion":progress.completion,"createdAt":helpers::iso8601(progress.created_at),"updatedAt":helpers::iso8601(progress.updated_at)});
    Ok(())
}
