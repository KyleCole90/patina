//! Web quiz submission backup & record_answer endpoints for `Quizzes::QuizSubmissionsController`:
//! - `PUT/POST /courses/{course_id}/quizzes/{quiz_id}/submissions/backup` (`backup`)
//! - `POST /courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/record_answer` (`record_answer`)
//!
//! Security: validates `rights.submit`, `validation_token`, `qs.grants_right(:update)`,
//! `cant_go_back` read-question lock, and prevents modifying completed/overdue submissions.

use crate::time_parse::WideTime;
use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::header::SET_COOKIE;
use axum::response::{IntoResponse, Response};
use canvas_core::yaml;
use canvas_db::feature_flags::ContextRef;
use canvas_db::quizzes_store::{self as qdb, QuizOverrideRow, QuizRow, QuizSubmissionRow};
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, unauthorized,
};
use super::common::{
    decode_yaml_json, eval_course_perms, eval_quiz_rights, feature_enabled, fmt_time, json_to_yaml,
    load_course_perm, parse_id, quiz_submission_grants_right,
};
use crate::AppState;
use crate::api::{self, ApiError, Call};
use crate::redirect;

pub async fn backup(
    State(app): State<AppState>,
    Path((course_id, quiz_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let remote_ip = crate::remote_ip::remote_ip(req.headers(), crate::remote_ip::peer(&req));
    let xhr = crate::routes::inbox::is_xhr(&req);
    let headers = req.headers().clone();
    api::serve_json_no_csrf(app, req, move |call| async move {
        let res = backup_or_record_action(call, headers, course_id, quiz_id, None, lang, false, remote_ip).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
    })
    .await
}

pub async fn record_answer_post(
    State(app): State<AppState>,
    Path((course_id, quiz_id, sub_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let remote_ip = crate::remote_ip::remote_ip(req.headers(), crate::remote_ip::peer(&req));
    let xhr = crate::routes::inbox::is_xhr(&req);
    let headers = req.headers().clone();
    api::serve_json_no_csrf(app, req, move |call| async move {
        let res = backup_or_record_action(call, headers, course_id, quiz_id, Some(sub_id), lang, true, remote_ip).await?;
        Ok(crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res))
    })
    .await
}

pub async fn record_answer_get(
    State(app): State<AppState>,
    Path((course_id, quiz_id, _sub_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| {
        record_answer_get_action(call, course_id, quiz_id, lang)
    })
    .await
}

async fn record_answer_get_action(
    call: Call,
    raw_course_id: String,
    raw_quiz_id: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    if qdb::find_course_quiz(pool, course.id, quiz_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let url = match me {
        Some(uid) => format!(
            "{}/courses/{}/quizzes/{}/take?user_id={uid}",
            call.origin, course.id, quiz_id
        ),
        None => format!("{}/courses/{}/quizzes/{}/take", call.origin, course.id, quiz_id),
    };
    Ok(redirect::found(&url).into_response())
}

fn value_truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(s)) => !s.is_empty() && s != "0" && s != "false",
        Some(_) => true,
    }
}

fn deep_merge_map(dst: &mut Map<String, Value>, src: Map<String, Value>) {
    for (k, v) in src {
        match (dst.get_mut(&k), v) {
            (Some(Value::Object(dm)), Value::Object(sm)) => deep_merge_map(dm, sm),
            (_, val) => {
                dst.insert(k, val);
            }
        }
    }
}

fn extract_question_id_prefix(key: &str) -> Option<i64> {
    let rest = key.strip_prefix("question_")?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<i64>().ok()
    }
}

fn effective_lock_at_for_user(
    quiz: &QuizRow,
    q_ovs: &[&QuizOverrideRow],
    ov_students: &HashMap<i64, Vec<i64>>,
    student_secs: &[i64],
    me: i64,
) -> Option<WideTime> {
    let matching: Vec<&QuizOverrideRow> = q_ovs
        .iter()
        .copied()
        .filter(|ov| match ov.set_type.as_str() {
            "ADHOC" => ov_students
                .get(&ov.id)
                .is_some_and(|uids| uids.contains(&me)),
            "CourseSection" => ov.set_id.is_some_and(|sid| student_secs.contains(&sid)),
            _ => false,
        })
        .collect();
    if matching.is_empty() {
        return quiz.lock_at;
    }
    matching
        .iter()
        .filter(|o| o.lock_at_overridden)
        .filter_map(|o| o.lock_at)
        .max()
        .map(Into::into).or(quiz.lock_at)
}

fn time_left_secs(dt: Option<impl Into<WideTime>>, now: NaiveDateTime) -> Value {
    match dt {
        Some(t) => Value::Number(t.into().seconds_since(now.into()).into()),
        None => Value::Null,
    }
}

fn backup_json_response(
    call: &Call,
    ok: bool,
    sub: Option<&QuizSubmissionRow>,
    hard_end_at: Option<WideTime>,
    timer_autosubmit_disabled: bool,
    now: NaiveDateTime,
) -> Response {
    let end_at = sub.and_then(|s| s.end_at);
    let hard_time_left = if end_at.is_none() {
        Value::Null
    } else if timer_autosubmit_disabled {
        time_left_secs(hard_end_at, now)
    } else {
        time_left_secs(end_at, now)
    };
    call.json(json!({
        "backup": ok,
        "end_at": fmt_time(end_at),
        "time_left": time_left_secs(end_at, now),
        "hard_end_at": fmt_time(hard_end_at),
        "hard_time_left": hard_time_left,
    }))
}

#[allow(clippy::too_many_arguments)]
async fn backup_or_record_action(
    call: Call,
    headers: axum::http::HeaderMap,
    raw_course_id: String,
    raw_quiz_id: String,
    _raw_sub_id: Option<String>,
    lang: Option<String>,
    is_record_answer: bool,
    remote_ip: Option<std::net::IpAddr>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;

    let leaving = call
        .params
        .get("leaving")
        .is_some_and(|s| matches!(s, "1" | "true" | "t"));
    // a logged-out taker (a public course) is found by `temporary_user_code`
    let me_opt = call.ctx.login.as_ref().map(|l| l.user.id);
    let me = me_opt.unwrap_or(0);

    let course = match find_course(&call, &raw_course_id).await? {
        Ok(c) => c,
        Err(resp) => return Ok(resp),
    };
    english_context(&call, &course).await?;

    let Some(quiz_id) = parse_id(&raw_quiz_id)? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(quiz) = qdb::find_course_quiz(pool, course.id, quiz_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let mut sess = crate::routes::auth::session_cookie::SessionHash::from_headers(
        &call.ctx.app.cookie_key,
        &headers,
        call.ctx.clock.now().timestamp(),
    );
    let mut sess_dirty = false;
    if leaving {
        super::common::delete_session_access_code(&mut sess, quiz.id);
        sess_dirty = true;
    }
    let attach_sess = |mut resp: Response, sess: &mut crate::routes::auth::session_cookie::SessionHash, dirty: bool| -> Response {
        if dirty {
            let cookie = sess.to_set_cookie(&call.ctx.app.cookie_key, call.ctx.clock.now().timestamp());
            resp.headers_mut().append(SET_COOKIE, cookie);
        }
        resp
    };

    let mut perm = load_course_perm(&call, course.id, &[]).await?;
    let cp = eval_course_perms(&mut perm, &course, me_opt).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, me_opt, true, has_gp, call.ctx.clock.now_naive()).await?;
    if !rights.submit {
        return Ok(attach_sess(unauthorized(&call), &mut sess, sess_dirty));
    }

    let previewing = call.params.get("preview").is_some() && rights.preview;
    let temp_code = super::common::temporary_user_code(&sess);
    let sub = if previewing || me_opt.is_none() {
        match temp_code.as_deref() {
            Some(code) => qdb::find_preview_quiz_submission(pool, quiz.id, code).await?,
            None => None,
        }
    } else {
        qdb::find_quiz_submission_for_user(pool, quiz.id, me, false).await?
    };
    if let Some(ref s) = sub.as_ref().filter(|_| !previewing && me_opt.is_some()) {
        let provided_tok = call.params.get("validation_token");
        if s.validation_token.as_deref() != provided_tok || provided_tok.is_none() {
            if is_record_answer {
                let quiz_url = format!("{}/courses/{}/quizzes/{}", call.origin, course.id, quiz.id);
                return super::submit::redirect_with_flash(
                    &call,
                    sess,
                    &quiz_url,
                    &[(
                        "error",
                        "This quiz submission could not be verified as belonging to you.  Please try again.",
                    )],
                );
            }
            return Ok(attach_sess(unauthorized(&call), &mut sess, sess_dirty));
        }
    }

    let now = call.ctx.clock.now_naive();
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = match me_opt {
        Some(u) => qdb::user_student_section_ids(pool, course.id, u).await?,
        None => Vec::new(),
    };
    let hard_end_at = effective_lock_at_for_user(&quiz, &q_ovs, &ov_students, &student_secs, me);

    let Some(qs) = sub else {
        return Ok(attach_sess(backup_json_response(&call, false, None, hard_end_at, false, now), &mut sess, sess_dirty));
    };

    let timer_autosubmit_disabled = quiz.disable_timer_autosubmission
        && feature_enabled(
            &call,
            ContextRef::Account(course.root_account_id),
            "timer_without_autosubmission",
        )
        .await?;
    // `if !@submission || (@quiz.ip_filter && !@quiz.valid_ip?(quiz_client_ip))`: do nothing
    if quiz.ip_filter.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        let ip = super::common::quiz_client_ip(&call, &headers, remote_ip).await?;
        if super::common::ip_denied(quiz.ip_filter.as_deref(), ip)? {
            return Ok(attach_sess(
                backup_json_response(&call, false, Some(&qs), hard_end_at, timer_autosubmit_disabled, now),
                &mut sess,
                sess_dirty,
            ));
        }
    }
    let can_update = quiz_submission_grants_right(
        pool,
        &course,
        &quiz,
        &qs,
        &rights,
        &cp,
        me_opt,
        now,
        timer_autosubmit_disabled,
        "update",
    )
    .await?;
    let overdue = qs
        .end_at
        .is_some_and(|e| e < (now - chrono::TimeDelta::minutes(5)).into());
    let allowed = previewing
        || (qs.temporary_user_code.is_some() && qs.temporary_user_code == temp_code)
        || can_update;

    if !allowed || qs.is_completed() || (overdue && !previewing) {
        return Ok(attach_sess(
            backup_json_response(
                &call,
                false,
                Some(&qs),
                hard_end_at,
                timer_autosubmit_disabled,
                now,
            ),
            &mut sess,
            sess_dirty,
        ));
    }

    // Build incoming params map (excluding Rails/CSRF meta params)
    let mut existing_map = match decode_yaml_json(qs.submission_data.as_deref())? {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };

    // `params.to_unsafe_h`: body, then query, then path parameters.
    let mut all = call.params.tree_json();
    let action = if is_record_answer { "record_answer" } else { "backup" };
    all.insert("controller".into(), Value::String("quizzes/quiz_submissions".into()));
    all.insert("action".into(), Value::String(action.into()));
    all.insert("course_id".into(), Value::String(raw_course_id.clone()));
    all.insert("quiz_id".into(), Value::String(raw_quiz_id.clone()));
    if let Some(id) = &_raw_sub_id {
        all.insert("id".into(), Value::String(id.clone()));
    }
    all.insert("context_id".into(), Value::String(course.id.to_string()));
    all.insert("context_type".into(), Value::String("Course".into()));
    if is_record_answer {
        if let Some(last_qid) = call.params.get("last_question_id").filter(|s| !s.is_empty()) {
            all.insert(format!("_question_{last_qid}_read"), Value::Bool(true));
        }
    }
    // `sanitize_params`: `cant_go_back` drops answers to questions already read
    let mut incoming = Map::new();
    for (k, v) in all {
        if quiz.cant_go_back {
            if let Some(qid) = extract_question_id_prefix(&k) {
                if value_truthy(existing_map.get(&format!("_question_{qid}_read"))) {
                    continue;
                }
            }
        }
        incoming.insert(k, v);
    }

    let attempt = qs.attempt.unwrap_or(1);
    let same_attempt =
        existing_map.get("attempt").and_then(Value::as_i64) == Some(i64::from(attempt));
    let mut new_params = if same_attempt {
        deep_merge_map(&mut existing_map, incoming.clone());
        existing_map
    } else {
        incoming.clone()
    };
    new_params.insert("attempt".into(), Value::Number(attempt.into()));
    let prev_cnt = new_params
        .get("cnt")
        .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .unwrap_or(0);
    let next_cnt = (prev_cnt + 1) % 5;
    new_params.insert("cnt".into(), Value::Number(next_cnt.into()));
    // Without a merge `new_params` is the same Hash as `params`, so the
    // snapshot sees the `attempt` and `cnt` written into it.
    if !same_attempt {
        incoming = new_params.clone();
    }

    let quiz_data = match qs.quiz_data.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => crate::api::raised::yaml(s)?,
        None => yaml::Value::Array(Vec::new()),
    };
    let event = super::submit::question_answered_event(&quiz_data, &new_params)?;
    if next_cnt == 1 {
        let snap_yaml = yaml::encode(&json_to_yaml(&Value::Object(incoming)));
        let _ = qdb::insert_quiz_submission_snapshot(pool, qs.id, attempt, &snap_yaml, now).await;
    }

    let encoded_yaml = yaml::encode(&json_to_yaml(&Value::Object(new_params)));
    qdb::update_quiz_submission_data(pool, qs.id, qs.user_id, &encoded_yaml).await?;
    if let Some(answers) = event {
        super::submit::insert_answered_event(pool, &qs, attempt, answers, now).await?;
    }

    if is_record_answer {
        let next_path = call
            .params
            .get("next_question_path")
            .filter(|s| s.starts_with('/') && !s.starts_with("//"))
            .map(|s| format!("{}{s}", call.origin))
            .unwrap_or_else(|| format!("{}/courses/{}/quizzes/{}/take", call.origin, course.id, quiz.id));
        Ok(attach_sess(redirect::found(&next_path).into_response(), &mut sess, sess_dirty))
    } else {
        Ok(attach_sess(
            backup_json_response(
                &call,
                true,
                Some(&qs),
                hard_end_at,
                timer_autosubmit_disabled,
                now,
            ),
            &mut sess,
            sess_dirty,
        ))
    }
}
