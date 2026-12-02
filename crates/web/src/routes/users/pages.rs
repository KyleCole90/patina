//! HTML pages for the `users` route group built on `crate::page`:
//! - `GET /profile/content_shares` (`profile#content_shares`)
//! - `GET /users/{user_id}/admin_merge` (`users#admin_merge`)
//! (Plus `GET /profile/communication` already in `routes/profile.rs`.)

use std::collections::HashMap;
use std::fmt::Write as _;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::grading_config_rows as gdb;
use canvas_db::users_rows as db;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::{EnrollmentType, Settings};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::Policy;
use chrono::{NaiveDateTime, Timelike};
use serde_json::{Map, Value, json};

use super::parse_local_id;
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, AccountShell, Crumb, Page, Req, Shell, assets, nav};
use crate::policy_flags::PolicyFlags;

pub async fn content_shares(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, content_shares_page).await
}

pub async fn admin_merge(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |r| admin_merge_page(r, user_id)).await
}

pub async fn grades(State(app): State<AppState>, req: Request) -> Response {
    let cookie = req.headers().get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_string);
    crate::routes::auth::login_redirect::serve_user(app, req, move |r| grades_page(r, cookie)).await
}

pub async fn user_grades(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let cookie = req.headers().get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok()).map(str::to_string);
    crate::routes::auth::login_redirect::serve_user(app, req, move |r| async move {
        let me = r.ctx.login.as_ref().ok_or(Fallback("users#grades unauthenticated"))?.user.id;
        let is_self = user_id == "self" || user_id.parse::<i64>().ok() == Some(me);
        if !is_self {
            return Err(Fallback("users#grades other user"));
        }
        grades_page(r, cookie).await
    })
    .await
}

pub async fn user_messages(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |r| user_messages_page(r, user_id)).await
}

pub async fn register_from_website(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, register_from_website_page).await
}

async fn content_shares_page(req: Req) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    if shell.fake_student() {
        return Err(Fallback("student view user"));
    }
    // `User#can_view_content_shares?`: `non_student_enrollment? || account_membership?`
    let uid = UserId(shell.user.id);
    let has_non_student = shell.facts.enrollments.iter().any(|e| {
        e.user == uid
            && matches!(e.workflow_state.as_str(), "active" | "completed" | "invited" | "creation_pending")
            && matches!(
                e.kind,
                EnrollmentType::Teacher | EnrollmentType::Ta | EnrollmentType::Designer
            )
    });
    let has_account_membership = shell
        .facts
        .account_users
        .iter()
        .any(|au| au.active && au.user == uid);
    if !has_non_student && !has_account_membership {
        return Err(Fallback("content_shares 404 for student-only user"));
    }

    let mut env = Map::new();
    env.insert("COMMON_CARTRIDGE_VIEWER_URL".into(), Value::Null);
    let short_name = shell.user.short_name().to_string();
    let page = Page {
        title: Some("Shared Content".into()),
        css_bundles: vec!["content_shares"],
        js_bundles: vec!["content_shares"],
        env,
        crumbs: vec![
            Crumb::link(short_name, format!("/about/{}", shell.user.id)),
            Crumb::link("Shared Content", "/profile/content_shares"),
        ],
        tabs: Some(nav::profile_tabs(&shell)),
        active_tab: Some("content_shares"),
        context_asset: Some(format!("user_{}", shell.user.id)),
        context_in_env: true,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

async fn admin_merge_page(req: Req, user_id_raw: String) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let target_id = parse_local_id(&user_id_raw)?;
    let pool = req.ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Err(Fallback("admin_merge user not found"));
    }

    let me = shell.user.id;
    let root_id = shell.root.id;
    let assoc = db::user_associated_accounts(pool, me).await?;
    let mut acc_ids: Vec<i64> = assoc.iter().map(|(id, _)| *id).collect();
    if !acc_ids.contains(&root_id) {
        acc_ids.push(root_id);
    }

    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        accounts: acc_ids
            .iter()
            .copied()
            .chain([shell.site_admin, root_id])
            .map(AccountId)
            .collect(),
        ..GroupScope::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    let fenv = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(root_id),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    let (can_merge, allowed_accounts) = flags
        .settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            let ok = p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "merge");
            let accs: Vec<i64> = acc_ids
                .iter()
                .copied()
                .filter(|&aid| {
                    let a = p.account(AccountId(aid));
                    p.grants(a, Some(UserId(me)), "manage_user_logins")
                        || p.grants(a, Some(UserId(me)), "read_roster")
                })
                .collect();
            (ok, accs)
        })
        .await?;
    if !can_merge {
        return Err(Fallback("admin_merge unauthorized"));
    }

    let mut options: Vec<(i64, String)> = Vec::new();
    for aid in allowed_accounts {
        let name = if aid == root_id {
            shell.root.name.clone().unwrap_or_default()
        } else {
            assoc
                .iter()
                .find(|(id, _)| *id == aid)
                .and_then(|(_, n)| n.clone())
                .unwrap_or_default()
        };
        options.push((aid, name));
    }
    options.sort_by(|a, b| a.1.cmp(&b.1));
    options.dedup_by_key(|(id, _)| *id);

    let acc_shell = AccountShell::load(&req, &shell, root_id, &[]).await?;
    let mut env = Map::new();
    env.insert(
        "ADMIN_MERGE_ACCOUNT_OPTIONS".into(),
        Value::Array(
            options
                .into_iter()
                .map(|(id, name)| json!({ "id": id, "name": name }))
                .collect(),
        ),
    );
    let page = acc_shell.page(Page {
        title: Some("Merge Users".into()),
        crumbs: vec![
            Crumb::link(
                shell.root.name.clone().unwrap_or_default(),
                format!("{}/accounts/{root_id}", req.base_url()),
            ),
            Crumb::text("Merge Users"),
        ],
        instui_topnav: true,
        env,
        content: "<div id=\"admin_merge_mount_point\"></div>".into(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

fn html_escape(s: &str) -> String {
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

fn enrollment_active_by_date(e: &db::GlobalGradeEnrollmentRow, now: NaiveDateTime) -> bool {
    if e.workflow_state != "active" {
        return false;
    }
    let is_student_or_obs = matches!(
        e.r#type.as_str(),
        "StudentEnrollment" | "StudentViewEnrollment" | "ObserverEnrollment"
    );
    if is_student_or_obs && e.course_workflow_state != "available" {
        return false;
    }
    if let Some(s) = e.start_at && now < s {
        return false;
    }
    if let Some(end) = e.end_at && now > end {
        return false;
    }
    if e.restrict_enrollments_to_course_dates.unwrap_or(false) {
        if let Some(s) = e.course_start_at && now < s {
            return false;
        }
        if let Some(end) = e.course_conclude_at && now > end {
            return false;
        }
    } else {
        if let Some(s) = e.term_start_at && now < s {
            return false;
        }
        if let Some(end) = e.term_end_at && now > end {
            return false;
        }
    }
    true
}

fn format_grade_percent(score: f64) -> String {
    let rounded = (score * 100.0).round() / 100.0;
    if (rounded - rounded.round()).abs() < 1e-9 {
        format!("{}%", rounded as i64)
    } else {
        let s = format!("{rounded:.2}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        format!("{trimmed}%")
    }
}

fn trunc_minute(dt: NaiveDateTime) -> NaiveDateTime {
    dt.with_second(0)
        .and_then(|d| d.with_nanosecond(0))
        .unwrap_or(dt)
}

fn period_is_current(p: &gdb::Period, now: NaiveDateTime) -> bool {
    let cmp = trunc_minute(now);
    trunc_minute(p.start_date) < cmp && cmp <= trunc_minute(p.end_date)
}

struct CourseGradingPeriods {
    periods: Vec<gdb::Period>,
    selected_period_id: i64,
    display_all: bool,
}

/// `course.account.grants_right?(user, :manage)`, the admin exemption in
/// `Course#restrict_quantitative_data?`.
async fn account_manages(
    pool: &canvas_db::PgPool,
    fenv: &canvas_flags::Env<'_>,
    registry: &canvas_flags::Registry,
    account_id: i64,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    use canvas_policy::load::{Scope, load};
    let facts = load(pool, &Scope { users: vec![UserId(user_id)], accounts: vec![AccountId(account_id)], courses: vec![] })
        .await?;
    if !facts.accounts.contains_key(&AccountId(account_id)) {
        return Ok(false);
    }
    PolicyFlags::new(registry)
        .settle(fenv, |f| {
            let p = Policy::new(&facts, f, now);
            p.grants(&p.facts.accounts[&AccountId(account_id)], Some(UserId(user_id)), "manage")
        })
        .await
        .map_err(|_| Fallback("account manage policy eval"))
}

/// `shared/_grading_periods_selector`.
fn gp_dropdown(gp: &CourseGradingPeriods, enrollment_gid: i64) -> String {
    let mut dropdown_html = String::new();
    let _ = write!(
        dropdown_html,
        "\n          <select class=\"grading_periods_selector content-box\"\n  data-enrollment-id=\"{enrollment_gid}\">\n  <option\n    value=\"0\"\n    {}\n    {} >\n    {}\n  </option>\n",
        if gp.selected_period_id == 0 { "selected=selected" } else { "" },
        if gp.display_all { "" } else { "disabled=true" },
        if gp.display_all { "All Grading Periods" } else { "Select a Grading Period..." },
    );
    for period in &gp.periods {
        let sel = if gp.selected_period_id == period.id {
            "selected=selected"
        } else {
            ""
        };
        let title = html_escape(period.title.as_deref().unwrap_or(""));
        let _ = write!(
            dropdown_html,
            "    <option\n      value=\"{}\"\n      {sel} >\n      {title}\n    </option>\n",
            period.id
        );
    }
    dropdown_html.push_str("</select>\n");
    dropdown_html
}

/// `GET /grades` (`users#grades`, 38 check-suite reqs).
async fn grades_page(req: Req, cookie: Option<String>) -> Result<Response, Fallback> {
    if req.params.get("user_id").is_some_and(|s| !s.is_empty()) {
        return Err(Fallback("grades query user_id"));
    }
    let query_course_id: Option<i64> = req
        .params
        .get("course_id")
        .filter(|s| !s.is_empty())
        .map(crate::api::paginate::ruby_to_i);
    let query_gp_id: Option<i64> = req
        .params
        .get("grading_period_id")
        .filter(|s| !s.is_empty())
        .map(crate::api::paginate::ruby_to_i);

    // the layout handles an observer's linked students
    let shell = Shell::load_k5_observed(&req, None, cookie.as_deref()).await?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    let all_enrolls = db::user_current_enrollments_for_grades(pool, me).await?;
    let active_enrolls: Vec<&db::GlobalGradeEnrollmentRow> = all_enrolls
        .iter()
        .filter(|e| enrollment_active_by_date(e, now))
        .collect();

    // Group student, observer, and teacher enrollments matching GradesPresenter
    let mut student_by_course: Vec<&db::GlobalGradeEnrollmentRow> = Vec::new();
    let mut seen_student_courses: Vec<i64> = Vec::new();
    let mut teacher_by_course: Vec<&db::GlobalGradeEnrollmentRow> = Vec::new();
    let mut seen_teacher_courses: Vec<i64> = Vec::new();
    let mut has_observer = false;

    for e in &active_enrolls {
        match e.r#type.as_str() {
            "StudentEnrollment" | "StudentViewEnrollment" => {
                if let Some(pos) = seen_student_courses.iter().position(|&c| c == e.course_id) {
                    student_by_course[pos] = e;
                } else {
                    seen_student_courses.push(e.course_id);
                    student_by_course.push(e);
                }
            }
            "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment" => {
                if let Some(pos) = seen_teacher_courses.iter().position(|&c| c == e.course_id) {
                    teacher_by_course[pos] = e;
                } else {
                    seen_teacher_courses.push(e.course_id);
                    teacher_by_course.push(e);
                }
            }
            "ObserverEnrollment" if e.associated_user_id.is_some() => {
                has_observer = true;
            }
            _ => {}
        }
    }
    // `GradesPresenter#observed_enrollments`: each observer enrollment's
    // `StudentEnrollment.active.where(user_id:, course_id:).first`, uniq
    let mut observed: Vec<db::GlobalGradeEnrollmentRow> = Vec::new();
    if has_observer {
        for e in active_enrolls.iter().filter(|e| e.r#type == "ObserverEnrollment") {
            let Some(student) = e.associated_user_id else { continue };
            let rows = db::active_student_enrollments_in_course(pool, student, e.course_id).await?;
            if rows.len() > 1 {
                return Err(Fallback("grades observed student with several enrollments"));
            }
            if let Some(r) = rows.into_iter().next() {
                if !observed.iter().any(|o| o.id == r.id) {
                    observed.push(r);
                }
            }
        }
    }

    let total_entries = student_by_course.len() + teacher_by_course.len() + observed.len();
    if total_entries == 1 {
        let single_cid = student_by_course
            .first()
            .copied()
            .or_else(|| teacher_by_course.first().copied())
            .or(observed.first())
            .unwrap()
            .course_id;
        let mut res = crate::redirect::found(&format!(
            "{}/courses/{single_cid}/grades",
            req.base_url()
        ));
        res.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
        res.headers_mut().insert(
            axum::http::header::PRAGMA,
            axum::http::HeaderValue::from_static("no-cache"),
        );
        return Ok(res);
    }

    // Collect grading periods for student courses (`collected_grading_periods_for_presenter`)
    let mut course_gps: HashMap<i64, CourseGradingPeriods> = HashMap::new();
    for e in student_by_course.iter().copied().chain(observed.iter()) {
        if course_gps.contains_key(&e.course_id) {
            continue;
        }
        let mut periods = gdb::active_periods(pool, gdb::PeriodsOf::Course(e.course_id), false).await?;
        let display_all = if !periods.is_empty() {
            gdb::group(pool, periods[0].grading_period_group_id)
                .await?
                .is_some_and(|g| g.display_totals_for_all_grading_periods)
        } else if let Some(grp) = gdb::term_active_group(pool, e.term_id).await? {
            periods = gdb::active_periods(pool, gdb::PeriodsOf::Group(grp.id), false).await?;
            grp.display_totals_for_all_grading_periods
        } else {
            false
        };
        if !periods.is_empty() {
            let selected_period_id = match (query_course_id, query_gp_id) {
                (Some(qcid), Some(qgpid)) if qcid == e.course_id => qgpid,
                _ => periods
                    .iter()
                    .find(|p| period_is_current(p, now))
                    .map_or(0, |p| p.id),
            };
            course_gps.insert(
                e.course_id,
                CourseGradingPeriods {
                    periods,
                    selected_period_id,
                    display_all,
                },
            );
        }
    }

    // Check restrict_quantitative_data on courses with scores
    let fenv = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let root_target = canvas_flags::Target::account(&fenv, shell.root.id).await?;
    let rqd_flag = fenv.feature_enabled(&root_target, "restrict_quantitative_data").await?;
    // `Course#restrict_quantitative_data?(@current_user)` and, where it holds,
    // `Course#score_to_grade` with `grading_standard_or_default`.
    let mut rqd_standard: HashMap<i64, canvas_db::submissions_grading::GradingStandardData> = HashMap::new();
    for e in student_by_course.iter().copied().chain(teacher_by_course.iter().copied()).chain(observed.iter()) {
        if rqd_standard.contains_key(&e.course_id) {
            continue;
        }
        let cset = Settings::parse(e.course_settings.as_deref());
        // the flag on the course's root, which is the domain root here
        let rqd = rqd_flag
            && e.course_root_account_id == shell.root.id
            && cset.truthy("restrict_quantitative_data")
            && !account_manages(pool, &fenv, &req.ctx.app.flags, e.course_account_id, me, now).await?;
        if rqd_flag && e.course_root_account_id != shell.root.id && cset.truthy("restrict_quantitative_data") {
            return Err(Fallback("grades restrict_quantitative_data other root"));
        }
        if rqd {
            let gs = db::course_grading_standard_or_default(pool, e, now)
                .await?
                .ok_or(Fallback("grades restrict_quantitative_data unparsable grading standard"))?;
            rqd_standard.insert(e.course_id, gs);
        }
    }

    // Check view_statistics right for user crumb link + grader rights for student courses
    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(shell.root.id), AccountId(shell.site_admin)],
        courses: student_by_course.iter().copied().chain(observed.iter()).map(|e| CourseId(e.course_id)).collect(),
        ..GroupScope::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    let (can_view_stats, grader_courses) = flags
        .settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            let vs = p.grants(&p.facts.users[&UserId(me)], Some(UserId(me)), "view_statistics");
            let gc: HashMap<i64, bool> = student_by_course
                .iter()
                .copied()
                .chain(observed.iter())
                .map(|e| {
                    let c = &p.facts.courses[&CourseId(e.course_id)];
                    let is_g = p.grants(c, Some(UserId(me)), "manage_grades")
                        || p.grants(c, Some(UserId(me)), "view_all_grades");
                    (e.course_id, is_g)
                })
                .collect();
            (vs, gc)
        })
        .await?;

    let email_img = assets::get()
        .map_err(Fallback)?
        .url_for("images/email.png")
        .ok_or(Fallback("email.png asset"))?;

    let mut content = String::from("<h1 class='screenreader-only'>Grades</h1>\n");
    if !student_by_course.is_empty() {
        content.push_str("<h2>Courses I&#39;m Taking</h2>\n<table class=\"course_details student_grades\">\n");
        for e in &student_by_course {
            let cset = Settings::parse(e.course_settings.as_deref());
            let hide_final = cset.truthy("hide_final_grade");
            let gp_opt = course_gps.get(&e.course_id);
            let hide_all_gp = gp_opt.is_some_and(|gp| gp.selected_period_id == 0 && !gp.display_all);
            let is_grader = grader_courses.get(&e.course_id).copied().unwrap_or(false);
            let score = if hide_final || hide_all_gp {
                None
            } else if let Some(gp) = gp_opt.filter(|gp| gp.selected_period_id != 0) {
                let sr = db::find_score_for_enrollment(pool, e.id, Some(gp.selected_period_id)).await?;
                sr.and_then(|s| {
                    if is_grader {
                        s.current_score
                    } else {
                        s.override_score.or(s.current_score)
                    }
                })
            } else if is_grader {
                e.current_score
            } else {
                e.override_score.or(e.current_score)
            };
            let grade_str = if hide_final || hide_all_gp {
                "--".to_string()
            } else if let (Some(s), Some(gs)) = (score, rqd_standard.get(&e.course_id)) {
                // `replace_dash_with_minus(course.score_to_grade(...))`
                let g = gs.score_to_grade(s);
                let g = match g.strip_suffix('-') {
                    Some(head) if !head.is_empty() => format!("{head}\u{2212}"),
                    _ => g,
                };
                html_escape(&g)
            } else if let Some(s) = score {
                format_grade_percent(s)
            } else {
                "no grade".to_string()
            };
            let cname = html_escape(e.course_name.as_deref().unwrap_or(""));
            let dropdown_html = gp_opt.map(|gp| gp_dropdown(gp, shell.shard * 10_000_000_000_000 + e.id)).unwrap_or_default();
            content.push_str(&format!(
                "  <tr>\n    <td class=\"course\"><a href=\"/courses/{}/grades/{}\">{cname}</a></td>\n    <td class=\"percent\">\n      {grade_str}\n    </td>\n    <td style=\"display: none;\"><a href=\"#\" title=\"Send a Message to the Teacher\" class=\"no-hover\"><img alt=\"Send a Message to the Teacher\" src=\"{email_img}\" /></a></td>\n    <td class=\"grading_period_dropdown\">{dropdown_html}    </td>\n  </tr>\n",
                e.course_id, e.user_id
            ));
        }
        content.push_str("</table>\n");
    }

    if !observed.is_empty() {
        content.push_str("<h2 style=\"margin-top: 20px;\">Linked Student Accounts</h2>\n<table class=\"course_details observer_grades\">\n");
        for e in &observed {
            let cset = Settings::parse(e.course_settings.as_deref());
            let gp_opt = course_gps.get(&e.course_id);
            let hidden = cset.truthy("hide_final_grade") || gp_opt.is_some_and(|gp| gp.selected_period_id == 0 && !gp.display_all);
            let is_grader = grader_courses.get(&e.course_id).copied().unwrap_or(false);
            let score = if let Some(gp) = gp_opt.filter(|gp| gp.selected_period_id != 0) {
                db::find_score_for_enrollment(pool, e.id, Some(gp.selected_period_id))
                    .await?
                    .and_then(|s| if is_grader { s.current_score } else { s.override_score.or(s.current_score) })
            } else if is_grader {
                e.current_score
            } else {
                e.override_score.or(e.current_score)
            };
            let grade_str = match (hidden, score, rqd_standard.get(&e.course_id)) {
                (true, _, _) => "--".to_string(),
                (false, Some(s), Some(gs)) => html_escape(&gs.score_to_grade(s)),
                (false, Some(s), None) => format!("{}%", ruby_float(s)),
                (false, None, _) => "no grade".to_string(),
            };
            // `User#pronouns` is nil unless the domain root `can_add_pronouns?`
            let (who, pronouns) = db::context_user_name(pool, e.user_id).await?.unwrap_or_default();
            if pronouns.is_some() && shell.root_settings.truthy("can_add_pronouns") {
                return Err(Fallback("grades observed student pronouns"));
            }
            let dropdown_html = gp_opt.map(|gp| gp_dropdown(gp, shell.shard * 10_000_000_000_000 + e.id)).unwrap_or_default();
            content.push_str(&format!(
                "  <tr>\n    <td class=\"course\"><a href=\"/courses/{}/grades/{}\">{}, {}</a></td>\n    <td class=\"percent\">\n      {grade_str}\n    </td>\n    <td style=\"display: none;\"><a href=\"#\" title=\"Send a Message to the Teacher\" class=\"no-hover\"><img alt=\"Send a Message to the Teacher\" src=\"{email_img}\" /></a></td>\n    <td class=\"grading_period_dropdown\">{dropdown_html}    </td>\n  </tr>\n",
                e.course_id,
                e.user_id,
                html_escape(&who),
                html_escape(e.course_name.as_deref().unwrap_or(""))
            ));
        }
        content.push_str("</table>\n");
    }

    if !teacher_by_course.is_empty() {
        let tcids: Vec<i64> = teacher_by_course.iter().map(|e| e.course_id).collect();
        let stats_rows = db::course_score_statistics_for_courses(pool, &tcids).await?;
        let stats: std::collections::HashMap<i64, (Option<f64>, i32)> = stats_rows
            .into_iter()
            .map(|r| (r.course_id, (r.average, r.count.unwrap_or(0))))
            .collect();
        content.push_str("<h2 style=\"margin-top: 20px;\">Courses I&#39;m Teaching</h2>\n<table class=\"course_details teacher_grades\">\n");
        for e in &teacher_by_course {
            let cname = html_escape(e.course_name.as_deref().unwrap_or(""));
            let (avg, cnt) = stats.get(&e.course_id).copied().unwrap_or((None, 0));
            let percent_html = if let Some(a) = avg {
                let label = if cnt == 1 {
                    "average for 1 student".to_string()
                } else {
                    format!("average for {cnt} students")
                };
                let shown = match rqd_standard.get(&e.course_id) {
                    Some(gs) => html_escape(&gs.score_to_grade(a)),
                    None => format!("{a:.2}%"),
                };
                format!("{shown}\n        <div style=\"font-size: 0.6em; font-weight: normal;\">{label}</div>")
            } else {
                "<span style=\"font-weight: normal; font-size: 0.9em;\">no grades</span>".to_string()
            };
            let report_html = if cnt > 0 {
                format!(
                    "<a href=\"{}/users/{me}/teacher_activity/course/{}\">Student Interactions Report</a>",
                    req.base_url(),
                    e.course_id
                )
            } else {
                String::new()
            };
            content.push_str(&format!(
                "  <tr>\n    <td class=\"course\" style=\"vertical-align: middle;\"><a href=\"/courses/{}/grades\">{cname}</a></td>\n    <td class=\"percent\">\n      {percent_html}\n    </td>\n    <td style=\"display: none;\"><a href=\"#\" title=\"Send a Message to the Teacher\" class=\"no-hover\"><img alt=\"Send a Message to the Teacher\" src=\"{email_img}\" /></a></td>\n    <td class=\"report\">\n      {report_html}\n    </td>\n  </tr>\n",
                e.course_id
            ));
        }
        content.push_str("</table>\n");
    }

    let short_name = shell.user.short_name().to_string();
    let user_crumb = if can_view_stats {
        Crumb::link(short_name, format!("{}/users/{me}", req.base_url()))
    } else {
        Crumb::text(short_name)
    };
    let mut env = Map::new();
    env.insert(
        "grades_for_student_url".into(),
        json!(format!("{}/grades_for_student", req.base_url())),
    );
    let page = Page {
        title: Some("Grades".into()),
        js_bundles: vec!["user_grades"],
        css_bundles: vec!["user_grades"],
        env,
        crumbs: vec![user_crumb, Crumb::link("Grades", "/grades")],
        content,
        right_side: Some(String::new()),
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

/// `GET /users/:user_id/messages` (`messages#index`, 11 check-suite reqs).
async fn user_messages_page(req: Req, user_id_raw: String) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let target_id = parse_local_id(&user_id_raw)?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    let scope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id)],
        ..GroupScope::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    let fenv = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let can_read_messages = flags
        .settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            p.grants(p.account(AccountId(shell.site_admin)), Some(UserId(me)), "read_messages")
        })
        .await?;
    if !can_read_messages {
        return Err(Fallback("messages#index unauthorized"));
    }

    let Some(target) = db::find_user(pool, target_id).await? else {
        return Err(Fallback("messages#index user not found"));
    };
    if req.params.get("page").is_some_and(|p| p != "1") {
        return Err(Fallback("messages#index paginated page"));
    }
    // `paginate(per_page: 20)`; `will_paginate` renders nothing for one page
    let messages = db::user_messages_page(pool, target_id, 21).await?;
    if messages.len() > 20 {
        return Err(Fallback("messages#index will_paginate"));
    }
    if messages.windows(2).any(|w| w[0].created_at == w[1].created_at) {
        return Err(Fallback("messages#index created_at ties"));
    }
    let user_name = html_escape(target.name.as_deref().unwrap_or(""));
    let mut content = format!(
        "<div id=\"messages_mount_point\" data-user-name=\"{user_name}\"></div>\n\n"
    );
    for m in &messages {
        content.push_str(&message_partial(&req, m)?);
    }
    // `get_context` makes the user the context: its crumb and `current_context`
    let target_name = target.name.clone().unwrap_or_default();
    let mut env = Map::new();
    env.insert(
        "current_context".into(),
        json!({
            "id": target_id.to_string(),
            "name": target_name,
            "type": "User",
            "url": format!("{}/users/{target_id}", req.base_url()),
        }),
    );
    let page = Page {
        title: Some("Messages".into()),
        css_bundles: vec!["messages"],
        crumbs: vec![Crumb::link(target_name.clone(), format!("/users/{target_id}")), Crumb::text("Messages")],
        instui_topnav: true,
        context_asset: Some(format!("user_{target_id}")),
        context_in_env: true,
        env,
        // course/account flags a User context never enables
        extra_features: vec![("canvas_k6_theme", json!(false)), ("lti_asset_processor_course", json!(false))],
        content,
        ..Page::default()
    };
    let _ = CourseId(0);
    page::render(&req, &shell, page).await
}

/// `GET /register` & `GET /register_from_website` (`users#new`, 8 check-suite reqs).
async fn register_from_website_page(req: Req) -> Result<Response, Fallback> {
    if req.ctx.login.is_some() {
        let mut resp = crate::redirect::found(&format!("{}/", req.base_url()));
        resp.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
        resp.headers_mut().insert(
            axum::http::header::PRAGMA,
            axum::http::HeaderValue::from_static("no-cache"),
        );
        return Ok(resp);
    }
    // `require_self_registration`: refused ones get a flash and a redirect
    let pool = req.ctx.app.db.default_pool();
    let root_id = req.ctx.domain_root_account.id;
    match db::canvas_auth_provider_self_registration(pool, root_id).await? {
        Some((true, Some(t))) if t == "all" => {}
        _ => return Err(Fallback("users#new self registration not allowed")),
    }
    let site_admin_id = canvas_db::accounts::special(pool, "site_admin").await?.map(|a| a.id);
    let fenv = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id,
        domain_root_account_id: Some(root_id),
        local: req.ctx.app.test_mode,
    };
    let root = canvas_flags::Target::account(&fenv, root_id).await?;
    if fenv.feature_enabled(&root, "login_registration_ui_identity").await? {
        return Ok(crate::redirect::found(&format!("{}/login/canvas/register", req.base_url())));
    }
    registration_form(req, root_id).await
}

/// `users/new.html.erb` on the bare layout, for nobody logged in.
async fn registration_form(req: Req, root_id: i64) -> Result<Response, Fallback> {
    let shell = Shell::load_anonymous(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    let root = canvas_db::accounts_rows::find_account(pool, root_id)
        .await?
        .ok_or(Fallback("users#new missing root account"))?;
    let settings = Settings::parse(root.settings.as_deref());
    // `recaptcha_enabled?`, `password_policy`, `fft_registration_url`
    if settings.truthy("self_registration_captcha") {
        return Err(Fallback("users#new recaptcha"));
    }
    if settings.get("password_policy").is_some() || settings.get("fft_registration_url").is_some() {
        return Err(Fallback("users#new password policy or teacher signup url"));
    }
    if canvas_db::settings::get(pool, "registration_video").await?.is_some_and(|v| !v.is_empty()) {
        return Err(Fallback("users#new registration video"));
    }
    let login_handle = match settings.str("login_handle_name").filter(|s| !s.is_empty()) {
        Some(_) => return Err(Fallback("users#new custom login handle")),
        None => {
            match canvas_db::accounts_ext_rows::first_active_auth_provider_type(pool, root_id).await?.as_deref() {
                Some(t) if t != "canvas" => "Login",
                _ => "Email",
            }
        }
    };
    // `terms_required?` saves the default terms when there are none
    let global_req = canvas_db::settings::get(pool, "terms_required").await?.is_none_or(|v| v == "true");
    let acct_req = settings.get("account_terms_required").is_none() || settings.truthy("account_terms_required");
    let now = req.ctx.clock.now_naive();
    let (terms_type, passive) =
        canvas_db::auth_rows::ensure_terms_of_service(pool, root_id, !(global_req && acct_req), now).await?;
    let setting_or = |v: Option<String>, d: &str| v.filter(|s| !s.is_empty()).unwrap_or_else(|| d.to_string());
    let tou = setting_or(canvas_db::settings::get(pool, "terms_of_use_url").await?, "/acceptable_use_policy");
    let privacy = setting_or(
        canvas_db::settings::get(pool, "privacy_policy_url").await?,
        "http://www.canvaslms.com/policies/privacy-policy",
    );
    // `default_*_storage_quota_mb`: decimal megabytes, root defaults 500/50/50
    let mb = |v: Option<i64>, d: i64| v.map_or(d, |b| b / 1_000_000);
    let mut env = Map::new();
    env.insert(
        "ACCOUNT".into(),
        json!({
            "id": root.id,
            "name": root.name,
            "parent_account_id": null,
            "root_account_id": null,
            "workflow_state": root.workflow_state,
            "uuid": root.uuid,
            "default_storage_quota_mb": mb(root.default_storage_quota, 500),
            "default_user_storage_quota_mb": mb(root.default_user_storage_quota, 50),
            "default_group_storage_quota_mb": mb(root.default_group_storage_quota, 50),
            "default_time_zone": "Etc/UTC",
            "course_template_id": root.course_template_id,
            "registration_settings": {
                "login_handle_name": login_handle,
                "require_email": settings.truthy("require_email_for_registration"),
            },
            "terms_required": !(terms_type == "no_terms" || passive),
            "terms_of_use_url": tou,
            "privacy_policy_url": privacy,
            "recaptcha_key": null,
        }),
    );
    env.insert("PASSWORD_POLICY".into(), json!({ "minimum_character_length": "8", "maximum_login_attempts": "10" }));
    let year = req.ctx.clock.now().format("%Y");
    let content = format!(
        "\n\n<div id=\"main\">\n  <div id=\"registration_header\">\n    <div class=\"registration-content\">\n      <h1><a href=\"http://www.instructure.com\">Instructure</a></h1>\n      <a id=\"registration_login\" href=\"/login\">Login</a>\n    </div>\n  </div>\n\n  <div id=\"registration_content\">\n    <div class=\"registration-content\">\n      <div id=\"registration_options\">\n        <h2>Sign up now, it's free!</h2>\n          <a href=\"#\" id=\"signup_teacher\" class=\"signup_link\" data-template=\"teacherDialog\" title=\"Teacher Signup\">I'm a Teacher</a>\n        <a href=\"#\" id=\"signup_student\" class=\"signup_link\" data-template=\"studentDialog\" title=\"Student Signup\">I'm a Student</a>\n        <a id=\"signup_parent\" class=\"signup_link\" data-template=\"newParentDialog\" data-path=\"/users\" title=\"Parent Signup\" href=\"#\">Parents sign up here</a>\n      </div>\n    </div>\n  </div>\n\n  <div id=\"registration_footer\">\n    <div class=\"registration-content\">\n      <div class=\"left\">&copy; {year} <a href=\"http://www.instructure.com\">Instructure</a></div>\n      <div class=\"right\">\n        <span href=\"#\" class=\"terms_of_service_link\" id=\"terms_of_service_link\"></span>\n        <a href=\"{}\">Privacy Policy</a>\n      </div>\n    </div>\n  </div>\n</div>\n",
        html_escape(&privacy)
    );
    let common = assets::get().map_err(Fallback)?.css_url("common", &shell.css_variant(false)).map_err(Fallback)?;
    let ctx = AccountShell::load(&req, &shell, root_id, &[]).await?;
    let page = Page {
        title: Some("Create a Canvas Account".into()),
        js_bundles: vec!["terms_of_service_modal", "registration"],
        css_bundles: vec!["registration"],
        head_before_css: format!("<link rel=\"stylesheet\" href=\"{common}\" media=\"all\" />\n  "),
        env,
        bare: true,
        content,
        ..Page::default()
    };
    page::render(&req, &shell, ctx.page(page)).await
}

/// `Time#to_s` in UTC (`Shell::load` keeps non-UTC users on Rails).
fn ruby_time_utc(t: NaiveDateTime) -> String {
    t.format("%Y-%m-%d %H:%M:%S UTC").to_string()
}

/// `messages/_message.html.erb`.
fn message_partial(req: &Req, m: &db::UserMessageRow) -> Result<String, Fallback> {
    if m.context_type.as_deref() == Some("ErrorReport") {
        return Err(Fallback("messages#index ErrorReport reply address"));
    }
    let key = req.ctx.app.encryption_keys.first().ok_or(Fallback("no encryption key"))?;
    // `IncomingMail::ReplyToAddress`: the pool is the test server's outgoing address
    let mut secure_id = canvas_core::token::hashed(&m.id.to_string(), key);
    secure_id.truncate(16);
    let address = if m.path_type.as_deref() == Some("sms") {
        String::new()
    } else {
        format!(
            "notifications+{secure_id}-{}-{}@unknowndomain.example.com",
            m.id,
            m.created_at.and_utc().timestamp()
        )
    };
    let e = |s: &Option<String>| html_escape(s.as_deref().unwrap_or(""));
    let uid = m.user_id.ok_or(Fallback("message without user"))?;
    let html_url = format!("/users/{uid}/messages/{}/html_message", m.id);
    let open_link = if m.html_body.as_deref().is_some_and(|b| !b.trim().is_empty()) {
        format!("\n                <a target=\"_blank\" class=\"icon-off small\" href=\"{html_url}\">Open in new window</a>")
    } else {
        String::new()
    };
    Ok(format!(
        r##"<div
  style="display: none;"
  class="message list-view border border-trbl"
  data-message-id="{id}"
  data-secure-id="{secure_id}"
  data-subject="{subject}"
  data-workflow-state="{state}"
>

    <div class="message-meta-data">
        <table class="ic-Table ic-Table--condensed grid">
            <tbody>
            <tr>
                <td class="td-label"><div>id</div></td>
                <td>{id}</td>
            </tr>
            <tr>
                <td class="td-label"><div>Subject</div></td>
                <td>{subject}</td>
            </tr>
            <tr>
                <td class="td-label"><div>To</div></td>
                <td class="message-to">{to}</td>
            </tr>
            <tr>
                <td class="td-label"><div>From Name</div></td>
                <td>{from_name}</td>
            </tr>
            <tr>
                <td class="td-label"><div>Reply to</div></td>
                <td><span class="message-reply">{address}</span>
                    (<a class="reply-button" href="#" role="button">Reply</a>)</td>
            </tr>
            <tr>
                <td class="td-label"><div>Created at</div></td>
                <td>{created}</td>
            </tr>
            <tr>
                <td class="td-label"><div>Sent at</div></td>
                <td>{sent}</td>
            </tr>
            <tr>
                <td class="td-label"><div>Delay for</div></td>
                <td>{delay}</td>
            </tr>
            <tr>
                <td class="td-label"><div>Path type</div></td>
                <td>{path_type}</td>
            </tr>
            <tr>
                <td class="td-label"><div>Notification Name</div></td>
                <td>{notification}</td>
            </tr>
            </tbody>
        </table>
    </div>
    <div class="message-plain">
        <pre class="message-body">{body}</pre>
    </div>
    <div class="message-html">
        <div>
            <iframe class="message-html-body" src="{html_url}" title="Message Body"></iframe>{open_link}
        </div>
    </div>
</div>
"##,
        id = m.id,
        subject = e(&m.subject),
        state = html_escape(&m.workflow_state),
        to = e(&m.to),
        from_name = e(&m.from_name),
        address = html_escape(&address),
        created = ruby_time_utc(m.created_at),
        sent = m.sent_at.map(ruby_time_utc).unwrap_or_default(),
        delay = m.delay_for.map(|d| d.to_string()).unwrap_or_default(),
        path_type = e(&m.path_type),
        notification = e(&m.notification_name),
        body = e(&m.body),
    ))
}

pub async fn teacher_activity_course(
    State(app): State<AppState>,
    Path((user_id, course_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| teacher_activity_page(req, user_id, course_id)).await
}

/// `users#teacher_activity` for `course_id` (`users/teacher_activity.html.erb`).
async fn teacher_activity_page(req: Req, raw_user: String, raw_course: String) -> Result<Response, Fallback> {
    let shell = Shell::load(&req).await?;
    let teacher_id = parse_local_id(&raw_user)?;
    let course_id = parse_local_id(&raw_course)?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let Some(teacher) = db::find_user(pool, teacher_id).await? else {
        return Err(Fallback("teacher_activity missing teacher"));
    };
    let Some(course_name) = db::active_course_name(pool, course_id).await? else {
        return Err(Fallback("teacher_activity missing course"));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(teacher_id)],
        courses: vec![CourseId(course_id)],
        ..GroupScope::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let fenv = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    let (teacher_ok, course_ok) = flags
        .settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            let c = &p.facts.courses[&CourseId(course_id)];
            (
                teacher_id == me || p.grants(&p.facts.users[&UserId(teacher_id)], Some(UserId(me)), "read_reports"),
                p.grants(c, Some(UserId(me)), "read_reports") && p.grants(c, Some(UserId(me)), "view_all_grades"),
            )
        })
        .await?;
    if !teacher_ok {
        return Err(Fallback("teacher_activity unauthorized"));
    }
    // `user_has_been_instructor?` (not deleted Teacher/TA), else a flash redirect
    let kinds = db::user_course_enrollment_kinds(pool, course_id, teacher_id).await?;
    let instructor = |k: &&(String, String, bool)| matches!(k.0.as_str(), "TeacherEnrollment" | "TaEnrollment");
    if !kinds.iter().any(|k| instructor(&k)) {
        return Err(Fallback("teacher_activity not an instructor"));
    }
    if !course_ok {
        return Err(Fallback("teacher_activity course unauthorized"));
    }
    // `apply_enrollment_visibility(.., teacher)` leaves the scope alone at
    // `:full`: every enrollment unrestricted and an instructor type
    if !kinds.iter().all(|k| matches!(k.0.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment") && !k.2) {
        return Err(Fallback("teacher_activity section-limited visibility"));
    }
    let me_instructor = me == teacher_id
        || db::user_course_enrollment_kinds(pool, course_id, me).await?.iter().any(|k| instructor(&k));

    let mut students = db::teacher_activity_students(pool, course_id).await?;
    let ids: Vec<i64> = students.iter().map(|s| s.user_id).collect();
    if ids.len() != ids.iter().collect::<std::collections::HashSet<_>>().len() {
        return Err(Fallback("teacher_activity several enrollments per student"));
    }
    // `Canvas::ICU.collate_by(...) { sortable_name }`: the `en` collator is
    // the root ICU collation with numeric ordering, Postgres' "und-u-kn-true"
    let names: Vec<String> = students.iter().map(|s| s.sortable_name.clone().unwrap_or_default()).collect();
    let rank: HashMap<String, usize> =
        db::icu_order(pool, &names).await?.into_iter().enumerate().map(|(i, v)| (v, i)).collect();
    students.sort_by_key(|s| rank[s.sortable_name.as_deref().unwrap_or("")]);
    if students.windows(2).any(|w| w[0].sortable_name.as_deref().unwrap_or("") == w[1].sortable_name.as_deref().unwrap_or("")) {
        return Err(Fallback("teacher_activity sortable_name ties"));
    }
    let last: HashMap<i64, NaiveDateTime> = db::teacher_last_interactions(pool, course_id, teacher_id, &ids).await?.into_iter().collect();
    let mut ungraded: HashMap<i64, Vec<(i64, Option<String>, Option<NaiveDateTime>)>> = HashMap::new();
    for (uid, aid, title, at) in db::ungraded_course_submissions(pool, course_id, &ids).await? {
        let list = ungraded.entry(uid).or_default();
        if list.last().is_some_and(|l| l.2 == at) {
            return Err(Fallback("teacher_activity submitted_at ties"));
        }
        list.push((aid, title, at));
    }

    let days = |t: NaiveDateTime| ((now - t).num_seconds() as f64 / 60.0 / 1440.0).abs() as i64;
    let ago = |n: i64, what: &str| match n {
        0 => format!("{what}less than 1 day ago"),
        1 => format!("{what}1 day ago"),
        n => format!("{what}{n} days ago"),
    };
    let pct = |v: Option<f64>| v.map(|v| format!("{:.1}%", (v * 10.0).round() / 10.0)).unwrap_or_default();
    let base = req.base_url();
    let mut o = String::from("\n<style type=\"text/css\" media=\"screen\">\n  a.view_full_link {\n    font-size: 85%;\n  }\n  table.report td {\n    vertical-align: top;\n  }\n</style>\n\n");
    let _ = write!(o, "<h1>Teacher Activity Report for {}</h1>\n\n", html_escape(teacher.name.as_deref().unwrap_or("")));
    let _ = write!(o, "  <h2>{}</h2>\n", html_escape(&course_name));
    if students.is_empty() {
        o.push_str("    There are no students to report on.\n");
    } else {
        o.push_str("  <table class='report sortable'>\n    <thead>\n      <tr>\n        <th>Student</th>\n        <th>Last Student Interaction</th>\n        <th>Current Score</th>\n        <th>Final Score</th>\n        <th>Ungraded Assignments</th>\n");
        if me_instructor {
            o.push_str("          <th>&nbsp;</th>\n");
        }
        o.push_str("      </tr>\n    </thead>\n    <tbody>\n");
        for (idx, st) in students.iter().enumerate() {
            let name = st.name.clone().unwrap_or_default();
            let last_s = last.get(&st.user_id).map_or_else(|| "never".to_string(), |t| ago(days(*t), ""));
            let subs = ungraded.get(&st.user_id).map(Vec::as_slice).unwrap_or(&[]);
            let min_at = subs.iter().filter_map(|s| s.2).min().unwrap_or(now + chrono::Duration::days(1));
            let _ = write!(
                o,
                "        <tr>\n          <td data-number=\"{idx}\">\n            <a href=\"{base}/courses/{course_id}/users/{}\">{}</a>\n          </td>\n          <td>\n              {last_s}\n          </td>\n          <td>{}</td>\n          <td>{}</td>\n          <td data-number=\"{}\">\n",
                st.user_id,
                html_escape(&name),
                pct(st.current_score),
                pct(st.final_score),
                min_at.and_utc().timestamp() / 3600
            );
            for (aid, title, at) in subs {
                let _ = write!(
                    o,
                    "              <a href=\"/courses/{course_id}/gradebook/speed_grader?assignment_id={aid}&amp;student_id={}\">{}</a><br/>\n              <div style=\"padding-bottom: 5px; margin-top: -2px; padding-left: 20px; font-size: 0.8em; color: #888;\">\n{}              </div>\n",
                    st.user_id,
                    html_escape(title.as_deref().unwrap_or("")),
                    at.map(|t| format!("                  {}\n", ago(days(t), "submitted "))).unwrap_or_default()
                );
            }
            o.push_str("          </td>\n");
            if me_instructor {
                let _ = write!(
                    o,
                    "          <td>\n            <a href=\"{}\" class=\"message_student_link\" title=\"Message this student\"><i class=\"icon-email\"></i></a>\n          </td>\n",
                    html_escape(&format!("/conversations?context_id=course_{course_id}&user_id={}&user_name={name}", st.user_id))
                );
            }
            o.push_str("        </tr>\n");
        }
        o.push_str("    </tbody>\n  </table>\n");
    }
    o.push_str("  <br/>\n");
    let page = Page {
        title: Some("Teacher Activity Report".into()),
        js_bundles: vec!["teacher_activity_report"],
        css_bundles: vec!["reports"],
        crumbs: vec![Crumb::text("Student Interactions Report")],
        content: o,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

/// Ruby `Float#to_s` for scores: a whole number keeps its `.0`.
fn ruby_float(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e16 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}
