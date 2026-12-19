//! HTML pages for `Quizzes::QuizzesController`:
//! - `GET /courses/{course_id}/quizzes/{id}` (`quizzes#show`)
//! - `GET /courses/{course_id}/quizzes/{id}/submission_versions` (`quizzes#submission_versions`)

pub use canvas_web_core::routes::quizzes::show_page::*;
use crate::time_parse::WideTime;
use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::fmt::Write as _;
use std::hash::{BuildHasher, Hasher};

use axum::extract::{Path, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::{self, Value as YamlValue};
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store as penv;
use canvas_db::quizzes_store::{self as qdb, QuizOverrideRow, QuizRow, QuizSubmissionRow};
use canvas_flags::{Env as FlagEnv, Target};
use canvas_serializers::locked_for::{LockInfo, lock_explanation};
use chrono::{NaiveDateTime, Timelike};
use serde_json::{Map, Value, json};

use super::not_found::{Before, course_not_found, find_active_course, quiz_not_found, quiz_unauthorized};
use super::common::{
    BaseDates, CoursePerms, QuizJsonOpts, ResolvedDate, eval_quiz_rights, fmt_time,
    quiz_visible_to_user, resolve_dates_visible_to, serialize_quiz_json_parts,
};
use crate::AppState;
use crate::api::Fallback;
use crate::routes::auth::{login_redirect, session_cookie::{SessionHash, SessionVal}};
use crate::page::env_helpers::{
    ConditionalReleaseOpts, account_inherited_bool, course_date_range_json, course_inherited_bool,
    insert_conditional_release_js_env, section_list_json,
};
use crate::page::rce::{
    RceContext, RceInputs, ToolContext, external_tools_display_hashes, insert_rce_js_env,
};
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};

const SHOW_RIGHTS: &[&'static str] = &[
    "read",
    "read_as_admin",
    "manage",
    "manage_course_content_edit",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage_grades",
    "view_all_grades",
    "participate_as_student",
    "view_quiz_answer_audits",
    "read_sis",
    "manage_sis",
    "read_question_banks",
    "direct_share",
    "manage_files_add",
    "manage_files_edit",
    "manage_tags_add",
    "manage_tags_manage",
    "manage_tags_delete",
    "use_student_view",
    "send_messages",
    "manage_rubrics",
    "manage_outcomes",
];

// ============================================================================
// Shared HTML & formatting helpers
// ============================================================================

/// `image_tag(name)`'s src: the fingerprinted `/dist/images/...` path.
pub fn image_url(scheme: &str, name: &str) -> String {
    let logical = format!("images/{name}");
    crate::page::assets::get()
        .ok()
        .and_then(|a| a.url_for_tag(scheme, &logical))
        .unwrap_or_else(|| format!("/{logical}"))
}

/// `prefetch_assignment_external_tools`: the `assignment_view` launch definitions XHR.
pub fn prefetch_assignment_external_tools(cid: i64) -> String {
    let url = json!(format!("/api/v1/courses/{cid}/lti_apps/launch_definitions?placements%5B%5D=assignment_view"));
    format!(
        "<div id=\"assignment_external_tools\"><script>\n//<![CDATA[\n\
         (window.prefetched_xhrs = (window.prefetched_xhrs || {{}}))[{url}] = fetch({url}, {{\"credentials\":\"same-origin\",\"headers\":{{\"Accept\":\"application/json+canvas-string-ids, application/json\",\"X-Requested-With\":\"XMLHttpRequest\"}}}})\n\
         //]]>\n</script></div>\n"
    )
}

pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// `AssignmentOverrideApplicator.collapsed_overrides` for an admin, whose
/// overrides are every visible one and never include the quiz itself.
fn admin_overridden_dates(
    quiz: &QuizRow,
    ovs: &[&QuizOverrideRow],
    now: NaiveDateTime,
) -> (Option<WideTime>, Option<WideTime>, Option<WideTime>) {
    // `select_override`: adhoc first, then any nil value, then min/max.
    fn pick<'a>(
        cands: Vec<&'a QuizOverrideRow>,
        get: fn(&QuizOverrideRow) -> Option<WideTime>,
        max: bool,
        adhoc_first: bool,
    ) -> Option<&'a QuizOverrideRow> {
        if adhoc_first && let Some(o) = cands.iter().find(|o| o.set_type == "ADHOC") {
            return Some(o);
        }
        if let Some(o) = cands.iter().find(|o| get(o).is_none()) {
            return Some(o);
        }
        // `max_by`/`min_by` keep the first of equal values
        let mut best: Option<&QuizOverrideRow> = None;
        for o in cands {
            let better = best.is_none_or(|b| if max { get(o) > get(b) } else { get(o) < get(b) });
            if better {
                best = Some(o);
            }
        }
        best
    }
    fn chosen(o: Option<&QuizOverrideRow>) -> Option<&QuizOverrideRow> {
        o.filter(|o| !o.unassign_item)
    }
    // `override_for_due_at`: module overrides alone all count
    let only_module = ovs.iter().all(|o| o.context_module_id.is_some());
    let due = chosen(pick(
        ovs.iter().copied().filter(|o| only_module || o.due_at_overridden).collect(),
        |o| o.due_at,
        true,
        true,
    ))
        .map_or(quiz.due_at, |o| o.due_at);
    let unlock = chosen(pick(
        ovs.iter()
            .copied()
            .filter(|o| o.unlock_at_overridden)
            .filter(|o| o.set_type == "ADHOC" || !(o.lock_at_overridden && o.lock_at.is_some_and(|l| l <= now.into())))
            .collect(),
        |o| o.unlock_at,
        false,
        true,
    ))
    .map_or(quiz.unlock_at, |o| o.unlock_at);
    let lock = chosen(pick(ovs.iter().copied().filter(|o| o.lock_at_overridden).collect(), |o| o.lock_at, true, false))
        .map_or(quiz.lock_at, |o| o.lock_at);
    (due, unlock, lock)
}

pub fn masked_csrf_token(req: &Req) -> String {
    let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
    for chunk in pad.chunks_mut(8) {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(0x9e37_79b9_7f4a_7c15);
        let bytes = h.finish().to_ne_bytes();
        chunk.copy_from_slice(&bytes[..chunk.len()]);
    }
    canvas_core::csrf::mask(&req.ctx.csrf.token, pad)
}

pub fn render_score(score: Option<f64>) -> String {
    match score {
        None => "_".to_string(),
        Some(v) => {
            let rounded = (v * 100.0).round() / 100.0;
            if (rounded - rounded.round()).abs() < 1e-9 {
                format!("{}", rounded.round() as i64)
            } else {
                let s = format!("{rounded:.2}");
                s.trim_end_matches('0').trim_end_matches('.').to_string()
            }
        }
    }
}

pub fn quiz_display_title(quiz: &QuizRow, asg_title: Option<&str>) -> String {
    if let Some(t) = asg_title {
        return t.to_string();
    }
    match quiz.title.as_deref() {
        None | Some("undefined") => "Unnamed Quiz".to_string(),
        Some(t) => t.to_string(),
    }
}

#[allow(dead_code)]
pub fn quiz_readable_type(quiz: &QuizRow) -> &'static str {
    if quiz.is_survey() {
        "Survey"
    } else {
        "Quiz"
    }
}

pub fn render_quiz_type(qt: Option<&str>) -> &'static str {
    match qt {
        Some("practice_quiz") => "Practice Quiz",
        Some("assignment") => "Graded Quiz",
        Some("graded_survey") => "Graded Survey",
        Some("survey") => "Ungraded Survey",
        _ => "",
    }
}

pub fn render_score_to_keep(sp: Option<&str>) -> &'static str {
    match sp {
        Some("keep_highest") => "Highest",
        Some("keep_latest") => "Latest",
        Some("keep_average") => "Average",
        _ => "",
    }
}

pub fn render_show_responses(hr: Option<&str>) -> &'static str {
    match hr {
        Some("always") => "No",
        Some("until_after_last_attempt") => "After Last Attempt",
        None | Some("") => "Always",
        _ => "",
    }
}

fn is_fancy_midnight(dt: NaiveDateTime) -> bool {
    let dt = crate::page::dates::local(dt);
    dt.hour() == 23 && dt.minute() == 59
}

pub fn duration_in_minutes(seconds: i64) -> String {
    let mins = if seconds < 60 {
        0
    } else {
        ((seconds as f64) / 60.0).round() as i64
    };
    match mins {
        0 => "less than 1 minute".to_string(),
        1 => "1 minute".to_string(),
        n => format!("{n} minutes"),
    }
}

fn readable_duration(total_seconds: i64) -> String {
    let secs = total_seconds.max(0);
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    if hours >= 1 && minutes == 0 {
        if hours == 1 {
            "1 hour".to_string()
        } else {
            format!("{hours} hours")
        }
    } else if hours > 1 {
        if minutes == 1 {
            format!("{hours} hours and 1 minute")
        } else {
            format!("{hours} hours and {minutes} minutes")
        }
    } else if hours == 1 {
        if minutes == 1 {
            "1 hour and 1 minute".to_string()
        } else {
            format!("1 hour and {minutes} minutes")
        }
    } else if minutes >= 1 {
        if minutes == 1 {
            "1 minute".to_string()
        } else {
            format!("{minutes} minutes")
        }
    } else {
        "less than a minute".to_string()
    }
}

fn render_show_correct_answers(quiz: &QuizRow, now: NaiveDateTime) -> String {
    if !quiz.show_correct_answers {
        return "No".to_string();
    }
    match (quiz.show_correct_answers_at, quiz.hide_correct_answers_at) {
        (Some(show_at), Some(hide_at)) => format!(
            "From {} to {}",
            format_quiz_date(show_at, now, datetime_string_local),
            format_quiz_date(hide_at, now, datetime_string_local)
        ),
        (Some(show_at), None) => format!("After {}", format_quiz_date(show_at, now, datetime_string_local)),
        (None, Some(hide_at)) => format!("Until {}", format_quiz_date(hide_at, now, datetime_string_local)),
        (None, None) => {
            if quiz.show_correct_answers_last_attempt {
                "After Last Attempt".to_string()
            } else {
                "Immediately".to_string()
            }
        }
    }
}

fn time_limit_label(minutes: i32) -> String {
    if minutes == 1 {
        "1 Minute".to_string()
    } else {
        format!("{minutes} Minutes")
    }
}

pub(super) fn is_utc_tz(tz: Option<&str>) -> bool {
    match tz {
        None | Some("") | Some("UTC") | Some("Etc/UTC") | Some("GMT") => true,
        _ => false,
    }
}

/// Build `CoursePerms` from `CourseShell`.
pub async fn course_perms_from_shell(
    pool: &canvas_db::PgPool,
    ctx: &CourseShell,
    course_id: i64,
    course_is_public: bool,
    me: i64,
) -> Result<CoursePerms, Fallback> {
    let read_as_admin = ctx.can("read_as_admin");
    let participate = ctx.can("participate_as_student");
    let mut cp = CoursePerms {
        read: ctx.can("read"),
        read_as_admin,
        manage_assignments_add: ctx.can("manage_assignments_add"),
        manage_assignments_edit: ctx.can("manage_assignments_edit"),
        manage_assignments_delete: ctx.can("manage_assignments_delete"),
        manage_grades: ctx.can("manage_grades"),
        view_all_grades: ctx.can("view_all_grades"),
        participate_as_student: participate,
        view_quiz_answer_audits: ctx.can("view_quiz_answer_audits"),
        read_sis: ctx.can("read_sis"),
        manage_sis: ctx.can("manage_sis"),
        account_membership_allows: false,
        course_is_public,
        user_is_student: participate && !read_as_admin,
        user_has_been_student: participate,
        user_has_been_admin: read_as_admin,
        user_is_observer: qdb::is_course_observer(pool, course_id, me).await?,
        has_limited_section_visibility: false,
        visible_section_ids: Vec::new(),
        ..CoursePerms::default()
    };
    super::common::load_observer_context(pool, course_id, Some(me), &mut cp).await?;
    Ok(cp)
}

/// Check if a quiz submission is overdue / needs grading (`QuizSubmission#needs_grading?`).
pub(super) fn submission_needs_grading(
    sub: &QuizSubmissionRow,
    quiz: &QuizRow,
    now: NaiveDateTime,
    timer_autosubmit_disabled: bool,
    strict: bool,
) -> bool {
    if sub.is_completed() {
        // `graded?` is `submission_data.is_a?(Array)`
        let is_graded = sub
            .submission_data
            .as_deref()
            .is_some_and(|s| s.trim_start().starts_with("---\n-") || s.trim_start().starts_with("--- []"));
        if !is_graded {
            return true;
        }
    }
    if sub.is_untaken() {
        if let Some(end_at) = sub.end_at {
            if strict {
                let threshold = now - chrono::TimeDelta::minutes(1);
                if end_at < threshold.into() && !timer_autosubmit_disabled {
                    return true;
                }
            }
            if end_at < now.into() && !timer_autosubmit_disabled {
                return true;
            }
        }
        if quiz.time_limit.is_some() && sub.end_at.is_none() {
            return true;
        }
    }
    false
}

/// Evaluate `Quizzes::Quiz#locked_for?` (date lock + quiz.locked? + course conclusion; falls back for module locks).
fn eval_quiz_lock(
    quiz: &QuizRow,
    eff_unlock_at: Option<WideTime>,
    eff_lock_at: Option<WideTime>,
    sub: Option<&QuizSubmissionRow>,
    can_update: bool,
    in_paced: bool,
    now: NaiveDateTime,
) -> Option<LockInfo> {
    if can_update {
        return None;
    }
    if sub.and_then(|s| s.manually_unlocked) == Some(true) {
        return None;
    }
    if !in_paced {
        if let Some(u) = eff_unlock_at {
            if u > now.into() {
                return Some(LockInfo {
                    asset_string: format!("quizzes:quiz_{}", quiz.id),
                    unlock_at: Some(u),
                    lock_at: None,
                    can_view: Some(true),
                    context_module: None,
                    manually_locked: None,
                    missing_permission: None,
                });
            }
        }
        if let Some(l) = eff_lock_at {
            if l <= now.into() {
                return Some(LockInfo {
                    asset_string: format!("quizzes:quiz_{}", quiz.id),
                    unlock_at: eff_unlock_at,
                    lock_at: Some(l),
                    can_view: Some(true),
                    context_module: None,
                    manually_locked: None,
                    missing_permission: None,
                });
            }
        }
    }
    None
}

// ============================================================================
// GET /courses/{course_id}/quizzes/{id} (`Quizzes::QuizzesController#show`)
// ============================================================================

pub async fn quizzes_show(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| {
        quizzes_show_inner(req, headers, course, id, ShowMode::Show)
    })
    .await
}

/// `QuizzesController#get_submission`. A guest or an authorized preview
/// uses only the submission keyed by this browser's temporary user code.
pub(super) async fn get_submission(
    req: &Req,
    quiz_id: i64,
    viewer: Option<i64>,
    preview: bool,
    session: &mut SessionHash,
) -> Result<Option<QuizSubmissionRow>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    if let Some(uid) = viewer.filter(|_| !preview) {
        return Ok(qdb::find_quiz_submission_for_user(pool, quiz_id, uid, false).await?);
    }
    let (code, generated) = super::common::ensure_temporary_user_code(session);
    if generated {
        return Ok(None);
    }
    Ok(qdb::find_preview_quiz_submission(pool, quiz_id, &code).await?)
}

/// Keep the quiz session changes and consume the flash on a rendered page.
/// The cookie store suppresses a write when the entries haven't changed.
pub(super) fn commit_session(req: &Req, mut session: SessionHash, mut res: Response) -> Response {
    if res.status().is_redirection() {
        session.flash_keep();
    } else {
        session.delete("flash");
    }
    res.headers_mut().append(header::SET_COOKIE,
        session.to_set_cookie(&req.ctx.app.cookie_key, req.ctx.clock.now().timestamp()));
    res.extensions_mut().insert(page::FlashSwept);
    res
}

/// What `quizzes#show` renders: the quiz page, or (`take` with a missing or
/// wrong access code) `access_code.html.erb` after the same controller work.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ShowMode {
    Show,
    /// take_quiz returned before render because the submission was inactive.
    Implicit,
    AccessCode,
    /// `render :invalid_ip` from the take POST
    InvalidIp,
    /// `start_quiz!` raised after the js_env was set: note it for the 500 page.
    Raised,
}

pub(super) async fn quizzes_show_inner(
    req: Req,
    headers: axum::http::HeaderMap,
    raw_course: String,
    raw_quiz: String,
    mode: ShowMode,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    let raw_quiz = crate::api::format::split(&raw_quiz)?.0.to_string();
    let Some(course_id) = find_active_course(&req, &raw_course, "quizzes#show non-numeric course_id").await? else {
        return Box::pin(course_not_found(&req, &headers, Before::Plain)).await;
    };
    let quiz_id = crate::api::find::find_id(&raw_quiz)?;

    let shell = if req.ctx.login.is_some() {
        Shell::load(&req).await?
    } else {
        Shell::load_anonymous(&req).await?
    };
    let ctx = CourseShell::load_any_root(&req, &shell, course_id, SHOW_RIGHTS).await?;

    let pool = req.ctx.app.db.default_pool();
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;

    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let course_target = Target::existing(&fenv, ContextRef::Course(course_id))
        .await?;
    let root_target = Target::existing(&fenv, ContextRef::Account(course_env.root_account_id))
        .await?;

    if super::ams_page::enabled(&req, course_id, course_env.root_account_id).await? {
        return super::ams_page::render(&req, course_id, true).await;
    }

    let quiz = match quiz_id {
        Some(id) => qdb::find_course_quiz(pool, course_id, id).await?,
        None => None,
    };
    let Some(quiz) = quiz else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::Show)).await;
    };
    let quiz_id = quiz.id;
    if quiz.is_deleted() {
        let loc = format!("{}/courses/{course_id}/quizzes", shell.base_url);
        let res = redirect_with_flash_error(&req, &headers, &loc, "That quiz has been deleted")?;
        return Ok(crate::routes::auth::login_redirect::cache_buster(page::error_pages::is_xhr(&headers), res));
    }

    let course_row = canvas_db::serializer_rows::courses(pool, &[course_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback::NOT_FOUND)?;

    let me = shell.user.id;
    let viewer = (!shell.anonymous).then_some(me);
    let course_is_public = course_env.is_public.unwrap_or(false);
    let mut cp = if let Some(uid) = viewer {
        course_perms_from_shell(pool, &ctx, course_id, course_is_public, uid).await?
    } else {
        CoursePerms { read: ctx.can("read"), course_is_public, ..CoursePerms::default() }
    };

    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = match viewer {
        Some(uid) => qdb::user_student_section_ids(pool, course_id, uid).await?,
        None => Vec::new(),
    };
    let has_gp = qdb::course_has_grading_periods(pool, course_id).await?;

    let visible = quiz_visible_to_user(pool, &quiz, &cp, viewer, &q_ovs, &ov_students, &student_secs).await?;
    let rights = eval_quiz_rights(pool, &course_row, &quiz, &cp, viewer, visible, has_gp, req.ctx.clock.now_naive()).await?;

    // Authorization check BEFORE any fast path or data exposure.
    if !rights.read {
        crate::page::html_denial(&req)?;
        if shell.anonymous {
            let cookie = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
            return login_redirect::unauthorized_to_login(&req, cookie).map(login_redirect::no_cache);
        }
        // `rce_js_env` and `set_download_submission_dialog_title` ran first
        let mut env = Box::pin(super::not_found::course_rce_env(&req, &shell, &ctx)).await?;
        env.insert("SUBMISSION_DOWNLOAD_DIALOG_TITLE".into(), json!("Download All Quiz File Upload Submissions"));
        let public = course_is_public.then(|| course_env.name.clone().unwrap_or_default());
        return quiz_unauthorized(&req, &shell, ctx, &headers, public, env).await;
    }
    let mut session = SessionHash::from_ctx(&req.ctx);
    if shell.anonymous && req.params.boolean("force_user") {
        session.set_str("return_to", &format!("/courses/{course_id}/quizzes/{quiz_id}"));
        let res = crate::redirect::found(&format!("{}/login", shell.base_url));
        return Ok(commit_session(&req, session, login_redirect::no_cache(res)));
    }
    // `flash[:notice]`: the layout shows it here and consumes it
    let not_counting_notice = viewer.is_some() && !visible && qdb::find_quiz_submission_for_user(pool, quiz.id, me, false).await?.is_some();
    if viewer.is_some() && !visible && !not_counting_notice {
        // `flash[:error]` and redirect to the course's quizzes
        return redirect_with_flash_error(
            &req,
            &headers,
            &format!("{}/courses/{course_id}/quizzes", shell.base_url),
            "You do not have access to the requested quiz.",
        );
    }

    // Master courses, enhanced rubrics, lockdown browser, horizon courses -> fallback
    let master_course_data =
        super::common::quiz_master_course_data(pool, course_id, &quiz, ctx.can("read_as_admin")).await?;
    // Restricted child content hides the edit and delete links (`is_locked`, `editing_restricted?`).
    let master_locked = master_course_data.as_ref().is_some_and(|m| {
        m.get("is_master_course_child_content") == Some(&json!(true))
            && m.get("restricted_by_master_course") == Some(&json!(true))
    });
    // `Rubric.enhanced_rubrics_assignments_enabled?(@context)`
    let site_admin_target = Target::existing(&fenv, ContextRef::Account(shell.site_admin)).await?;
    let enhanced_rubrics = fenv.feature_enabled(&site_admin_target, "enhanced_rubrics_assignments").await?
        && fenv.feature_enabled(&course_target, "enhanced_rubrics").await?;

    let now = req.ctx.clock.now_naive();
    let in_module_set = qdb::quiz_ids_in_modules(pool, course_id, &[quiz.id]).await?;
    let in_module = in_module_set.contains(&quiz.id);

    // Students viewing a quiz in a module run `context_module_action(:read)`;
    // modules that could lock the quiz go to Rails.
    let (module_tags, module_lock) = if viewer.is_some() && in_module && !rights.update {
        let (tags, lock) = super::module_action::load_with_lock(
            &req.ctx,
            course_id,
            quiz.id,
            quiz.assignment_id,
            me,
            now,
            true,
        )
        .await?;
        (Some(tags), lock)
    } else {
        (None, None)
    };
    // `context_module_overrides` join the dates table (`dates_hash_visible_to`).
    let module_ovs = if in_module {
        qdb::quiz_module_overrides(pool, course_id, quiz.id).await?
    } else {
        Vec::new()
    };
    if all_ovs.iter().chain(&module_ovs).any(|o| o.set_type == "Group") {
        super::common::load_date_groups(pool, course_row.account_id, viewer, &mut cp).await?;
    }
    if all_ovs.iter().chain(&module_ovs).any(|o| o.set_type == "ADHOC")
        && let Some(sections) = super::stats_reports_api::caller_limited_sections(pool, course_id, &cp, viewer).await?
    {
        cp.has_limited_section_visibility = true;
        cp.visible_section_ids = sections;
    }

    let timer_autosubmit_flag = fenv
        .feature_enabled(&root_target, "timer_without_autosubmission")
        .await?;
    let timer_autosubmit_disabled = quiz.disable_timer_autosubmission && timer_autosubmit_flag;

    let persist_headless = req.params.boolean("persist_headless");
    if persist_headless {
        session.set("headless_quiz", SessionVal::Bool(true));
    }
    let clear_quiz = session.get_i64("quiz_id") == Some(quiz_id) && !page::error_pages::is_xhr(&headers);
    if clear_quiz {
        session.delete("quiz_id");
    }
    let preview = req.params.get("preview").is_some();
    let use_code = preview && rights.preview;
    let mut submission = get_submission(&req, quiz_id, viewer, use_code, &mut session).await?;
    if let Some(ref sub) = submission {
        if super::common::submission_needs_grading_full(
            pool,
            course_id,
            &quiz,
            sub,
            now,
            timer_autosubmit_disabled,
            false,
            false,
        )
        .await?
        {
            let qsid = sub.id;
            let to_grade = submission.take().unwrap();
            // The show before-actions have populated the layout when
            // SubmissionGrader raises for previously graded answers.
            if matches!(super::common::decode_yaml_json(to_grade.submission_data.as_deref())?, Some(Value::Array(_))) {
                let mut env = Box::pin(super::not_found::course_rce_env(&req, &shell, &ctx)).await?;
                env.insert("SUBMISSION_DOWNLOAD_DIALOG_TITLE".into(), json!("Download All Quiz File Upload Submissions"));
                crate::after_write::note_page(Page { env, active_tab: Some("quizzes".into()), ..Page::default() });
            }
            // write-safety: grades; Rails' rerun finds it graded
            super::submit::grade_outstanding(&req.ctx, &req.base_url(), &course_row, &quiz, to_grade, now).await?;
            submission = qdb::find_quiz_submission(pool, Some(quiz.id), qsid, false).await?;
        }
    }

    // The description as the page shows it (`user_content(@quiz.description,
    // location:)`) and as `quiz_json` serializes it, before any write.
    let ureq = crate::user_content::Req {
        ctx: &req.ctx,
        origin: &shell.base_url,
        no_verifiers: req.params.get("no_verifiers").is_some(),
    };
    let description_html = match quiz.description.as_deref().filter(|d| !d.is_empty()) {
        Some(d) => {
            let location = match &submission {
                Some(sub) => format!("quiz_submission_{}", sub.id),
                None => format!("quiz_{}", quiz.id),
            };
            let c = crate::user_content::Content {
                ctx_type: "Course",
                ctx_id: course_id,
                media_ctx: None,
                location: Some(&location),
                viewer,
                is_public: cp.course_is_public,
            };
            Some(crate::user_content::rewrite_html(&ureq, d, &c).await?)
        }
        None => None,
    };
    let api_description = super::common::api_description(&ureq, &quiz, course_id, viewer, cp.course_is_public).await?;

    ctx.configure_dates(&shell)?;

    // Check file upload download partial for graders/reviewers.
    let has_file_upload_download =
        rights.review_grades && qdb::quiz_has_file_upload_question(pool, quiz.id).await?;

    // Resolve overridden dates for student & override list table for teacher.
    let active_sections_count = qdb::course_active_section_count(pool, course_id).await?;
    // `differentiated_assignments_applies?` is `!visible_to_everyone`, which a
    // module whose overrides cover the quiz turns off
    let visible_to_everyone = if module_ovs.is_empty() {
        !quiz.only_visible_to_overrides
    } else {
        let mids =
            canvas_db::assignments_store::context_module_ids_for_content(pool, "Quizzes::Quiz", quiz.id).await?;
        let without_ovs = mids.iter().any(|m| !module_ovs.iter().any(|o| o.context_module_id == Some(*m)));
        q_ovs.iter().any(|o| o.set_type == "Course")
            || (!quiz.only_visible_to_overrides && (mids.is_empty() || without_ovs))
    };
    let base_dates = BaseDates {
        due_at: quiz.due_at,
        unlock_at: quiz.unlock_at,
        lock_at: quiz.lock_at,
        only_visible_to_overrides: !visible_to_everyone,
    };
    // with module overrides, ADHOC sets count the enrollments the viewer sees
    // (`overrides_for_assignment_and_user` for an admin: `all_assignment_overrides`,
    // the sets first and then the ADHOC ones with a visible student)
    let (date_ovs, date_students) = if module_ovs.is_empty() && !cp.has_limited_section_visibility {
        (q_ovs.clone(), ov_students.clone())
    } else {
        let mut all: Vec<&QuizOverrideRow> = q_ovs.iter().copied().chain(module_ovs.iter()).collect();
        all.sort_by_key(|o| o.id);
        let ids: Vec<i64> = all.iter().filter(|o| o.set_type == "ADHOC").map(|o| o.id).collect();
        let mut studs = qdb::override_current_student_ids(pool, course_id, &ids).await?;
        if cp.has_limited_section_visibility {
            let users = studs.values().flatten().copied().collect::<Vec<_>>();
            let sections = qdb::user_student_section_ids_multi(pool, course_id, &users).await?;
            studs.retain(|_, users| {
                users.retain(|id| sections.get(id).is_some_and(|s|
                    s.iter().any(|sid| cp.visible_section_ids.contains(sid))));
                !users.is_empty()
            });
        }
        let (mut sets, adhoc): (Vec<&QuizOverrideRow>, Vec<&QuizOverrideRow>) =
            all.into_iter().partition(|o| o.set_type != "ADHOC");
        sets.extend(adhoc.into_iter().filter(|o| studs.contains_key(&o.id)));
        (sets, studs)
    };
    let module_dates = (!module_ovs.is_empty() || cp.has_limited_section_visibility).then(|| {
        let mut all: Vec<QuizOverrideRow> = all_ovs.iter().chain(module_ovs.iter()).cloned().collect();
        all.sort_by_key(|o| o.id);
        std::sync::Arc::new(super::common::ModuleDates {
            visible: date_ovs.iter().map(|o| (*o).clone()).collect(),
            all,
            students: date_students.clone(),
            visible_to_everyone,
        })
    });
    let visible_dates = resolve_dates_visible_to(
        &base_dates,
        &date_ovs,
        &date_students,
        &cp,
        viewer,
        &student_secs,
        active_sections_count,
        false,
    )?;

    // Effective quiz dates for current user (for student view / lock calculation).
    let (eff_due_at, eff_unlock_at, eff_lock_at, multiple_due_dates_for_student) =
        if !rights.update && !rights.manage {
            let distinct_dues: std::collections::HashSet<Option<WideTime>> =
                visible_dates.iter().map(|d| d.due_at).collect();
            let multi = distinct_dues.len() > 1;
            let eff_due = visible_dates.iter().filter_map(|d| d.due_at).max();
            let eff_unlock = if visible_dates.iter().any(|d| d.unlock_at.is_none()) {
                None
            } else {
                visible_dates.iter().filter_map(|d| d.unlock_at).min()
            };
            let eff_lock = if visible_dates.iter().any(|d| d.lock_at.is_none()) {
                None
            } else {
                visible_dates.iter().filter_map(|d| d.lock_at).max()
            };
            (eff_due, eff_unlock, eff_lock, multi)
        } else {
            (quiz.due_at, quiz.unlock_at, quiz.lock_at, false)
        };

    // Course conclusion check (`Course#soft_concluded?`).
    let course_soft_concluded = course_row.workflow_state == "completed"
        || if course_env.conclude_at.is_some()
            && course_env.restrict_enrollments_to_course_dates.unwrap_or(false)
        {
            course_env.conclude_at.is_some_and(|c| c < now)
        } else {
            course_env.term_end_at.is_some_and(|c| c < now)
        };

    let in_paced = qdb::course_enable_paces(pool, course_id).await?;
    let lock_info = eval_quiz_lock(
        &quiz,
        eff_unlock_at,
        eff_lock_at,
        submission.as_ref(),
        rights.update || rights.preview,
        in_paced,
        now,
    )
    .or_else(|| {
        module_lock
            .clone()
            .filter(|_| !rights.update && submission.as_ref().and_then(|s| s.manually_unlocked) != Some(true))
    });
    let locked = lock_info.is_some() && !rights.preview;

    // `can_take_quiz?` (`QuizEligibility#potentially_eligible?`)
    let can_take = if submission
        .as_ref()
        .is_some_and(|s| s.is_completed() && super::history_page::attempts_left(&quiz, s) == 0)
    {
        false
    } else if rights.manage {
        true
    } else if !rights.submit || locked {
        false
    } else if shell.anonymous {
        // QuizEligibility uses User.new, exempt from inactive_enrollment?.
        course_is_public
    } else {
        let user_ws = qdb::user_workflow_state(pool, me).await?;
        let user_active = user_ws.as_deref().is_some_and(|s| !s.is_empty() && s != "deleted");
        if !user_active && !course_is_public {
            false
        } else if !cp.read_as_admin && qdb::user_all_enrollments_inactive(pool, course_id, me).await? {
            false
        } else {
            true
        }
    };

    let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;
    let asg_meta = quiz.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
    let asg_title = asg_meta.and_then(|m| m.title.as_deref());
    let display_title = quiz_display_title(&quiz, asg_title);

    let asg_group_id = asg_meta
        .and_then(|m| m.assignment_group_id)
        .or(quiz.assignment_group_id);
    let asg_group_name = if quiz.is_graded() {
        if let Some(gid) = asg_group_id {
            qdb::assignment_group_name(pool, gid).await?
        } else {
            None
        }
    } else {
        None
    };

    let subs_quiz_ids = qdb::quiz_ids_with_student_submissions(pool, &[quiz.id]).await?;
    let subs_asg_ids = qdb::assignment_ids_with_submissions(pool, &aids).await?;
    let can_unpublish = !subs_quiz_ids.contains(&quiz.id)
        && quiz
            .assignment_id
            .is_none_or(|aid| !subs_asg_ids.contains(&aid));
    let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let is_horizon = qdb::course_is_horizon(pool, course_id).await?;

    let (submitted_student_count, any_submissions_pending_review) =
        if rights.grade || rights.read_statistics {
            let sec_limits = qdb::user_admin_section_limits(pool, course_id, me).await?;
            let restricted_secs: Option<Vec<i64>> =
                if !sec_limits.is_empty() && sec_limits.iter().all(|(lim, _)| *lim) {
                    Some(sec_limits.into_iter().filter_map(|(_, sid)| sid).collect())
                } else {
                    None
                };
            let (n, pending) = qdb::quiz_submission_counts(pool, course_id, quiz.id, restricted_secs.as_deref()).await?;
            (Some(n), pending)
        } else {
            // `submission_counts` didn't run: `@submitted_student_count` is nil
            (None, false)
        };

    let excused = if let Some(aid) = quiz.assignment_id {
        if cp.participate_as_student {
            qdb::submission_excused_for_student(pool, aid, me).await?
        } else {
            false
        }
    } else {
        false
    };

    let account_chain = penv::account_chain_settings(pool, course_env.account_id).await?;
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();

    let large_roster_default =
        account_inherited_bool(&account_chain, "large_course_rosters", false);
    let large_roster = course_inherited_bool(
        course_env.settings.as_deref(),
        &account_chain,
        "large_roster",
        large_roster_default,
    );
    let can_view_speed_grader =
        !large_roster && (ctx.can("manage_grades") || ctx.can("view_all_grades"));

    let new_sis_integrations = fenv
        .feature_enabled(
            &Target::existing(&fenv, ContextRef::Account(course_env.account_id))
                .await?,
            "new_sis_integrations",
        )
        .await?;
    let sis_syncing = account_inherited_bool(&account_chain, "sis_syncing", false);
    let sis_due_date_flag =
        account_inherited_bool(&account_chain, "sis_require_assignment_due_date", false);
    let due_date_required = sis_syncing && sis_due_date_flag && new_sis_integrations;

    let assign_to_tags =
        account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false);
    let can_manage_tags = ctx.can("manage_tags_add")
        || ctx.can("manage_tags_manage")
        || ctx.can("manage_tags_delete");

    let lockdown_browser_flag = fenv
        .feature_enabled(&course_target, "lockdown_browser")
        .await?;

    let tool_ctx = ToolContext::Course(course_id);
    let can_right = |r: &str| ctx.try_can(r);
    let quiz_menu_tools = external_tools_display_hashes(
        pool,
        &shell.base_url,
        "quiz_menu",
        tool_ctx,
        &account_ids,
        &[],
        can_right,
    )
    .await?;

    // Build `ENV`
    let mut env = Map::new();

    // `before_action :rce_js_env`
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &shell.host,
            has_user: viewer.is_some(),
            context: RceContext::Course {
                account_id: course_env.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: cp.read_as_admin,
                files_tab_enabled: ctx.tab_enabled(page::nav::TAB_FILES),
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;

    // `before_action :set_download_submission_dialog_title`
    env.insert(
        "SUBMISSION_DOWNLOAD_DIALOG_TITLE".into(),
        json!("Download All Quiz File Upload Submissions"),
    );

    let mut attachments_map = Map::new();
    let mut sub_is_posted = true;
    if let Some(ref sub) = submission {
        let upload_url = format!("/api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/self/files");
        env.insert("UPLOAD_URL".into(), json!(upload_url));

        let is_posted = if !quiz.is_graded() {
            true
        } else if let Some(sid) = sub.submission_id {
            qdb::submission_is_posted(pool, sid).await?
        } else {
            false
        };
        sub_is_posted = is_posted;
        if is_posted {
            env.insert(
                "SUBMISSION_VERSIONS_URL".into(),
                json!(format!(
                    "{}/courses/{course_id}/quizzes/{quiz_id}/submission_versions",
                    shell.base_url
                )),
            );
        }
        if !sub.is_preview() {
            env.insert(
                "QUIZ_SUBMISSION_EVENTS_URL".into(),
                json!(format!(
                    "{}/api/v1/courses/{course_id}/quizzes/{quiz_id}/submissions/{}/events",
                    shell.base_url, sub.id
                )),
            );
        }
        for (aid, name) in qdb::quiz_submission_attachments(pool, sub.id).await? {
            attachments_map.insert(aid.to_string(), json!({ "id": aid, "display_name": name }));
        }
    }

    let quiz_json_val = serialize_quiz_json_parts(
        &req.ctx,
        &shell.base_url,
        viewer,
        now,
        timer_autosubmit_flag,
        pool,
        &course_row,
        &quiz,
        asg_meta,
        &cp,
        &rights,
        &q_ovs,
        &ov_students,
        &student_secs,
        active_sections_count,
        ver,
        can_unpublish,
        in_module,
        in_paced,
        &QuizJsonOpts {
            module_lock: Some(module_lock.clone()),
            module_dates: module_dates.clone(),
            ..QuizJsonOpts::default()
        },
    )
    .await?;

    let max_group_conv_size =
        qdb::get_setting_i64(pool, "max_group_conversation_size", 100).await?;
    let sections = penv::active_course_sections(pool, course_id).await?;
    env.insert("SECTION_LIST".into(), section_list_json(&sections, true));

    env.insert("ATTACHMENTS".into(), Value::Object(attachments_map));
    env.insert("CONTEXT_ACTION_SOURCE".into(), json!("quizzes"));
    env.insert("COURSE_ID".into(), json!(course_id));
    env.insert("LOCKDOWN_BROWSER".into(), json!(super::common::requires_lockdown_browser(quiz.require_lockdown_browser)));
    env.insert(
        "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
        json!(assign_to_tags),
    );
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(can_manage_tags),
    );
    let mut quiz_json_val = quiz_json_val;
    if let Some(desc) = api_description {
        super::common::set_api_description(&mut quiz_json_val, desc);
    }
    // `@quiz.overridden_for(@current_user)`: an admin gets the dates of every
    // override they can see, not the quiz's own dates.
    if (cp.user_has_been_admin || (!cp.user_has_been_student && !cp.user_is_observer))
        && cp.read_as_admin
        && !date_ovs.is_empty()
    {
        let adhoc_ids: Vec<i64> = date_ovs.iter().filter(|o| o.set_type == "ADHOC").map(|o| o.id).collect();
        let counts = qdb::override_current_student_counts(pool, course_id, &adhoc_ids).await?;
        let ovs: Vec<&QuizOverrideRow> = date_ovs
            .iter()
            .copied()
            .filter(|o| o.set_type != "ADHOC" || counts.get(&o.id).is_some_and(|n| *n > 0))
            .collect();
        let (mut due, unlock, lock) = admin_overridden_dates(&quiz, &ovs, now);
        // AssignmentOverrideApplicator also compares the base date for
        // managers when the overrides leave any section uncovered.
        if cp.may_manage_assignments() {
            let mut covered: Vec<_> = ovs.iter().filter(|o| o.set_type == "CourseSection").filter_map(|o| o.set_id).collect();
            let mut active: Vec<_> = sections.iter().map(|section| section.id).collect();
            covered.sort_unstable();
            active.sort_unstable();
            if covered != active {
                let base = ovs.iter().find(|o| o.set_type == "Course").and_then(|o| o.due_at).map(WideTime::from).or(quiz.due_at);
                due = base.zip(due).map(|(base, due)| base.max(due));
            }
        }
        if let Value::Object(m) = &mut quiz_json_val {
            m.insert("due_at".into(), fmt_time(due));
            m.insert("unlock_at".into(), fmt_time(unlock));
            m.insert("lock_at".into(), fmt_time(lock));
        }
    }
    env.insert("QUIZ".into(), quiz_json_val);
    env.insert(
        "QUIZ_DETAILS_URL".into(),
        json!(format!(
            "{}/courses/{course_id}/quizzes/{quiz_id}/managed_quiz_data",
            shell.base_url
        )),
    );
    env.insert(
        "QUIZZES_URL".into(),
        json!(format!("{}/courses/{course_id}/quizzes", shell.base_url)),
    );
    env.insert(
        "MAX_GROUP_CONVERSATION_SIZE".into(),
        json!(max_group_conv_size),
    );
    env.insert("VALID_DATE_RANGE".into(), course_date_range_json(&course_env));
    env.insert("HAS_GRADING_PERIODS".into(), json!(has_gp));
    env.insert("DUE_DATE_REQUIRED_FOR_ACCOUNT".into(), json!(due_date_required));
    env.insert(
        "PERMISSIONS".into(),
        json!({ "manage_rubrics": quiz.assignment_id.is_some() && rights.update }),
    );

    let can_read_or_manage_assignments = ctx.can("read")
        || ctx.can("manage_assignments_add")
        || ctx.can("manage_assignments_edit")
        || ctx.can("manage_assignments_delete");
    let crs_enabled = course_inherited_bool(
        course_env.settings.as_deref(),
        &account_chain,
        "conditional_release",
        false,
    );
    let mut triggers_mastery_paths = false;
    if crs_enabled {
        let assignment = match quiz.assignment_id.filter(|_| viewer.is_some()) {
            Some(aid) => canvas_db::serializer_assignment_rows::assignments(pool, &[aid]).await?.into_iter().next(),
            None => None,
        };
        if let Some(assignment) = assignment {
            let standard = canvas_db::assignments_store::course_index_meta(pool, course_id)
                .await?.and_then(|m| m.grading_standard_id);
            triggers_mastery_paths = crate::routes::assignments::insert_show_conditional_release_env(
                &mut env, pool, &course_env, &account_chain, &account_ids, standard,
                &assignment, assignment.id, !locked, now,
            ).await?;
        } else {
            insert_conditional_release_js_env(
                &mut env, pool, &course_env, &account_chain, viewer.is_some(),
                &ConditionalReleaseOpts {
                    active_rules_at: None,
                    can_read_or_manage_assignments,
                },
            ).await?;
            if let Some(Value::Object(cyoe)) = env.get_mut("CONDITIONAL_RELEASE_ENV") {
                cyoe.insert("rule".into(), Value::Null);
            }
        }
    }

    if enhanced_rubrics {
        if let Some(aid) = quiz.assignment_id {
            // `enhanced_rubrics_assignments_js_env(@assignment)`
            insert_enhanced_rubrics_env(&req, &shell, &ctx, &fenv, &course_env, aid, &mut env).await?;
        }
    }

    if mode == ShowMode::Raised {
        crate::after_write::note_page(Page { env, active_tab: Some("quizzes".into()), ..Page::default() });
        // `STUDENT_VIEW_PAGES` lists `quizzes/quizzes#show`
        crate::after_write::note_error_at(crate::page::error_pages::ErrorAt {
            ctx: Some(("Course", course_id)),
            tab: Some("quizzes"),
            student_view: true,
            ..Default::default()
        });
        return Ok(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }
    // `show.html.erb:19`
    if matches!(mode, ShowMode::Show | ShowMode::Implicit) {
        env.insert(
            "context_rubric_associations_url".into(),
            json!(format!("/courses/{course_id}/rubric_associations")),
        );
    }
    if let Some(mc) = master_course_data {
        env.insert("MASTER_COURSE_DATA".into(), mc);
    }

    let headers = req.params.get("headless").is_none()
        && !matches!(session.get("headless_quiz"), Some(SessionVal::Bool(true)));
    let csrf = masked_csrf_token(&req);

    // Completed submission results (`_quiz_submission_results` + `_quiz_right_side`)
    let mut completed_results_html: Option<String> = None;
    let mut completed_right_side_html: Option<String> = None;
    let mut js_bundles = if mode == ShowMode::Implicit { vec![] } else { vec!["quiz_show"] };
    if has_file_upload_download {
        js_bundles.push("submission_download");
    }
    let mut lock_results_sub_id: Option<i64> = None;
    if let Some(ref sub) = submission {
        if sub.is_completed() || preview {
            let sub_ver =
                qdb::version_number(pool, "Quizzes::QuizSubmission", sub.id).await? as i32;
            // `@submission.points_possible_at_submission_time` under `params[:preview]`
            let preview_points = if preview {
                let qd = match super::common::decode_yaml_json(sub.quiz_data.as_deref())? {
                    Some(Value::Array(a)) => a,
                    _ => vec![],
                };
                let pts: Vec<f64> = qd
                    .iter()
                    .map(|q| match q.get("points_possible") {
                        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
                        Some(Value::String(t)) => t.trim().parse().unwrap_or(0.0),
                        _ => 0.0,
                    })
                    .collect();
                Some(super::statistics::ruby_float_sum(&pts))
            } else {
                None
            };
            if sub.is_completed() {
                let results_visible =
                    super::history_page::results_visible_for_user(&quiz, sub, rights.review_grades);
                let show_correct = super::history_page::show_correct_answers_for_user(
                    &quiz,
                    sub,
                    rights.grade,
                    viewer,
                    now,
                );
                let qs_attachments = qdb::quiz_submission_attachments(pool, sub.id).await?;
                let results_html = super::history_page::render_quiz_submission_results_html(
                    &ureq,
                    viewer,
                    cp.course_is_public,
                    &shell.base_url,
                    course_id,
                    &quiz,
                    sub,
                    ver,
                    sub_ver,
                    sub_is_posted,
                    results_visible,
                    show_correct,
                    rights.grade,
                    rights.update,
                    false,
                    headers,
                    "",
                    &qs_attachments,
                    false,
                    now,
                    preview_points,
                )
                .await?;
                if sub_is_posted || sub.was_preview.unwrap_or(false) {
                    if matches!(mode, ShowMode::Show | ShowMode::Implicit) {
                        env.insert("IS_SURVEY".into(), json!(quiz.is_survey()));
                    }
                    if results_visible {
                        js_bundles.push("quiz_submission");
                    }
                }
                completed_results_html = Some(results_html);
                if quiz.one_time_results
                    && !rights.preview
                    && results_visible
                    && !sub.has_seen_results.unwrap_or(false)
                {
                    lock_results_sub_id = Some(sub.id);
                }
            }
            // `context_url` is `only_path`: the partial's links are relative
            let side = super::history_page::render_quiz_right_side_html(
                "",
                course_id,
                &quiz,
                sub,
                sub_ver,
                sub_is_posted,
                rights.grade,
                rights.update,
                rights.submit,
                locked,
                viewer,
                preview_points,
            );
            completed_right_side_html = Some(if preview {
                let title = if quiz.is_survey() { "Keep Editing This Survey" } else { "Keep Editing This Quiz" };
                format!(
                    "<ul class=\"page-action-list\">\n<li>\n<a href=\"/courses/{course_id}/quizzes/{}/edit\">\n<i class=\"icon-edit\"><span class=\"screenreader-only\">{title}</span></i> {title}\n</a>\n</li>\n</ul>\n{side}",
                    quiz.id
                )
            } else {
                side
            });
        }
    }

    // Right sidebar HTML (`provide :right_side`)
    let right_side = if headers {
        // `context_url` is `only_path`: the sidebar's links are relative
        let mut rs = render_show_right_side(
            course_id,
            &quiz,
            &rights,
            submitted_student_count.unwrap_or(0),
            can_view_speed_grader,
            has_file_upload_download,
            triggers_mastery_paths && cp.view_all_grades,
            &req.scheme,
        );
        if let Some(sub_rs) = completed_right_side_html {
            rs.push_str(&sub_rs);
        }
        Some(rs)
    } else {
        None
    };

    // Adhoc override counts for teacher override table
    let adhoc_ids: Vec<i64> = all_ovs
        .iter()
        .filter(|o| o.set_type == "ADHOC")
        .map(|o| o.id)
        .collect();
    let adhoc_counts = qdb::override_current_student_counts(pool, course_id, &adhoc_ids).await?;

    // `submission_has_regrade?`: the header warning, counting the questions
    // regraded since the last attempt began when the kept score changed
    let regrade_warning = match submission.as_ref() {
        Some(sub) if sub.score_before_regrade.is_some() => Some(if sub.score_before_regrade != sub.kept_score {
            let versions = qdb::quiz_submission_versions_with_times(pool, sub.id).await?;
            let mut first_of_last: Option<(i64, NaiveDateTime)> = None;
            for (_, created, yaml) in &versions {
                let attempt = match super::common::decode_yaml_json(yaml.as_deref())? {
                    Some(Value::Object(o)) => o.get("attempt").and_then(Value::as_i64),
                    _ => None,
                };
                let Some(att) = attempt else { continue };
                if first_of_last.is_none_or(|(a, _)| att > a) {
                    first_of_last = Some((att, *created));
                }
            }
            if let Some((_, since)) = first_of_last {
                match qdb::questions_regraded_since(pool, quiz.id, since).await? {
                    1 => "This quiz has been regraded; your score was affected.".to_string(),
                    n => format!("This quiz has been regraded; your new score reflects {n} questions that were affected."),
                }
            } else {
                // The translation helper returns the pluralization hash for a nil count.
                html_escape(r#"{one: "This quiz has been regraded; your score was affected.", other: "This quiz has been regraded; your new score reflects %{count} questions that were affected."}"#)
            }
        } else {
            "This quiz has been regraded; your score was not affected.".to_string()
        }),
        _ => None,
    };
    let access_code_page = (mode == ShowMode::AccessCode).then(|| {
        let preview = (req.params.get("preview").is_some() && rights.update)
            .then_some("<input type=\"hidden\" name=\"preview\" value=\"1\"/>\n")
            .unwrap_or("");
        let kind = if quiz.is_survey() { "survey" } else { "quiz" };
        // `form_tag` adds the token only while forgery protection is on
        let token = if req.ctx.csrf.protect {
            format!("<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />", html_escape(&csrf))
        } else {
            String::new()
        };
        format!(
            "<div style=\"width: 600px; margin: 10px auto;\">\n\
             <h2>{}</h2>\n\
             <p>\nThis {kind} is restricted by an access code. You&#39;ll need to ask your teacher or proctor to type in or tell you the access code in order to take the {kind}.\n</p>\n\
             <form class=\"access_code_form\" action=\"{}\" accept-charset=\"UTF-8\" method=\"post\"><input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />{token}\n\
             {preview}\
             <label for=\"quiz_access_code\" style=\"font-size: 1.2em;\">Access Code:</label>\n\
             <input type=\"password\" name=\"access_code\" style=\"font-size: 1.2em;margin-bottom:0px;\" title=\"Access Code:\" id=\"quiz_access_code\"/>\n\
             <button class=\"btn\" type=\"submit\" class=\"btn btn-large\" disabled>Submit</button>\n\
             </form></div>\n",
            html_escape(&display_title),
            html_escape(&format!("{}://{}{}", req.scheme, req.host, req.fullpath)),
        )
    });
    if access_code_page.is_some() {
        js_bundles = vec!["quiz_show", "quizzes_access_code"];
    }
    // `invalid_ip.html.erb`
    let access_code_page = access_code_page.or_else(|| {
        (mode == ShowMode::InvalidIp).then(|| {
            let kind = if quiz.is_survey() { "survey" } else { "quiz" };
            format!(
                "<div style=\"width: 600px; margin: 10px auto;\">\n\
                 <h2>{}</h2>\n\
                 <p>\nThis {kind} is protected and is only available from certain locations. The computer you are currently using does not appear to be at a valid location for taking this {kind}.\n</p>\n\
                 </div>\n",
                html_escape(&display_title),
            )
        })
    });
    // Main content HTML (`show.html.erb`)
    let content = if let Some(body) = access_code_page {
        body
    } else {
        render_show_content(ShowContentArgs {
            locale: shell.locale.as_str(),
        preview,
        master_locked,
        regrade_warning: regrade_warning.as_deref(),
        csrf_protect: req.ctx.csrf.protect,
        base_url: &shell.base_url,
        course_id,
        quiz: &quiz,
        display_title: &display_title,
        asg_group_name: asg_group_name.as_deref(),
        rights: &rights,
        cp: &cp,
        quiz_menu_tools: &quiz_menu_tools,
        can_direct_share: ctx.can("direct_share"),
        can_send_messages: ctx.can("send_messages"),
        can_unpublish,
        is_horizon,
        in_module,
        in_paced,
        submitted_student_count,
        any_submissions_pending_review,
        lockdown_browser_flag,
        visible_dates: &visible_dates,
        adhoc_counts: &adhoc_counts,
        has_active_overrides: !all_ovs.is_empty(),
        eff_due_at,
        eff_unlock_at,
        eff_lock_at,
        multiple_due_dates_for_student,
        submission: submission.as_ref(),
        completed_results_html: completed_results_html.as_deref(),
        can_take,
        course_soft_concluded,
        excused,
        locked,
        lock_info: lock_info.as_ref(),
        description_html: description_html.as_deref(),
        me: viewer,
        now,
        csrf: &csrf,
        enhanced_rubrics,
    })
    };
    let right_side = if matches!(mode, ShowMode::Show | ShowMode::Implicit) { right_side } else { None };

    let course_name = course_env.name.as_deref().unwrap_or("");
    let title = if course_name.is_empty() {
        display_title.clone()
    } else {
        format!("{display_title}: {course_name}")
    };

    let student_view_button =
        (headers && ctx.can("use_student_view")).then(|| format!("/courses/{course_id}/student_view/1"));

    if let Some(tags) = &module_tags {
        if !(locked && lock_info.as_ref().is_some_and(|l| l.can_view != Some(true))) {
            super::module_action::run(
                &req.ctx, tags, course_id, quiz.assignment_id, me,
                super::module_action::Action::Read, None, now,
            )
            .await?;
        }
    }

    // `named_context_url` crumbs render as paths
    let quiz_url = format!("/courses/{course_id}/quizzes/{quiz_id}");
    let mut crumbs = vec![
        Crumb::link("Quizzes", format!("/courses/{course_id}/quizzes")),
        Crumb::link(quiz.title.as_deref().unwrap_or(&display_title).to_string(), quiz_url.clone()),
    ];
    if matches!(mode, ShowMode::AccessCode | ShowMode::InvalidIp) {
        // `access_code.html.erb` / `invalid_ip.html.erb` add `add_crumb(@quiz.quiz_title, ...)` again
        crumbs.push(Crumb::link(display_title.clone(), quiz_url));
    }
    const NOT_COUNTING: &str = "This quiz will no longer count towards your grade.";
    let mut page = ctx.page_k5_mode(&shell, Page {
        flash_now: if not_counting_notice { vec![("notice", NOT_COUNTING.to_string())] } else { Vec::new() },
        title: Some(title),
        js_bundles,
        css_bundles: if mode == ShowMode::Implicit { vec![] } else { vec!["quizzes", "learning_outcomes"] },
        env,
        crumbs,
        active_tab: Some("quizzes".into()),
        context_in_env: true,
        content,
        right_side,
        // The implicit template renders after the controller sets @padless.
        padless: mode == ShowMode::Implicit,
        no_headers: !headers,
        student_view_button,
        ..Page::default()
    });
    if !headers {
        page.tabs = None;
    }
    if let Some(res) = crate::page::missing_stream(&req, &shell, course_id) {
        return Ok(res);
    }
    let resp = page::render(&req, &shell, page).await?;
    if let Some(uid) = viewer.filter(|_| mode != ShowMode::Implicit) {
        let _ = qdb::log_asset_user_access(
            pool,
            uid,
            "Course",
            course_id,
            course_env.root_account_id,
            &format!("quizzes:quiz_{}", quiz.id),
            "quizzes",
            "quizzes",
            Some(&display_title),
            now,
        )
        .await;
    }
    if let Some(sub_id) = lock_results_sub_id {
        let _ = qdb::mark_quiz_submission_results_seen(pool, sub_id).await;
    }
    if shell.anonymous || use_code || persist_headless || clear_quiz {
        return Ok(commit_session(&req, session, resp));
    }
    Ok(resp)
}

fn render_show_right_side(
    course_id: i64,
    quiz: &QuizRow,
    rights: &super::common::QuizRights,
    submitted_student_count: i64,
    can_view_speed_grader: bool,
    has_file_upload_download: bool,
    show_graphs: bool,
    scheme: &str,
) -> String {
    let qos_stats = if quiz.is_survey() {
        "Survey Statistics"
    } else {
        "Quiz Statistics"
    };
    let qos_mod = if quiz.is_survey() {
        "Moderate This Survey"
    } else {
        "Moderate This Quiz"
    };
    let qid = quiz.id;
    let mut out = String::with_capacity(1024);
    out.push_str("<div id=\"sidebar_content\" class=\"rs-margin-bottom\">\n");
    out.push_str("<ul class=\"page-action-list\" style=\"display:none;\">\n");
    out.push_str("<h2>Related Items</h2>\n");

    if rights.update {
        if rights.manage {
            if submitted_student_count > 0 {
                let _ = write!(
                    out,
                    "<li>\n<a href=\"/courses/{course_id}/quizzes/{qid}/statistics\">\n\
                     <i class=\"icon-stats\"><span class=\"screenreader-only\">{qos_stats}</span></i> {qos_stats}\n\
                     </a>\n</li>\n"
                );
            }
            if quiz.is_published() {
                let _ = write!(
                    out,
                    "<li>\n<a href=\"/courses/{course_id}/quizzes/{qid}/moderate\">\n\
                     <i class=\"icon-settings\"><span class=\"screenreader-only\">{qos_mod}</span></i> {qos_mod}\n\
                     </a>\n</li>\n"
                );
            }
        }
    } else if rights.review_grades {
        if submitted_student_count > 0 {
            let _ = write!(
                out,
                "<li>\n<a href=\"/courses/{course_id}/quizzes/{qid}/statistics\">\n\
                 <i class=\"icon-stats\"><span class=\"screenreader-only\">{qos_stats}</span></i> {qos_stats}\n\
                 </a>\n</li>\n"
            );
        }
        let _ = write!(
            out,
            "<li>\n<a href=\"/courses/{course_id}/quizzes/{qid}/read_only\">\n\
             <i class=\"icon-quiz\"><span class=\"screenreader-only\">See Full Quiz</span></i> See Full Quiz\n\
             </a>\n</li>\n"
        );
    }

    if (rights.grade || rights.review_grades)
        && quiz.is_published()
        && can_view_speed_grader
    {
        if let Some(aid) = quiz.assignment_id {
            let _ = write!(
                out,
                "<li>\n<a target=\"_blank\" href=\"/courses/{course_id}/gradebook/speed_grader?assignment_id={aid}\">\n\
                 <i class=\"icon-speed-grader\"><span class=\"screenreader-only\">SpeedGrader</span></i> SpeedGrader\n\
                 </a>\n</li>\n"
            );
        }
    }

    if has_file_upload_download {
        let loader = image_url(scheme, "ajax-loader-small.gif");
        let _ = write!(
            out,
            "<div id=\"download_submissions_dialog\" style=\"display: none;\">\n\
             <i class=\"icon-download\" aria-hidden=\"true\"></i> <strong>Your student submissions are being gathered</strong> and compressed into a zip file. This may take some time, depending on the size and number of submission files.\n\
             <div class=\"progress\" style=\"margin: 10px 5px;\">\n</div>\n\
             <div class=\"status_box\" style=\"text-align: center;\">\n\
             <img style=\"visibility: hidden;\" class=\"status_loader\" alt=\"Loading\" src=\"{loader}\" />&nbsp;<span class=\"status\">Gathering Files...</span>\n\
             </div>\n</div>\n\
             <a href=\"/courses/{course_id}/quizzes/{qid}/submissions?zip=1\" id=\"download_submission_button\" class=\"download_submissions_link icon-download\" >Download All Files</a>\n"
        );
    }

    out.push_str("</ul>\n");
    if show_graphs {
        out.push_str("<div id=\"crs-graphs\"></div>\n");
    }
    out.push_str("</div>\n");
    out
}

struct ShowContentArgs<'a> {
    locale: &'a str,
    /// `params[:preview]` (with the preview submission loaded)
    preview: bool,
    /// Restricted blueprint child content (`is_locked`, `editing_restricted?`).
    master_locked: bool,
    regrade_warning: Option<&'a str>,
    csrf_protect: bool,
    base_url: &'a str,
    course_id: i64,
    quiz: &'a QuizRow,
    display_title: &'a str,
    asg_group_name: Option<&'a str>,
    rights: &'a super::common::QuizRights,
    cp: &'a CoursePerms,
    quiz_menu_tools: &'a [Value],
    can_direct_share: bool,
    can_send_messages: bool,
    can_unpublish: bool,
    is_horizon: bool,
    in_module: bool,
    in_paced: bool,
    submitted_student_count: Option<i64>,
    any_submissions_pending_review: bool,
    lockdown_browser_flag: bool,
    visible_dates: &'a [ResolvedDate],
    adhoc_counts: &'a HashMap<i64, i64>,
    has_active_overrides: bool,
    eff_due_at: Option<WideTime>,
    eff_unlock_at: Option<WideTime>,
    eff_lock_at: Option<WideTime>,
    multiple_due_dates_for_student: bool,
    submission: Option<&'a QuizSubmissionRow>,
    completed_results_html: Option<&'a str>,
    can_take: bool,
    course_soft_concluded: bool,
    excused: bool,
    locked: bool,
    lock_info: Option<&'a LockInfo>,
    /// `user_content(@quiz.description, location:)`, when the description isn't empty.
    description_html: Option<&'a str>,
    me: Option<i64>,
    now: NaiveDateTime,
    csrf: &'a str,
    /// `Rubric.enhanced_rubrics_assignments_enabled?(@context)`
    enhanced_rubrics: bool,
}

fn take_url(course_id: i64, quiz_id: i64, preview: bool, viewer: Option<i64>) -> String {
    let mut url = format!("/courses/{course_id}/quizzes/{quiz_id}/take");
    if preview {
        url.push_str("?preview=1");
    } else if let Some(uid) = viewer {
        let _ = write!(url, "?user_id={uid}");
    }
    url
}

pub(super) fn link_to_take_quiz(
    course_id: i64,
    quiz: &QuizRow,
    body: &str,
    class: &str,
    id: Option<&str>,
    preview: bool,
    me: Option<i64>,
) -> String {
    let mut classes: Vec<&str> = class.split_whitespace().collect();
    if quiz.cant_go_back {
        classes.push("element_toggler");
    }
    let class_str = classes.join(" ");
    let is_btn = classes.contains(&"btn");
    let href = take_url(course_id, quiz.id, preview, me);
    let mut attrs = String::new();
    let _ = write!(attrs, " class=\"{}\"", html_escape(&class_str));
    if let Some(id_val) = id {
        let _ = write!(attrs, " id=\"{}\"", html_escape(id_val));
    }
    if preview {
        attrs.push_str(" preview=\"1\"");
    }
    if quiz.cant_go_back {
        attrs.push_str(" aria-controls=\"js-sequential-warning-dialogue\"");
    } else {
        attrs.push_str(" data-method=\"post\"");
    }
    if is_btn {
        attrs.push_str(" role=\"button\"");
    }
    format!(
        // `data-method` is set directly, so `link_to` adds no `rel="nofollow"`
        "<a{attrs} href=\"{}\">{}</a>",
        html_escape(&href),
        html_escape(body)
    )
}

fn render_show_content(a: ShowContentArgs<'_>) -> String {
    // `form_for` adds the token only while forgery protection is on
    let form_token = if a.csrf_protect {
        format!("<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />", html_escape(a.csrf))
    } else {
        String::new()
    };
    let q = a.quiz;
    let qid = q.id;
    let cid = a.course_id;
    let can_publish = a.rights.update || a.rights.manage;
    let unpublished_changes = q
        .last_edited_at
        .zip(q.published_at)
        .is_some_and(|(e, p)| e > p);
    let needs_unpub_warning = can_publish && (!q.is_published() || unpublished_changes);
    let quiz_is_locked_now = q.unlock_at.is_some_and(|u| u > a.now.into())
        || q.lock_at.is_some_and(|l| l <= a.now.into());

    let mut out = String::with_capacity(4096);
    out.push_str("<div id=\"quiz_show\">\n");

    if can_publish {
        out.push_str("<div class=\"header-bar\">\n<div class=\"header-bar-right\">\n<div class=\"header-group-left\">\n");
        let pub_disabled = if a.is_horizon || !a.can_unpublish {
            "disabled"
        } else {
            ""
        };
        let pub_tooltip = if !a.can_unpublish { "data-tooltip" } else { "" };
        let _ = write!(
            out,
            "<button id=\"quiz-publish-link\" class='btn quiz-publish-button {pub_disabled}' {pub_tooltip}></button>\n"
        );
        out.push_str(&link_to_take_quiz(
            cid,
            q,
            "Preview",
            "btn",
            Some("preview_quiz_button"),
            true,
            a.me,
        ));
        out.push('\n');

        if a.rights.manage_assign_to {
            // `@quiz.points_possible` is a Float
            let pts_attr = q
                .points_possible
                .map(|p| if p.fract() == 0.0 && p.abs() < 1e16 { format!("{p:.1}") } else { p.to_string() })
                .unwrap_or_default();
            let _ = write!(
                out,
                "<button class='btn assign-to-link'>\n\
                 <span class='assign-to-link-resources' translate=\"no\" \
                 data-quiz-name=\"{}\" data-quiz-context-id=\"{}\" data-quiz-id=\"{qid}\" \
                 data-quiz-points-possible=\"{pts_attr}\"></span>\n\
                 <i class='icon-permissions'></i> Assign To\n</button>\n",
                html_escape(q.title.as_deref().unwrap_or("")),
                q.context_id,
            );
        }
        out.push_str("</div>\n");

        if a.rights.update || a.rights.grade || a.rights.review_grades {
            out.push_str("<div class=\"header-group-right\">\n");
            if a.rights.update {
                let _ = write!(
                    out,
                    "<a href=\"/courses/{cid}/quizzes/{qid}/edit\" class='btn edit_assignment_link quiz-edit-button'>\n\
                     <i class=\"icon-edit\"></i> Edit\n</a>\n"
                );
            }
            out.push_str(
                "<div class=\"inline-block\">\n\
                 <button class=\" al-trigger btn\" aria-haspopup=\"true\" aria-owns=\"toolbar-1\">\n\
                 <i class=\"icon-more\" aria-hidden=\"true\"></i>\n\
                 <span class=\"screenreader-only\">Manage</span>\n\
                 </button>\n\
                 <ul id=\"toolbar-1\" class=\"al-options\" role=\"menu\" tabindex=\"0\" aria-hidden=\"true\" aria-expanded=\"false\">\n",
            );
            if a.rights.update {
                if let Some(aid) = q.assignment_id.filter(|_| !a.enhanced_rubrics) {
                    let _ = write!(
                        out,
                        "<li role=\"presentation\">\n\
                         <a href=\"#\" rel=\"/courses/{cid}/assignments/{aid}/rubric\" class=\"show_rubric_link\" tabindex=\"-1\" role=\"menuitem\">\n\
                         <i class=\"icon-rubric\"><span class=\"screenreader-only\">Show Rubric</span></i> Show Rubric\n\
                         </a>\n</li>\n\
                         <a href=\"/courses/{cid}/rubrics\" class=\"icon-rubric\" id=\"add_rubric_url\" style=\"display:none\">&nbsp;</a>\n"
                    );
                }
                if !needs_unpub_warning {
                    let _ = write!(
                        out,
                        "<li role=\"presentation\">\n\
                         <a href=\"/courses/{cid}/quizzes/{qid}/take?preview=1\" class=\"preview_link\" data-method=\"post\" tabindex=\"-1\" role=\"menuitem\">\n\
                         <i class=\"icon-quiz\"><span class=\"screenreader-only\">Preview</span></i> Preview\n\
                         </a>\n</li>\n"
                    );
                }
                // Lock / Unlock form (`!editing_restricted?(@quiz)`)
                if a.master_locked {
                } else if quiz_is_locked_now {
                    let lock_val = q
                        .lock_at
                        .map(|dt| format_quiz_date(dt, a.now, datetime_string_local))
                        .unwrap_or_default();
                    let qos_unlock = if q.is_survey() {
                        "Let Students Take this Survey Now"
                    } else {
                        "Let Students Take this Quiz Now"
                    };
                    let _ = write!(
                        out,
                        "<form class=\"edit_quiz\" id=\"quiz_unlock_form\" action=\"/courses/{cid}/quizzes/{qid}\" accept-charset=\"UTF-8\" method=\"post\">\
                         <input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />\
                         <input type=\"hidden\" name=\"_method\" value=\"put\" autocomplete=\"off\" />\
                         {form_token}\
                         <input type=\"hidden\" name=\"quiz[locked]\" id=\"quiz_locked\" value=\"false\" autocomplete=\"off\" />\
                         <div id=\"unlock_for_how_long_dialog\" title=\"How long would you like to unlock the quiz for?\" style=\"display:none;\">\
                         <label class=\"pull-left\" for=\"no_time_limit\">\
                         <input type=\"radio\" value=\"false\" checked=\"checked\" name=\"quiz[do_lock_at]\" id=\"quiz_do_lock_at_false\" />\
                         <label for=\"quiz_do_lock_at_false\">No time limit</label>\
                         </label>\
                         <label id=\"how_long_to_unlock_wrapper\" style=\"float: left; margin-left: 30px;\" for=\"until\">\
                         <input type=\"radio\" value=\"true\" name=\"quiz[do_lock_at]\" id=\"quiz_do_lock_at_true\" />\
                         <label for=\"quiz_do_lock_at_true\">Until</label>\
                         <label class=\"screenreader-only\" id=\"quiz_lock_at_label\">Available Until Date Format Like YYYY-MM-DD hh:mm</label>\
                         <input class=\"datetime_field\" style=\"width: 150px;\" value=\"{}\" aria-labelledby=\"quiz_lock_at_label\" data-tooltip=\"\" title=\"YYYY-MM-DD hh:mm\" type=\"text\" name=\"quiz[lock_at]\" id=\"quiz_lock_at\" />\
                         </label></div></form>\n\
                         <li role=\"presentation\">\n\
                         <a href=\"#\" id=\"let_students_take_this_quiz_button\" tabindex=\"-1\" role=\"menuitem\">\n\
                         <i class=\"icon-unlock\"><span class=\"screenreader-only\">{qos_unlock}</span></i> {qos_unlock}\n\
                         </a>\n</li>\n",
                        html_escape(&lock_val),
                    );
                } else {
                    let qos_lock = if q.is_survey() {
                        "Lock this Survey Now"
                    } else {
                        "Lock this Quiz Now"
                    };
                    let _ = write!(
                        out,
                        "<form class=\"edit_quiz\" id=\"quiz_lock_form\" action=\"/courses/{cid}/quizzes/{qid}\" accept-charset=\"UTF-8\" method=\"post\">\
                         <input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />\
                         <input type=\"hidden\" name=\"_method\" value=\"put\" autocomplete=\"off\" />\
                         {}\
                         <input type=\"hidden\" name=\"quiz[locked]\" id=\"quiz_locked\" value=\"true\" autocomplete=\"off\" />\
                         </form>\n\
                         <li role=\"presentation\">\n\
                         <a href=\"#\" id=\"lock_this_quiz_now_link\" tabindex=\"-1\" role=\"menuitem\">\n\
                         <i class=\"icon-lock\"><span class=\"screenreader-only\">{qos_lock}</span></i> {qos_lock}\n\
                         </a>\n</li>\n",
                        form_token,
                    );
                }
            }

            if (a.rights.grade || a.rights.review_grades) && q.is_published() {
                let res_txt = if q.is_survey() {
                    "Show Student Survey Results"
                } else {
                    "Show Student Quiz Results"
                };
                let count = a.submitted_student_count.unwrap_or(0);
                let count_txt = if count == 1 {
                    "1 student submitted so far".to_string()
                } else {
                    format!("{count} students submitted so far")
                };
                out.push_str("<li role=\"presentation\">\n<a href=\"#\" class=\"quiz_details_link\" tabindex=\"-1\" role=\"menuitem\">\n");
                if a.any_submissions_pending_review {
                    out.push_str("<i class=\"icon-warning\" aria-label=\"Warning\"></i>\n");
                }
                let _ = write!(
                    out,
                    "<i class=\"icon-group\"></i>\n<span id=\"quiz_details_text\">{res_txt}</span>\n\
                     <div style=\"font-size: 0.8em; padding-left: 20px;\">({count_txt})</div>\n</a>\n</li>\n"
                );
            }

            if a.rights.grade
                && a.can_send_messages
                && q.is_published()
                && !q.anonymous_submissions
                && q.is_graded()
            {
                out.push_str(
                    "<li role=\"presentation\">\n\
                     <a href=\"#\" class=\"message_students_link\" tabindex=\"-1\" role=\"menuitem\">\n\
                     <i class=\"icon-email\"><span class=\"screenreader-only\">Message Students Who...</span></i> Message Students Who...\n\
                     </a>\n</li>\n",
                );
            }

            if !a.master_locked {
            out.push_str("<li role=\"presentation\">\n");
            if a.rights.delete {
                let _ = write!(
                    out,
                    "<a href=\"/courses/{cid}/quizzes/{qid}\" class=\"delete_quiz_link\" tabindex=\"-1\" role=\"menuitem\">\n\
                     <i class=\"icon-trash\"><span class=\"screenreader-only\">Delete</span></i> Delete\n</a>\n"
                );
            } else {
                out.push_str(
                    "<a class=\"disabled\" tabindex=\"-1\" role=\"menuitem\" aria-disabled=true>\n\
                     <i class=\"icon-trash\"><span class=\"screenreader-only\">Delete</span></i> Delete\n</a>\n",
                );
            }
            out.push_str("</li>\n");
            }

            if a.can_direct_share {
                out.push_str(
                    "<li role=\"presentation\">\n\
                     <a href=\"#\" class=\"direct-share-send-to-menu-item\">\n\
                     <i aria-hidden=\"true\" class=\"icon-user\"></i>Send To...\n</a>\n</li>\n\
                     <li role=\"presentation\">\n\
                     <a href=\"#\" class=\"direct-share-copy-to-menu-item\">\n\
                     <i aria-hidden=\"true\" class=\"icon-duplicate\"></i>Copy To...\n</a>\n</li>\n",
                );
            }
            crate::routes::modules::render_external_tools_menu_items(
                &mut out, a.quiz_menu_tools, "menu_tool_link", "quiz_menu", Some(("quizzes", &qid.to_string())),
            );
            out.push_str("</ul>\n</div>\n</div>\n");
        }
        out.push_str("</div>\n</div>\n");
    } else if a.can_direct_share {
        out.push_str(
            "<div class=\"header-bar\">\n<div class=\"header-bar-right\">\n<div class=\"header-group-right\">\n\
             <div class=\"inline-block\">\n\
             <button class=\" al-trigger btn\" aria-haspopup=\"true\" aria-owns=\"toolbar-1\">\n\
             <i class=\"icon-more\" aria-hidden=\"true\"></i>\n\
             <span class=\"screenreader-only\">Manage</span>\n</button>\n\
             <ul id=\"toolbar-1\" class=\"al-options\" role=\"menu\" tabindex=\"0\" aria-hidden=\"true\" aria-expanded=\"false\">\n\
             <li role=\"presentation\">\n\
             <a href=\"#\" class=\"direct-share-send-to-menu-item\">\n\
             <i aria-hidden=\"true\" class=\"icon-user\"></i>Send To...\n</a>\n</li>\n\
             <li role=\"presentation\">\n\
             <a href=\"#\" class=\"direct-share-copy-to-menu-item\">\n\
             <i aria-hidden=\"true\" class=\"icon-duplicate\"></i>Copy To...\n</a>\n</li>\n\
             </ul>\n</div>\n</div>\n</div>\n</div>\n",
        );
    }

    out.push_str("<header class=\"quiz-header\">\n");
    if let Some(msg) = a.regrade_warning {
        let _ = write!(
            out,
            "<div class=\"ui-state-warning ui-corner-all pad-box-micro text-center regraded-warning\">\n\
             <i class=\"icon-warning\" aria-label=\"Warning\"></i>\n<strong>\n{msg}\n</strong>\n</div>\n"
        );
    }

    if needs_unpub_warning {
        out.push_str("<div class=\"alert\">\n<div class=\"row-fluid\">\n<div class=\"span8 unpublished_warning\">\n");
        if q.is_published() {
            out.push_str("<strong class=unsaved_quiz_warning>You have made changes to the questions in this quiz.</strong> These changes will not appear for students until you save the quiz.");
        } else {
            out.push_str("<strong class=unpublished_quiz_warning>This quiz is unpublished</strong> Only teachers can see the quiz until it is published.");
        }
        out.push_str("\n</div>\n<div class=\"span4 actions\">\n");
        if q.is_published() && can_publish {
            let _ = write!(
                out,
                "<div>\n<form class=\"edit_quizzes_quiz\" id=\"edit_quizzes_quiz_{qid}\" action=\"/courses/{cid}/quizzes/{qid}\" accept-charset=\"UTF-8\" method=\"post\">\
                 <input name=\"utf8\" type=\"hidden\" value=\"&#x2713;\" autocomplete=\"off\" />\
                 <input type=\"hidden\" name=\"_method\" value=\"put\" autocomplete=\"off\" />\
                 {form_token}\
                 <input type=\"hidden\" name=\"quizzes[]\" id=\"quizzes_\" value=\"{qid}\" autocomplete=\"off\" />\
                 <img src='/images/ajax-loader-black-on-white.gif' class='hidden loading' alt=\"\"/>\
                 <input type=\"submit\" name=\"commit\" value=\"Save It Now\" class=\"btn btn-primary\" data-disable-with=\"Save It Now\" />\
                 </form>\n</div>\n",
            );
        }
        out.push_str("</div>\n</div>\n</div>\n");
    }

    let _ = write!(
        out,
        "<h1 id=\"quiz_title\">\n{}\n</h1>\n",
        html_escape(a.display_title)
    );
    if a.preview && a.submission.is_some() {
        out.push_str(
            "<p>\n<div class=\"alert\">\n<i class=\"icon-warning\" aria-hidden=\"true\"></i>\nThis is a preview of the draft version of the quiz\n</div>\n</p>\n",
        );
    }

    out.push_str("<div class=\"row-fluid\">\n");
    if q.is_published() {
        let _ = write!(
            out,
            "<div id=\"quiz_details_wrapper\" data-submitted-count=\"{}\"></div>\n",
            a.submitted_student_count.map(|n| n.to_string()).unwrap_or_default()
        );
    }
    out.push_str("</div>\n<div class=\"row-fluid\">\n");

    if can_publish {
        render_teacher_details(&mut out, &a);
    } else {
        render_student_details(&mut out, &a);
    }
    out.push_str("</div>\n");

    let preview_mode = a.rights.preview && !a.cp.participate_as_student;
    if preview_mode {
        out.push_str("<div class=\"preview_quiz_button\">\n");
        out.push_str(&link_to_take_quiz(
            cid,
            q,
            "Preview",
            "btn btn-primary",
            Some("preview_quiz_button"),
            true,
            a.me,
        ));
        out.push_str("\n</div>\n");
    } else if q.is_published() {
        if a.can_take {
            if a.submission.is_some_and(|s| s.is_untaken()) {
                let lbl = if q.is_survey() {
                    "Resume Survey"
                } else {
                    "Resume Quiz"
                };
                out.push_str("<div class=\"take_quiz_button\">\n");
                out.push_str(&link_to_take_quiz(
                    cid,
                    q,
                    lbl,
                    "btn btn-primary",
                    None,
                    false,
                    a.me,
                ));
                out.push_str("\n</div>\n");
            } else if a.excused {
                out.push_str("<div class=\"lock_explanation\">\nThis quiz has been excused\n</div>\n");
            } else if a.rights.submit {
                let is_retake = a.submission.is_some_and(|s| !s.is_settings_only());
                let lbl = match (q.is_survey(), is_retake) {
                    (true, true) => "Take the Survey Again",
                    (true, false) => "Take the Survey",
                    (false, true) => "Take the Quiz Again",
                    (false, false) => "Take the Quiz",
                };
                out.push_str("<div class=\"take_quiz_button\">\n");
                out.push_str(&link_to_take_quiz(
                    cid,
                    q,
                    lbl,
                    "btn btn-primary",
                    Some("take_quiz_link"),
                    false,
                    a.me,
                ));
                out.push_str("\n</div>\n");
            }
        } else if a.me.is_none() && q.is_graded() {
            out.push_str(r#"<div class="lock_explanation">Only registered, enrolled users can take graded quizzes</div>"#);
        } else if a.locked && !a.rights.update {
            if let Some(li) = a.lock_info {
                if let Ok(expl) = crate::page::dates::with_lock_zone(|| lock_explanation(li, "quiz", Some(cid), a.base_url, a.now)) {
                    let _ = write!(
                        out,
                        "<div class=\"lock_explanation\">\n{}\n</div>\n",
                        expl
                    );
                }
            }
        } else if a.course_soft_concluded && !a.cp.participate_as_student && !a.rights.update {
            out.push_str(
                "<div class=\"alert alert-danger lock_explanation\" role=\"alert\">\n\
                 This quiz is no longer available as the course has been concluded.\n</div>\n",
            );
        }
    } else if !a.rights.update {
        out.push_str(
            "<div class=\"alert alert-danger lock_explanation\" role=\"alert\">\n\
             This quiz is no longer available as the course has been concluded.\n</div>\n",
        );
    }

    out.push_str("<div id=\"quiz-submission-version-table\"></div>\n</header>\n");
    out.push_str("<div id=\"direct-share-mount-point\"></div>\n");
    out.push_str("<div id=\"assign-to-mount-point\"></div>\n");

    if let Some(results_html) = a.completed_results_html {
        out.push_str(results_html);
        out.push('\n');
    }

    if q.cant_go_back {
        let warn_href = take_url(cid, qid, preview_mode, a.me);
        let _ = write!(
            out,
            "<div id=\"js-sequential-warning-dialogue\" data-turn-into-dialog='{{\"width\": 400, \"modal\":true}}' title=\"Attention!\" style=\"display: none;\" >\n\
             <p style=\"font-size: 14px; padding: 10px 10px 10px 10px;\">\
             Once you have submitted an answer, you will not be able to change it later.\n\
             You will not be able to view the previous question.\
             </p>\n<div class=\"button-container\">\n\
             <a href=\"{}\" data-method=\"POST\"><button type=\"button\" class=\"btn btn-primary\">Begin</button></a>\n\
             </div>\n</div>\n",
            html_escape(&warn_href)
        );
    }

    out.push_str(&prefetch_assignment_external_tools(cid));

    out.push_str("<div id=\"module_sequence_footer\"></div>\n");
    if a.rights.update && a.quiz.assignment_id.is_some() && a.enhanced_rubrics {
        out.push_str("<div id=\"enhanced-rubric-assignment-edit-mount-point\"></div>\n");
    }
    out.push_str("</div>\n");
    out
}

fn render_teacher_details(out: &mut String, a: &ShowContentArgs<'_>) {
    let q = a.quiz;
    if let Some(desc) = a.description_html {
        let _ = write!(
            out,
            "<div class=\"description user_content teacher-version\">{desc}</div>\n"
        );
    }

    out.push_str("<form class=\"form-horizontal bootstrap-form display-only\" style=\"margin-top:18px;\">\n<fieldset>\n");

    let push_row = |out: &mut String, label: &str, value: &str, style: Option<&str>| {
        if let Some(st) = style {
            let _ = write!(out, "<div class=\"control-group\" style=\"{st}\">\n");
        } else {
            out.push_str("<div class=\"control-group\">\n");
        }
        let _ = write!(
            out,
            "<div class=\"control-label\">{label}</div>\n\
             <div class=\"controls\"><span class=\"value\">{}</span></div>\n</div>\n",
            html_escape(value)
        );
    };

    push_row(out, "Quiz Type", render_quiz_type(q.quiz_type.as_deref()), None);

    let pts_str = if q.quiz_type.as_deref() == Some("survey") {
        String::new()
    } else {
        render_score(q.points_possible)
    };
    push_row(out, "Points", &pts_str, None);

    if q.is_graded() {
        if let Some(gname) = a.asg_group_name {
            push_row(out, "Assignment Group", gname, None);
        }
    }

    push_row(
        out,
        "Shuffle Answers",
        if q.shuffle_answers { "Yes" } else { "No" },
        None,
    );

    let tl_str = match q.time_limit {
        Some(tl) => time_limit_label(tl + a.submission.and_then(|s| s.extra_time).unwrap_or(0)),
        None => "No Time Limit".to_string(),
    };
    push_row(out, "Time Limit", &tl_str, None);

    let single_attempt = q.allowed_attempts == Some(1);
    push_row(
        out,
        "Multiple Attempts",
        if single_attempt { "No" } else { "Yes" },
        None,
    );

    if !single_attempt {
        push_row(
            out,
            "Score to Keep",
            render_score_to_keep(q.scoring_policy.as_deref()),
            None,
        );
        let att_str = if q.allowed_attempts == Some(-1) {
            "Unlimited".to_string()
        } else {
            q.allowed_attempts.map(|n| n.to_string()).unwrap_or_default()
        };
        push_row(out, "Attempts", &att_str, None);
    }

    push_row(
        out,
        "View Responses",
        render_show_responses(q.hide_results.as_deref()),
        None,
    );

    if q.hide_results.as_deref() != Some("always") {
        let sca = render_show_correct_answers(q, a.now);
        push_row(out, "Show Correct Answers", &sca, None);
    }

    if let Some(code) = q.access_code.as_deref().filter(|s| !s.is_empty()) {
        push_row(out, "Access Code", code, None);
    }
    if let Some(ip) = q.ip_filter.as_deref().filter(|s| !s.is_empty()) {
        push_row(out, "IP Filter", ip, None);
    }

    push_row(
        out,
        "One Question at a Time",
        if q.one_question_at_a_time { "Yes" } else { "No" },
        None,
    );

    if a.lockdown_browser_flag {
        push_row(
            out,
            "Require Respondus LockDown Browser",
            if super::common::requires_lockdown_browser(q.require_lockdown_browser) { "Yes" } else { "No" },
            None,
        );
        push_row(
            out,
            "Required to View Quiz Results",
            if super::common::requires_lockdown_browser(q.require_lockdown_browser_for_results) {
                "Yes"
            } else {
                "No"
            },
            None,
        );
    }

    if q.one_question_at_a_time {
        push_row(
            out,
            "Lock Questions After Answering",
            if q.cant_go_back { "Yes" } else { "No" },
            None,
        );
    }

    let anon_style = if q.is_survey() {
        None
    } else {
        Some("display: none;")
    };
    push_row(
        out,
        "Anonymous Submissions",
        if q.anonymous_submissions { "Yes" } else { "No" },
        anon_style,
    );

    out.push_str("</fieldset>\n</form>\n");

    if a.in_paced && a.in_module {
        out.push_str("<div id=\"course_paces_due_date_notice\"></div>\n");
    } else {
        out.push_str(
            "<table class=\"ic-Table assignment_dates\">\n<thead>\n<tr>\n\
             <th scope=\"col\">Due</th>\n\
             <th scope=\"col\">For</th>\n\
             <th scope=\"col\">Available from</th>\n\
             <th scope=\"col\">Until</th>\n\
             </tr>\n</thead>\n<tbody>\n",
        );
        for d in a.visible_dates {
            let due_for = if let Some(oid) = d.id {
                if let Some(&cnt) = a.adhoc_counts.get(&oid) {
                    if cnt == 1 {
                        "1 student".to_string()
                    } else {
                        format!("{cnt} students")
                    }
                } else if !d.title.is_empty() {
                    d.title.clone()
                } else if a.has_active_overrides {
                    "Everyone else".to_string()
                } else {
                    "Everyone".to_string()
                }
            } else if !d.title.is_empty() {
                d.title.clone()
            } else if a.has_active_overrides {
                "Everyone else".to_string()
            } else {
                "Everyone".to_string()
            };

            let due_display = match d.due_at {
                Some(dt) if is_fancy_midnight(dt.representative) => format_quiz_date(dt, a.now, date_string_local),
                Some(dt) => format_quiz_date(dt, a.now, datetime_string_local),
                None => "-".to_string(),
            };
            let unlock_display = match d.unlock_at {
                Some(dt) => format_quiz_date(dt, a.now, datetime_string_local),
                None => "-".to_string(),
            };
            let lock_display = match d.lock_at {
                Some(dt) => format_quiz_date(dt, a.now, datetime_string_local),
                None => "-".to_string(),
            };

            out.push_str("<tr>\n");
            render_date_td(out, d.due_at, &due_display, a.now);
            let _ = write!(out, "<td>{}</td>\n", html_escape(&due_for));
            render_date_td(out, d.unlock_at, &unlock_display, a.now);
            render_date_td(out, d.lock_at, &lock_display, a.now);
            out.push_str("</tr>\n");
        }
        out.push_str("</tbody>\n</table>\n");
    }
}

pub(super) fn format_quiz_date(date: WideTime, now: NaiveDateTime, render: fn(NaiveDateTime, NaiveDateTime) -> String) -> String {
    // DatePresenter renders Time#to_date, which is Julian before 1582-10-15:
    // shift the clock so the Gregorian label reads as the Julian date.
    let (civil, ruby) = (date.civil_date(), date.ruby_date());
    let julian_shift = chrono::NaiveDate::from_ymd_opt(civil.year(), civil.month(), civil.day())
        .zip(chrono::NaiveDate::from_ymd_opt(ruby.year(), ruby.month(), ruby.day()))
        .map_or(chrono::TimeDelta::zero(), |(c, r)| r - c);
    let text = render(date.representative + julian_shift, now);
    let clock_year = chrono::Datelike::year(&date.representative);
    if date.year == i64::from(clock_year) {
        text
    } else {
        text.replace(&clock_year.to_string(), &date.year.to_string())
    }
}

fn render_date_td(out: &mut String, raw: Option<WideTime>, display: &str, now: NaiveDateTime) {
    match raw {
        Some(dt) => {
            let full = format_quiz_date(dt, now, datetime_string_local);
            let _ = write!(
                out,
                "<td data-tooltip data-html-tooltip-title=\"{full}\">\n\
                 <span aria-hidden=\"true\">{}</span>\n\
                 <span class=\"screenreader-only\">{full}</span>\n</td>\n",
                html_escape(display)
            );
        }
        None => {
            let _ = write!(
                out,
                // the tooltip attributes interpolate to nothing: `<td >`
                "<td >\n<span aria-hidden=\"true\">{}</span>\n\
                 <span class=\"screenreader-only\">N/A</span>\n</td>\n",
                html_escape(display)
            );
        }
    }
}

fn render_student_details(out: &mut String, a: &ShowContentArgs<'_>) {
    let q = a.quiz;
    let l = a.locale;
    out.push_str("<base target=\"_top\" />\n<ul id=\"quiz_student_details\">\n");

    // Due
    let lbl_due = html_escape(&crate::i18n::t(l, "quizzes.quizzes.quiz_details.headers.due", "Due", &[]));
    let _ = write!(out, "<li>\n<span class=\"title\">{lbl_due}</span>\n<span class=\"value\">\n");
    if a.multiple_due_dates_for_student {
        out.push_str(&html_escape(&crate::i18n::t(l, "quizzes.quizzes.quiz_details.multiple_due_dates", "Multiple Due Dates", &[])));
    } else if let Some(due_at) = a.eff_due_at {
        let ds = format_quiz_date(due_at, a.now, datetime_string_local);
        let title = format_quiz_date(due_at, a.now, crate::page::dates::title);
        let _ = write!(
            out,
            "<span data-tooltip data-html-tooltip-title=\"{title}\">\n{ds}\n</span>"
        );
    } else {
        out.push_str(&html_escape(&crate::i18n::t(l, "quizzes.quizzes.quiz_details.no_due_date", "No due date", &[])));
    }
    out.push_str("\n</span>\n</li>\n");

    // Points
    let pts_style = if q.quiz_type.as_deref() == Some("survey") {
        "display: none;"
    } else {
        ""
    };
    let lbl_points = html_escape(&crate::i18n::t(l, "quizzes.quizzes.quiz_details.headers.points", "Points", &[]));
    let pts_val = render_score(q.points_possible);
    let _ = write!(
        out,
        "<li style=\"{pts_style}\">\n<span class=\"title\">{lbl_points}</span>\n<span class=\"value\">{pts_val}</span>\n</li>\n"
    );

    // Questions
    let lbl_questions = html_escape(&crate::i18n::t(l, "quizzes.quizzes.quiz_details.headers.questions", "Questions", &[]));
    let q_count = q.question_count.unwrap_or(0);
    let _ = write!(
        out,
        "<li>\n<span class=\"title\">{lbl_questions}</span>\n<span class=\"value\">{q_count}</span>\n</li>\n"
    );

    // Available dates (`shared/_available_dates.html.erb`)
    if (a.eff_lock_at.is_some() || a.eff_unlock_at.is_some()) && !a.in_paced {
        let lbl_avail = html_escape(&crate::i18n::t(l, "shared.available_dates.available", "Available", &[]));
        let _ = write!(out, "<li>\n<span class=\"title\">{lbl_avail}</span>\n<span class=\"value\">\n");
        match (a.eff_unlock_at, a.eff_lock_at) {
            (Some(u), Some(l_at)) => {
                let secs = l_at.seconds_since(u);
                let _ = write!(
                    out,
                    "{} - {}",
                    format_quiz_date(u, a.now, datetime_string_local),
                    format_quiz_date(l_at, a.now, datetime_string_local)
                );
                if secs <= 86_400 {
                    let _ = write!(
                        out,
                        "\n<span style=\"font-size: 0.8em;\">{}</span>",
                        readable_duration(secs)
                    );
                }
            }
            (None, Some(l_at)) => {
                let d = format_quiz_date(l_at, a.now, datetime_string_local);
                let s = crate::i18n::t(l, "shared.available_dates.until_date", "until %{date}", &[("date", &d)]);
                out.push_str(&s);
            }
            (Some(u), None) => {
                let d = format_quiz_date(u, a.now, datetime_string_local);
                let s = crate::i18n::t(l, "shared.available_dates.after_date", "after %{date}", &[("date", &d)]);
                out.push_str(&s);
            }
            (None, None) => {}
        }
        out.push_str("\n</span>\n</li>\n");
    }

    // Time Limit
    let lbl_tl = html_escape(&crate::i18n::t(l, "quizzes.quizzes.quiz_details.headers.time_limit", "Time Limit", &[]));
    let _ = write!(out, "<li>\n<span class=\"title\">{lbl_tl}</span>\n<span class=\"value\">\n");
    if let Some(tl) = q.time_limit {
        let total = tl + a.submission.and_then(|s| s.extra_time).unwrap_or(0);
        out.push_str(&time_limit_label(total));
    } else {
        out.push_str(&html_escape(&crate::i18n::t(l, "quizzes.quizzes.quiz_details.none", "None", &[])));
    }
    out.push_str("\n</span>\n</li>\n");

    // Allowed Attempts
    if let Some(aa) = q.allowed_attempts {
        if aa != 1 {
            let lbl_aa = html_escape(&crate::i18n::t(l, "quizzes.quizzes.quiz_details.allowed_attempts", "Allowed Attempts", &[]));
            let _ = write!(out, "<li>\n<span class=\"title\">{lbl_aa}</span>\n<span class=\"value\">\n");
            if aa > 0 {
                let extra = a.submission.and_then(|s| s.extra_attempts).unwrap_or(0);
                let _ = write!(out, "{}", aa + extra);
            } else {
                out.push_str(&html_escape(&crate::i18n::t(l, "quizzes.quizzes.quiz_details.unlimited", "Unlimited", &[])));
            }
            out.push_str("\n</span>\n</li>\n");
        }
    }

    if super::common::requires_lockdown_browser(q.require_lockdown_browser) {
        let lbl_ldb = html_escape(&crate::i18n::t(l, "quizzes.quizzes.quiz_details.requires_lockdown", "Requires Respondus LockDown Browser", &[]));
        let _ = write!(out, "<li>\n<span class=\"value\">{lbl_ldb}</span>\n</li>\n");
    }
    out.push_str("</ul>\n");

    // Instructions
    let show_instructions = !a.locked || a.lock_info.and_then(|l| l.lock_at).is_some();
    if show_instructions {
        // `@quiz.description.present?`
        if let Some(desc) = a.description_html.filter(|_| q.description.as_deref().is_some_and(|d| !d.trim().is_empty())) {
            let lbl_inst = html_escape(&crate::i18n::t(l, "quizzes.quizzes.quiz_details.headers.instructions", "Instructions", &[]));
            let lbl_aria = html_escape(&crate::i18n::t(l, "quizzes.quizzes.quiz_details.labels.quiz_instructions", "Quiz Instructions", &[]));
            let _ = write!(
                out,
                "<h2>{lbl_inst}</h2>\n<div class=\"description user_content\" role=\"region\" aria-label=\"{lbl_aria}\">\n{desc}\n</div>\n"
            );
        }
    }
}

// ============================================================================
// GET /courses/{course_id}/quizzes/{id}/submission_versions
// (`Quizzes::QuizzesController#submission_versions`)
// ============================================================================

struct AttemptVersion {
    version_number: i64,
    attempt: i32,
    started_at: Option<NaiveDateTime>,
    finished_at: Option<WideTime>,
    end_at: Option<WideTime>,
    score: Option<f64>,
    score_before_regrade: Option<f64>,
    pending_review: bool,
}

fn parse_yaml_opt_time(val: Option<&YamlValue>) -> Option<NaiveDateTime> {
    match val? {
        YamlValue::Time(t) | YamlValue::DateTime(t) => {
            chrono::NaiveDate::from_ymd_opt(t.year, t.month.into(), t.day.into())
                .and_then(|d| d.and_hms_opt(t.hour.into(), t.min.into(), t.sec.into()))
        }
        YamlValue::Str(s) => super::common::parse_iso8601_utc(s),
        _ => None,
    }
}

fn parse_yaml_opt_f64(val: Option<&YamlValue>) -> Option<f64> {
    match val? {
        YamlValue::Float(f) => Some(*f),
        YamlValue::Int(i) => Some(*i as f64),
        YamlValue::BigDecimal(s) | YamlValue::Str(s) => yaml::parse_bigdecimal(s).ok().or_else(|| s.parse().ok()),
        _ => None,
    }
}

pub async fn submission_versions(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    login_redirect::serve_user(app, req, move |req| {
        submission_versions_inner(req, course, id, headers)
    })
    .await
}

async fn submission_versions_inner(
    req: Req,
    raw_course: String,
    raw_quiz: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_quiz)?;
    let Some(course_id) = find_active_course(&req, &raw_course, "submission_versions non-numeric course_id").await? else {
        return Box::pin(course_not_found(&req, &headers, Before::Plain)).await;
    };
    let quiz_id = crate::api::find::find_id(&raw_quiz)?;

    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, course_id, SHOW_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();

    let quiz = match quiz_id {
        Some(id) => qdb::find_course_quiz(pool, course_id, id).await?,
        None => None,
    };
    let Some(quiz) = quiz else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::Plain)).await;
    };
    let quiz_id = quiz.id;
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let course_row = canvas_db::serializer_rows::courses(pool, &[course_id])
        .await?
        .into_iter()
        .next()
        .ok_or(Fallback::NOT_FOUND)?;

    let me = shell.user.id;
    let course_is_public = course_env.is_public.unwrap_or(false);
    let cp = course_perms_from_shell(pool, &ctx, course_id, course_is_public, me).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = qdb::user_student_section_ids(pool, course_id, me).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course_id).await?;
    let visible = quiz_visible_to_user(pool, &quiz, &cp, Some(me), &q_ovs, &ov_students, &student_secs).await?;
    let rights = eval_quiz_rights(pool, &course_row, &quiz, &cp, Some(me), visible, has_gp, req.ctx.clock.now_naive()).await?;

    if !rights.read {
        let public = course_is_public.then(|| course_env.name.clone().unwrap_or_default());
        return quiz_unauthorized(&req, &shell, ctx, &headers, public, Map::new()).await;
    }

    let preview = req.params.get("preview").is_some() && rights.preview;
    let mut session = SessionHash::from_ctx(&req.ctx);
    let sub = get_submission(&req, quiz.id, Some(me), preview, &mut session).await?;
    let finish = |res| {
        let res = login_redirect::cache_buster(page::error_pages::is_xhr(&headers), res);
        if preview { commit_session(&req, session, res) } else { res }
    };
    let empty = || (StatusCode::OK, [(header::CONTENT_TYPE, "text/html")], "").into_response();
    let Some(sub) = sub else {
        return Ok(finish(empty()));
    };
    let is_posted = if !quiz.is_graded() {
        true
    } else if let Some(sid) = sub.submission_id {
        qdb::submission_is_posted(pool, sid).await?
    } else {
        false
    };
    if !is_posted || sub.is_settings_only() {
        return Ok(finish(empty()));
    }

    let raw_versions = qdb::quiz_submission_versions_raw(pool, sub.id).await?;
    // Group versions by attempt, taking the latest version per submitted attempt.
    let mut by_attempt: HashMap<i32, AttemptVersion> = HashMap::new();
    let mut current_ver_num: i64 = 0;
    for (num, yaml_str) in &raw_versions {
        current_ver_num = (*num).max(current_ver_num);
        let doc = crate::api::raised::yaml(yaml_str)?;
        let ws = doc.get("workflow_state").and_then(YamlValue::as_str).unwrap_or("");
        if !matches!(ws, "complete" | "pending_review") {
            continue;
        }
        let att = doc.get("attempt").and_then(YamlValue::as_i64).unwrap_or(0) as i32;
        if att <= 0 {
            continue;
        }
        let av = if Some(att) == sub.attempt {
            AttemptVersion {
                version_number: *num,
                attempt: att,
                started_at: sub.started_at,
                finished_at: sub.finished_at,
                end_at: sub.end_at,
                score: sub.score,
                score_before_regrade: sub.score_before_regrade,
                pending_review: sub.workflow_state == "pending_review",
            }
        } else {
            AttemptVersion {
                version_number: *num,
                attempt: att,
                started_at: parse_yaml_opt_time(doc.get("started_at")),
                finished_at: super::common::yaml_wide_dt(doc.get("finished_at")),
                end_at: super::common::yaml_wide_dt(doc.get("end_at")),
                score: parse_yaml_opt_f64(doc.get("score")),
                score_before_regrade: parse_yaml_opt_f64(doc.get("score_before_regrade")),
                pending_review: ws == "pending_review",
            }
        };
        by_attempt.insert(att, av);
    }

    let mut versions: Vec<AttemptVersion> = by_attempt.into_values().collect();
    versions.sort_by_key(|v| v.attempt);
    if versions.is_empty() {
        return Ok(finish(empty()));
    }

    let has_regrade = sub.score_before_regrade.is_some();
    let total = versions.len();
    let any_pending = versions.iter().any(|v| v.pending_review);

    // Reverse order (newest attempt first), matching `submission_versions.html.erb:37,43`.
    versions.reverse();

    let mut out = String::with_capacity(2048);
    out.push_str(
        "<div class=\"desc\">\n<h3>Attempt History</h3>\n</div>\n\
         <div class=\"ic-Table-scroll-container\">\n\
         <table class=\"ic-Table ic-Table--condensed\" summary=\"A table that shows your quiz attempt history. Each attempt is on the left side. The attempt, time, and score are across the top.\">\n\
         <thead>\n<tr>\n<td></td>\n\
         <th scope=\"col\">Attempt</th>\n\
         <th scope=\"col\">Time</th>\n\
         <th scope=\"col\">Score</th>\n",
    );
    if has_regrade {
        out.push_str("<th scope=\"col\" class=\"regraded\">Regraded</th>\n");
    }
    out.push_str("</tr>\n</thead>\n<tbody>\n");

    let push_row = |out: &mut String, v: &AttemptVersion, idx_num: usize, kept: bool| {
        let tr_class = if kept { "kept" } else { "" };
        let row_hdr = if kept {
            "KEPT"
        } else if v.version_number == current_ver_num {
            "LATEST"
        } else {
            ""
        };
        let dur_secs = match (v.finished_at.or(v.end_at), v.started_at) {
            (Some(end), Some(start)) => end.seconds_since(start.into()),
            _ => 0,
        };
        let dur_str = duration_in_minutes(dur_secs);
        let _ = write!(
            out,
            "<tr class=\"{tr_class}\">\n\
             <th scope=\"row\" class=\"ic-Table--header-row\">{row_hdr}</th>\n\
             <td><a href=\"/courses/{course_id}/quizzes/{quiz_id}/history?version={}\">Attempt {idx_num}</a></td>\n\
             <td><span class=\"screenreader-only\">Time:</span><span>{dur_str}</span></td>\n",
            v.version_number
        );
        let push_score_cell = |out: &mut String, sc: Option<f64>, pending: bool, cls: Option<&str>| {
            let formatted = format!(
                "{} out of {}",
                render_score(sc),
                render_score(quiz.points_possible)
            );
            if let Some(c) = cls {
                let _ = write!(out, "<td class=\"{c}\">");
            } else {
                out.push_str("<td>");
            }
            let _ = write!(
                out,
                "<span class=\"screenreader-only\">Score:</span><span>{formatted}</span>"
            );
            if pending {
                out.push_str("<span class=\"screenreader-only\">Pending Review:</span><span>*</span>");
            }
            out.push_str("</td>\n");
        };
        if has_regrade && v.score_before_regrade.is_some() {
            push_score_cell(out, v.score_before_regrade, v.pending_review, None);
            push_score_cell(out, v.score, v.pending_review, Some("regraded"));
        } else if has_regrade {
            push_score_cell(out, v.score, v.pending_review, None);
            out.push_str("<td class=\"regraded\">-</td>\n");
        } else {
            push_score_cell(out, v.score, v.pending_review, None);
        }
        out.push_str("</tr>\n");
    };

    if total > 1 {
        if let Some((idx, v)) = versions
            .iter()
            .enumerate()
            .find(|(_, v)| v.score == sub.kept_score)
        {
            push_row(&mut out, v, total - idx, true);
        }
    }
    for (idx, v) in versions.iter().enumerate() {
        push_row(&mut out, v, total - idx, false);
    }
    out.push_str("</tbody>\n</table>\n</div>\n");
    if any_pending {
        out.push_str("<p class=\"submission-pending-review\"><em>*</em> Some questions not yet graded</p>\n");
    }

    Ok(finish((StatusCode::OK, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], out).into_response()))
}

// ============================================================================
// GET /courses/{course_id}/quizzes/{quiz_id}/submissions/{id}/log
// (`Quizzes::QuizSubmissionEventsController#index`)
// ============================================================================

pub async fn submission_events_log(
    State(app): State<AppState>,
    Path((course, quiz, sub)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| submission_events_log_inner(req, course, quiz, sub, headers)).await
}

async fn submission_events_log_inner(
    req: Req,
    raw_course: String,
    raw_quiz: String,
    raw_sub: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_quiz)?;
    crate::api::format::segment(&raw_sub)?;
    let Some(course_id) = find_active_course(&req, &raw_course, "quiz_submission_events#index non-numeric id").await? else {
        return Box::pin(course_not_found(&req, &headers, Before::NoTab)).await;
    };
    // `require_quiz`, then `require_quiz_submission` (`self` is the caller's)
    // `@quiz.quiz_submissions.where(id: id.to_i)`, or `where(user_id: @current_user)` for `self`
    let quiz_id = crate::api::find::find_id(&raw_quiz)?;
    let qs_id = (raw_sub != "self").then(|| crate::api::paginate::ruby_to_i(&raw_sub));
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load_any_root(&req, &shell, course_id, SHOW_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let quiz = match quiz_id {
        Some(id) => qdb::find_course_quiz(pool, course_id, id).await?,
        None => None,
    };
    let Some(quiz) = quiz else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::NoTab)).await;
    };
    let qs = match qs_id {
        Some(id) => qdb::find_quiz_submission(pool, Some(quiz.id), id, false).await?,
        None => qdb::find_quiz_submission_for_user(pool, quiz.id, shell.user.id, false).await?,
    };
    let Some(qs) = qs else {
        return Box::pin(quiz_not_found(&req, &shell, course_id, &headers, Before::NoTab)).await;
    };
    // `can :view_log` is granted by the course's `manage_grades`.
    if !ctx.can("manage_grades") {
        let course_env = penv::course_env(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let public = course_env.is_public.unwrap_or(false).then(|| course_env.name.clone().unwrap_or_default());
        return Box::pin(super::not_found::quiz_unauthorized_on(&req, &shell, ctx, &headers, public, Map::new(), None)).await;
    }
    let fenv = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let course_target = Target::existing(&fenv, ContextRef::Course(course_id))
        .await?;
    if !fenv.feature_enabled(&course_target, "quiz_log_auditing").await? {
        let mut loc = format!("{}/courses/{course_id}/quizzes/{}/history", shell.base_url, quiz.id);
        if let Some(uid) = qs.user_id {
            loc.push_str(&format!("?user_id={uid}"));
        }
        let xhr = headers
            .get("x-requested-with")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("xmlhttprequest"));
        let res = redirect_with_flash(
            &req,
            &headers,
            &loc,
            "error",
            "The quiz log auditing feature needs to be enabled for this course.",
        )?;
        // the action's redirect: `cache_buster` runs after it
        return Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res));
    }

    let me = shell.user.id;
    let submission_crumb = match qs.user_id {
        Some(uid) if !quiz.anonymous_submissions && uid != me => {
            match canvas_db::discussions_store::user_name_by_id(pool, uid).await? {
                Some(name) => name,
                None => return Err(Fallback::nil_method("name")),
            }
        }
        _ => format!("Submission {}", qs.id),
    };

    let base = &shell.base_url;
    let api_quiz = format!("{base}/api/v1/courses/{course_id}/quizzes/{}", quiz.id);
    let attempt = qs
        .attempt
        .map(|a| a.to_string())
        .unwrap_or_default();
    let mut env = Map::new();
    env.insert("quiz_url".into(), json!(api_quiz));
    env.insert(
        "questions_url".into(),
        json!(format!(
            "{api_quiz}/questions?quiz_submission_attempt={attempt}&quiz_submission_id={}",
            qs.id
        )),
    );
    env.insert("submission_url".into(), json!(format!("{api_quiz}/submissions/{}", qs.id)));
    env.insert("events_url".into(), json!(format!("{api_quiz}/submissions/{}/events", qs.id)));
    env.insert("can_view_answer_audits".into(), json!(ctx.can("view_quiz_answer_audits")));

    // `named_context_url` crumbs render as paths; the events crumb is a full URL.
    let quiz_path = format!("/courses/{course_id}/quizzes/{}", quiz.id);
    let page = ctx.page_k5_mode(&shell, Page {
        title: Some(format!("{}: Event Log", qs.id)),
        js_bundles: vec!["quiz_log_auditing"],
        css_bundles: vec!["quizzes", "canvas_quizzes"],
        env,
        crumbs: vec![
            Crumb::link("Quizzes", format!("/courses/{course_id}/quizzes")),
            Crumb::link(quiz.title.clone().unwrap_or_default(), quiz_path.clone()),
            Crumb::link(submission_crumb, format!("{quiz_path}/submissions/{}", qs.id)),
            Crumb::link("Log", format!("{base}{quiz_path}/submissions/{}/log", qs.id)),
        ],
        context_in_env: true,
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

pub(super) fn redirect_with_flash_error(
    req: &Req,
    headers: &axum::http::HeaderMap,
    loc: &str,
    msg: &str,
) -> Result<Response, Fallback> {
    redirect_with_flash(req, headers, loc, "error", msg)
}

/// `flash[key] = msg` and `redirect_to loc`.
pub(super) fn redirect_with_flash(
    req: &Req,
    headers: &axum::http::HeaderMap,
    loc: &str,
    flash_key: &str,
    msg: &str,
) -> Result<Response, Fallback> {
    use crate::routes::auth::session_cookie::{SessionHash, SessionVal, marshal_hash};
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    let val = SessionVal::Str(msg.as_bytes().to_vec(), canvas_core::marshal::Encoding::Utf8);
    sess.set(
        "flash",
        marshal_hash(vec![
            ("discard", SessionVal::Array(Vec::new())),
            ("flashes", marshal_hash(vec![(flash_key, val)])),
        ]),
    );
    let mut res = crate::redirect::found(loc);
    res.headers_mut().append(axum::http::header::SET_COOKIE, sess.to_set_cookie(key, now));
    Ok(res)
}
