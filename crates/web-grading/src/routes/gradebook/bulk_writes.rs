//! Gradebook API bulk write endpoints (`GradebooksController`):
//! - `PUT /api/v1/courses/{course_id}/update_final_grade_overrides`
//! - `PUT /api/v1/courses/{course_id}/apply_score_to_ungraded_submissions`

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::RubyValue;
use canvas_db::feature_flags::ContextRef;
use canvas_db::gradebook_rows as db;
use canvas_flags::Env as FlagEnv;
use canvas_jobs::ruby::{self, PerformableMethod, RubyJob};
use canvas_policy::facts::Settings;
use serde_json::json;

use super::pages::flag_on;
use super::{Perms, load_course, progress_json, unauthorized};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};
use crate::routes::courses::{Outcome, accept_language, english, require_user};

pub async fn update_final_grade_overrides(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        handle_update_final_grade_overrides(call, course_id, lang)
    })
    .await
}

pub async fn apply_score_to_ungraded_submissions(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        handle_apply_score_to_ungraded_submissions(call, course_id, lang)
    })
    .await
}

async fn handle_update_final_grade_overrides(
    call: Call,
    raw_course_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    english(&call, lang.as_deref()).await?;
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let mut perms = Perms::load(&call, &course).await?;
    if !perms.grants_course_any(course.id, Some(me), &["manage_grades"]).await? {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);
    let fenv = FlagEnv {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let fgo_flag = flag_on(&fenv, ContextRef::Course(course.id), "final_grades_override").await?;
    let cs = Settings::parse(course.settings.as_deref());
    let allow_fgo = fgo_flag
        && cs.get("allow_final_grade_override").is_some_and(|v| {
            v.as_bool() == Some(true) || v.as_str() == Some("true")
        });
    if !allow_fgo {
        return Ok(unauthorized(&call));
    }

    let grading_period_id = if let Some(raw_gp) = call.params.value("grading_period_id") {
        let gp_text = raw_gp.text().unwrap_or("");
        let parsed = gp_text.trim().parse::<i64>().ok();
        let found = if let Some(gpid) = parsed {
            let (gps, _) =
                db::course_grading_periods(pool, course.id, course.enrollment_term_id).await?;
            gps.iter().find(|gp| gp.id == gpid).map(|gp| gp.id)
        } else {
            None
        };
        if found.is_none() {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_grading_period" }),
            )));
        }
        found
    } else {
        None
    };

    let override_param = match call.params.require("override_scores") {
        Ok(p) => p,
        Err(e) => return Ok(call.error(e)),
    };
    let permit_item = |map: &indexmap::IndexMap<String, Param>| -> Result<RubyValue, Fallback> {
        let mut entries = Vec::new();
        for key in ["student_id", "override_score", "override_status_id"] {
            if let Some(val) = map.get(key) {
                if matches!(val, Param::Str(_) | Param::Num(_) | Param::Bool(_) | Param::Null) {
                    entries.push((RubyValue::Str(key.into()), param_to_ruby(val)?));
                }
            }
        }
        Ok(RubyValue::HashWithIndifferentAccess(entries))
    };
    let override_updates_ruby = if let Some(items) = param_list(override_param) {
        let mut ruby_updates = Vec::with_capacity(items.len());
        for item in items {
            if let Param::Hash(map) = item {
                ruby_updates.push(permit_item(map)?);
            }
        }
        RubyValue::Array(ruby_updates)
    } else if let Param::Hash(map) = override_param {
        permit_item(map)?
    } else {
        RubyValue::Nil
    };

    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = ruby::shard_id_from_default(default_shard);
    let mut conn = canvas_db::shards::begin_write(pool).await?;
    let progress = db::create_progress(
        &mut conn,
        course.id,
        "Course",
        None,
        "override_grade_update",
        now,
    )
    .await?;

    let gp_arg = match grading_period_id {
        Some(id) => RubyValue::ActiveRecord {
            class: "GradingPeriod".into(),
            id,
        },
        None => RubyValue::Nil,
    };
    let pm = PerformableMethod::on_class(
        "Gradebook::FinalGradeOverrides",
        "process_bulk_update",
    )
    .args(vec![
        RubyValue::ActiveRecord { class: "Progress".into(), id: progress.id },
        RubyValue::ActiveRecord { class: "Course".into(), id: course.id },
        RubyValue::ActiveRecord { class: "User".into(), id: me },
        override_updates_ruby,
        gp_arg,
    ]);
    let job = RubyJob::ProgressWork {
        progress_id: progress.id,
        method: pm,
    };
    let opts = ruby::progress_job_options(shard_id);
    let enqueued = ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    if let Some(job_id) = enqueued.id() {
        db::set_progress_delayed_job_id(&mut conn, progress.id, &job_id.to_string(), now).await?;
    }
    conn.commit().await?;

    Ok(call.json(progress_json(&progress, &call.origin)?))
}

async fn handle_apply_score_to_ungraded_submissions(
    call: Call,
    raw_course_id: String,
    lang: Option<String>,
) -> Outcome {
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    english(&call, lang.as_deref()).await?;
    let course = match load_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let mut perms = Perms::load(&call, &course).await?;
    if !perms.grants_course_any(course.id, Some(me), &["manage_grades"]).await? {
        return Ok(unauthorized(&call));
    }

    let pool = call.ctx.app.db.default_pool();
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .map(|a| a.id);
    let fenv = FlagEnv {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let allow_apply =
        flag_on(&fenv, ContextRef::Account(course.account_id), "apply_score_to_ungraded").await?;
    if !allow_apply {
        return Ok(unauthorized(&call));
    }

    let excused = param_bool(call.params.value("excused"));
    let percent_param = call.params.value("percent").filter(|p| param_present(p));
    if percent_param.is_none() && !excused {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "no_score_or_excused_provided" }),
        )));
    }

    let percent_value = if let Some(p) = percent_param {
        if excused {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "cannot_both_score_and_excuse" }),
            )));
        }
        let v = param_ruby_to_f64(p);
        if !(0.0..=100.0).contains(&v) {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "error": "invalid_percent_value" }),
            )));
        }
        Some(v)
    } else {
        None
    };

    let mark_as_missing = param_bool(call.params.value("mark_as_missing"));
    let only_past_due = param_bool(call.params.value("only_past_due"));

    let student_ids_param = call.params.value("student_ids").filter(|p| param_present(p));
    let Some(student_ids_param) = student_ids_param else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "no_student_ids_provided" }),
        )));
    };
    let assignment_ids_param = call.params.value("assignment_ids").filter(|p| param_present(p));
    let Some(assignment_ids_param) = assignment_ids_param else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "error": "no_assignment_ids_provided" }),
        )));
    };

    let options_struct = RubyValue::Struct {
        class: "Gradebook::ApplyScoreToUngradedSubmissions::Options".into(),
        fields: vec![
            (RubyValue::Str("excused".into()), RubyValue::Bool(excused)),
            (RubyValue::Str("mark_as_missing".into()), RubyValue::Bool(mark_as_missing)),
            (
                RubyValue::Str("only_apply_to_past_due".into()),
                RubyValue::Bool(only_past_due),
            ),
            (
                RubyValue::Str("percent".into()),
                percent_value.map_or(RubyValue::Nil, RubyValue::Float),
            ),
            (
                RubyValue::Str("assignment_ids".into()),
                param_to_ruby(assignment_ids_param)?,
            ),
            (
                RubyValue::Str("student_ids".into()),
                param_to_ruby(student_ids_param)?,
            ),
        ],
    };

    let now = call.ctx.clock.now_naive();
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_id = ruby::shard_id_from_default(default_shard);
    let mut conn = canvas_db::shards::begin_write(pool).await?;
    let progress = db::create_progress(
        &mut conn,
        course.id,
        "Course",
        None,
        "apply_score_to_ungraded_assignments",
        now,
    )
    .await?;

    let pm = PerformableMethod::on_class(
        "Gradebook::ApplyScoreToUngradedSubmissions",
        "process_apply_score",
    )
    .args(vec![
        RubyValue::ActiveRecord { class: "Progress".into(), id: progress.id },
        RubyValue::ActiveRecord { class: "Course".into(), id: course.id },
        RubyValue::ActiveRecord { class: "User".into(), id: me },
        options_struct,
    ]);
    let job = RubyJob::ProgressWork {
        progress_id: progress.id,
        method: pm,
    };
    let opts = ruby::progress_job_options(shard_id);
    let enqueued = ruby::enqueue(&mut conn, &job, &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    if let Some(job_id) = enqueued.id() {
        db::set_progress_delayed_job_id(&mut conn, progress.id, &job_id.to_string(), now).await?;
    }
    conn.commit().await?;

    Ok(call.json(progress_json(&progress, &call.origin)?))
}

fn param_list(p: &Param) -> Option<Vec<&Param>> {
    match p {
        Param::List(v) => Some(v.iter().collect()),
        Param::Hash(m) => {
            let mut pairs: Vec<(usize, &Param)> = Vec::with_capacity(m.len());
            for (k, v) in m {
                pairs.push((k.parse::<usize>().ok()?, v));
            }
            pairs.sort_by_key(|(i, _)| *i);
            Some(pairs.into_iter().map(|(_, v)| v).collect())
        }
        _ => None,
    }
}

fn param_present(p: &Param) -> bool {
    match p {
        Param::Null => false,
        Param::Bool(b) => *b,
        Param::Str(s) => !s.trim().is_empty(),
        Param::Num(s) => !s.trim().is_empty(),
        Param::List(v) => !v.is_empty(),
        Param::Hash(m) => !m.is_empty(),
    }
}

fn param_bool(p: Option<&Param>) -> bool {
    match p {
        None | Some(Param::Null) => false,
        Some(Param::Bool(b)) => *b,
        Some(Param::Str(s) | Param::Num(s)) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "t" | "yes" | "on"
        ),
        _ => false,
    }
}

fn param_ruby_to_f64(p: &Param) -> f64 {
    match p {
        Param::Num(s) | Param::Str(s) => {
            let t = s.trim();
            let mut end = 0usize;
            let bytes = t.as_bytes();
            if bytes.first().is_some_and(|&b| b == b'+' || b == b'-') {
                end += 1;
            }
            let mut seen_dot = false;
            let mut seen_exp = false;
            while end < bytes.len() {
                let b = bytes[end];
                if b.is_ascii_digit() {
                    end += 1;
                } else if b == b'.' && !seen_dot && !seen_exp {
                    seen_dot = true;
                    end += 1;
                } else if (b == b'e' || b == b'E') && !seen_exp && end > 0 {
                    seen_exp = true;
                    end += 1;
                    if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
                        end += 1;
                    }
                } else {
                    break;
                }
            }
            t[..end].parse::<f64>().unwrap_or(0.0)
        }
        _ => 0.0,
    }
}

fn param_to_ruby(p: &Param) -> Result<RubyValue, Fallback> {
    Ok(match p {
        Param::Null => RubyValue::Nil,
        Param::Bool(b) => RubyValue::Bool(*b),
        Param::Str(s) => RubyValue::Str(s.clone()),
        Param::Num(s) => {
            if let Ok(i) = s.parse::<i64>() {
                RubyValue::Int(i)
            } else if let Ok(f) = s.parse::<f64>() {
                RubyValue::Float(f)
            } else {
                RubyValue::Str(s.clone())
            }
        }
        Param::List(v) => RubyValue::Array(
            v.iter()
                .map(param_to_ruby)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Param::Hash(m) => {
            let mut entries = Vec::with_capacity(m.len());
            for (k, v) in m {
                entries.push((RubyValue::Str(k.clone()), param_to_ruby(v)?));
            }
            RubyValue::HashWithIndifferentAccess(entries)
        }
    })
}
