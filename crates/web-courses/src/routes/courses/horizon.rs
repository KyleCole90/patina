//! `HorizonController`:
//! - `POST /courses/:course_id/canvas_career_conversion` (`horizon#convert_course`)
//! - `POST /courses/:course_id/canvas_career_reversion` (`horizon#revert_course`)

pub use canvas_web_core::routes::courses::horizon::*;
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
            activate(pool, &course, default_shard, ingest, now).await?;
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

/// The immediate conversion and the background job share the after-save
/// discovery job, including its global account strand and course singleton.
pub async fn activate(
    pool: &canvas_db::PgPool,
    course: &cdb::CourseFull,
    default_shard: i64,
    ingest: bool,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let cid = course.id;
    let shard_id = ruby::shard_id_from_default(default_shard);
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
                .sender(Sender::SelfObject),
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
    Ok(())
}
