//! `HorizonController`:
//! - `POST /courses/:course_id/canvas_career_conversion` (`horizon#convert_course`)
//! - `POST /courses/:course_id/canvas_career_reversion` (`horizon#revert_course`)

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::courses_rows as cdb;
use canvas_db::feature_flags::ContextRef;
use canvas_jobs::progress;
use canvas_jobs::queue::{Strand, priority};
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue, Sender, Target};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::json;

use super::{Outcome, Perm, find_course_full, web_refuse_at};
use crate::AppState;
use crate::api::{self, Call, Fallback};
use crate::page::error_pages::ErrorAt;

const HORIZON_SUBMISSION_TYPES: &[&str] = &["online_text_entry", "online_upload", "external_tool"];

/// `POST /courses/:course_id/canvas_career_conversion` (`horizon#convert_course`).
pub async fn convert_course(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| convert_action(call, course_id, xhr, wants_json)).await
}

/// `POST /courses/:course_id/canvas_career_reversion` (`horizon#revert_course`).
pub async fn revert_course(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let xhr = crate::routes::inbox::is_xhr(&req);
    let wants_json = crate::routes::inbox::wants_json(&req);
    api::serve_json(app, req, move |call| revert_action(call, course_id, xhr, wants_json)).await
}

async fn authorize_horizon(
    call: &Call,
    raw_course: &str,
    wants_json: bool,
) -> Result<Result<(cdb::CourseFull, i64), Response>, Fallback> {
    let course = match find_course_full(call, raw_course, false).await? {
        Ok(c) => c,
        Err(_) => return Err(Fallback::NOT_FOUND),
    };
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        accounts: vec![AccountId(course.account_id), AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            p.grants(c, me.map(UserId), "manage_courses_admin")
        })
        .await?;
    let Some(uid) = me.filter(|_| allowed) else {
        return web_refuse_at(call, wants_json, ErrorAt::new("Course", course.id, None)).map(Err);
    };
    Ok(Ok((course, uid)))
}

fn active_model_error(class: &str, id: i64, attr: &str, msg: &str) -> RubyValue {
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

fn error_entry(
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
pub(crate) fn validation_errors<T>(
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

async fn convert_action(call: Call, raw_course: String, xhr: bool, wants_json: bool) -> Outcome {
    let (course, me) = match authorize_horizon(&call, &raw_course, wants_json).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let cid = course.id;
    let origin = call.origin.as_str();
    let data = cdb::horizon_validation_data(pool, cid).await?;

    let errors = validation_errors(cid, &data, error_entry);
    let has_published_quizzes = errors.iter().any(|(key, _)| *key == "quizzes");
    let error_pairs: Vec<_> = errors.into_iter()
        .map(|(key, errors)| (RubyValue::Symbol(key.into()), RubyValue::Array(errors)))
        .collect();

    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = ruby::shard_id_from_default(default_shard);

    if error_pairs.is_empty() && !has_published_quizzes {
        if !course.horizon_course {
            // Check flag before any write so a flag eval error doesn't leave partial state.
            let ingest = super::settings::flag_enabled(
                &call,
                ContextRef::Account(course.account_id),
                "horizon_course_setting",
            )
            .await?;
            let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
            cdb::set_course_horizon(&mut *tx, cid, true, now)
                .await
                .map_err(Fallback::after_write)?;
            if ingest {
                let global_root = if default_shard == 0 {
                    course.root_account_id
                } else {
                    default_shard * 10_000_000_000_000 + course.root_account_id
                };
                let global_course = if default_shard == 0 {
                    cid
                } else {
                    default_shard * 10_000_000_000_000 + cid
                };
                let job = RubyJob::PerformableMethod(
                    PerformableMethod::on_record("Course", cid, "ingest_horizon_content")
                        .sender(Sender::Bypass),
                );
                let opts = RubyOptions {
                    priority: priority::NORMAL,
                    strand: Strand::N(
                        "horizon_content_discovery".into(),
                        Some(global_root.to_string()),
                    ),
                    singleton: Some(format!("horizon_content_discovery:{global_course}")),
                    shard_id,
                    ..Default::default()
                };
                ruby::enqueue(&mut *tx, &job, &opts, now)
                    .await
                    .map_err(Fallback::after_write)?;
            }
            tx.commit().await.map_err(Fallback::after_write)?;
        }
        let mut res = call.json(json!({ "success": true }));
        super::w16_b2::apply_cache_buster(&mut res, xhr);
        return Ok(res);
    }

    if has_published_quizzes {
        let mut res = call.json(json!({
            "errors": "There are still classic quizzes in the course. Please convert them to new quizzes first."
        }));
        super::w16_b2::apply_cache_buster(&mut res, xhr);
        return Ok(res);
    }

    let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
    let prog = progress::create(&mut *tx, "convert_course_to_horizon", "Course", cid, Some(me), now)
        .await
        .map_err(Fallback::after_write)?;
    let kwargs = vec![
        (
            "context".into(),
            RubyValue::ActiveRecord {
                class: "Course".into(),
                id: cid,
            },
        ),
        ("errors".into(), RubyValue::Hash(error_pairs)),
    ];
    let opts = RubyOptions {
        priority: priority::HIGH,
        run_at: Some(now),
        shard_id,
        ..Default::default()
    };
    ruby::progress_process_job(
        &mut *tx,
        &prog,
        Target::Class("Courses::HorizonService".into()),
        "convert_course_to_horizon",
        vec![],
        kwargs,
        opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;
    tx.commit().await.map_err(Fallback::after_write)?;

    let mut res = call.json(prog.json(None, origin));
    super::w16_b2::apply_cache_buster(&mut res, xhr);
    Ok(res)
}

async fn revert_action(call: Call, raw_course: String, xhr: bool, wants_json: bool) -> Outcome {
    let (course, _me) = match authorize_horizon(&call, &raw_course, wants_json).await? {
        Ok(v) => v,
        Err(res) => return Ok(res),
    };
    if course.horizon_course {
        let pool = call.ctx.app.db.default_pool();
        let now = call.ctx.clock.now_naive();
        let mut tx = pool.begin().await.map_err(Fallback::after_write)?;
        cdb::set_course_horizon(&mut *tx, course.id, false, now)
            .await
            .map_err(Fallback::after_write)?;
        tx.commit().await.map_err(Fallback::after_write)?;
    }
    let mut res = call.json(json!({ "success": true }));
    super::w16_b2::apply_cache_buster(&mut res, xhr);
    Ok(res)
}
