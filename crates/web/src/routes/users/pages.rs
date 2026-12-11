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
    let headers = req.headers().clone();
    page::serve(app, req, move |r| content_shares_page(r, headers)).await
}

pub async fn admin_merge(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| admin_merge_page(r, user_id, headers)).await
}

pub async fn grades(State(app): State<AppState>, req: Request) -> Response {
    let cookie = req
        .headers()
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |r| {
        grades_page(r, cookie, headers, None)
    })
    .await
}

pub async fn user_grades(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let cookie = req
        .headers()
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |r| {
        grades_page(r, cookie, headers, Some(user_id))
    })
    .await
}

pub async fn user_messages(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| user_messages_page(r, user_id, headers)).await
}

/// `GET /users/:user_id/messages/:id` (`messages#show`): the index page
/// with that one message.
pub async fn user_message(
    State(app): State<AppState>,
    Path((user_id, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |r| user_messages_page_for(r, user_id, Some(id), headers)).await
}

pub async fn register_from_website(State(app): State<AppState>, req: Request) -> Response {
    page::serve(app, req, register_from_website_page).await
}

async fn content_shares_page(mut req: Req, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    if shell.fake_student() {
        return super::reject_student_view_page(&req, &shell, &headers).await;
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
        return Err(Fallback::NOT_FOUND);
    }

    let mut env = Map::new();
    env.insert("COMMON_CARTRIDGE_VIEWER_URL".into(), Value::Null);
    let l = shell.locale.as_str();
    let short_name = shell.user.short_name().to_string();
    let page = Page {
        title: Some(crate::i18n::t(l, "profile.content_shares.page_title", "Shared Content", &[])),
        css_bundles: vec!["content_shares"],
        js_bundles: vec!["content_shares"],
        env,
        crumbs: vec![
            Crumb::link(short_name, format!("/about/{}", shell.user.id)),
            Crumb::link(
                crate::i18n::t_inferred(l, "Shared Content", &[]),
                "/profile/content_shares",
            ),
        ],
        tabs: Some(nav::profile_tabs(&shell)),
        active_tab: Some("content_shares".into()),
        context_asset: Some(format!("user_{}", shell.user.id)),
        context_in_env: true,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

async fn admin_merge_page(mut req: Req, user_id_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let target_id = parse_local_id(&user_id_raw)?;
    let pool = req.ctx.app.db.default_pool();
    if db::find_user(pool, target_id).await?.is_none() {
        return Err(Fallback::NOT_FOUND);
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
        return crate::routes::groups_collab::pages::render_unauthorized_no_context(&req, &shell, &headers).await;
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
    let merge_title = crate::i18n::t_inferred(shell.locale.as_str(), "Merge Users", &[]);
    let mut page = acc_shell.page(Page {
        title: Some(merge_title.clone()),
        crumbs: vec![Crumb::text(merge_title)],
        instui_topnav: true,
        env,
        content: "<div id=\"admin_merge_mount_point\"></div>".into(),
        ..Page::default()
    });
    if let Some(first) = page.crumbs.first_mut() {
        first.url = Some(format!("{}/accounts/{root_id}", req.base_url()));
    }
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
        .map_err(crate::api::raised::db_err)
}

fn format_grade_percent_in(locale: &str, score: f64) -> String {
    let s = format_grade_percent(score);
    if locale == "en" {
        return s;
    }
    let sep = crate::i18n::t(locale, "number.format.separator", ".", &[]);
    let num = s.trim_end_matches('%').replace('.', &sep);
    crate::i18n::t(locale, "number.percentage.format.format", "%n%", &[]).replace("%n", &num)
}

/// `shared/_grading_periods_selector`.
fn gp_dropdown(locale: &str, gp: &CourseGradingPeriods, enrollment_gid: i64) -> String {
    let mut dropdown_html = String::new();
    let label = if gp.display_all {
        crate::i18n::t_inferred(locale, "All Grading Periods", &[])
    } else {
        crate::i18n::t_inferred(locale, "Select a Grading Period...", &[])
    };
    let _ = write!(
        dropdown_html,
        "\n          <select class=\"grading_periods_selector content-box\"\n  data-enrollment-id=\"{enrollment_gid}\">\n  <option\n    value=\"0\"\n    {}\n    {} >\n    {}\n  </option>\n",
        if gp.selected_period_id == 0 { "selected=selected" } else { "" },
        if gp.display_all { "" } else { "disabled=true" },
        html_escape(&label),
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
/// `users#grades`: `@user` is `User.where(id: params[:user_id]).first` (the
/// route's or the query's), else the viewer.
async fn grades_page(
    mut req: Req,
    cookie: Option<String>,
    headers: axum::http::HeaderMap,
    path_user: Option<String>,
) -> Result<Response, Fallback> {
    let raw_user = path_user.or_else(|| req.params.get("user_id").map(str::to_string));
    req.ctx.localized = true;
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
    let target = match raw_user.as_deref().filter(|s| !s.is_empty()) {
        Some(raw) => {
            let id = crate::api::paginate::ruby_to_i(raw);
            if db::find_user(pool, id).await?.is_some() {
                id
            } else {
                me
            }
        }
        None => me,
    };
    // `authorized_action(@user, @current_user, :read_grades)`
    if target != me {
        let scope = GroupScope {
            users: vec![UserId(me), UserId(target)],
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
        let allowed = PolicyFlags::new(&req.ctx.app.flags)
            .settle(&fenv, |f| {
                let p = Policy::new(&facts, f, now);
                p.grants(
                    &p.facts.users[&UserId(target)],
                    Some(UserId(me)),
                    "read_grades",
                )
            })
            .await?;
        if !allowed {
            return crate::routes::groups_collab::pages::render_unauthorized_no_context(
                &req, &shell, &headers,
            )
            .await;
        }
    }

    let all_enrolls = db::user_current_enrollments_for_grades(pool, target).await?;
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
            // `instructor?`: teachers and TAs (designers show nowhere)
            "TeacherEnrollment" | "TaEnrollment" => {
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
        users: vec![UserId(me), UserId(target)],
        accounts: vec![AccountId(shell.root.id), AccountId(shell.site_admin)],
        courses: student_by_course.iter().copied().chain(observed.iter()).map(|e| CourseId(e.course_id)).collect(),
        ..GroupScope::default()
    };
    let facts = load_groups(pool, &scope).await?;
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    let (can_view_stats, grader_courses) = flags
        .settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            let vs = p.grants(
                &p.facts.users[&UserId(target)],
                Some(UserId(me)),
                "view_statistics",
            );
            let gc: HashMap<i64, bool> = student_by_course
                .iter()
                .copied()
                .chain(observed.iter())
                .map(|e| {
                    let c = &p.facts.courses[&CourseId(e.course_id)];
                    // `course.grants_any_right?(@user, ...)`: the page's user
                    let is_g = p.grants(c, Some(UserId(target)), "manage_grades")
                        || p.grants(c, Some(UserId(target)), "view_all_grades");
                    (e.course_id, is_g)
                })
                .collect();
            (vs, gc)
        })
        .await?;

    let email_img = assets::get()
        .map_err(Fallback)?
        .url_for("images/email.png")
        .unwrap_or_else(|| "/images/email.png".to_string());

    let l = shell.locale.as_str();
    let h1 = html_escape(&crate::i18n::t(l, "users.grades.page_title", "Grades", &[]));
    let send_msg_title = html_escape(&crate::i18n::t(
        l,
        "users.grades.send_teacher_message",
        "Send a Message to the Teacher",
        &[],
    ));
    let send_msg_alt = html_escape(&crate::i18n::t_inferred(l, "Send a Message to the Teacher", &[]));
    let no_grade_lbl = html_escape(&crate::i18n::t(l, "users.grades.no_grade", "no grade", &[]));
    let mut content = format!("<h1 class='screenreader-only'>{h1}</h1>\n");
    if !student_by_course.is_empty() {
        let taking_h = html_escape(&crate::i18n::t(
            l,
            "users.grades.titles.current_student_courses",
            "Courses I'm Taking",
            &[],
        ));
        content.push_str(&format!("<h2>{taking_h}</h2>\n<table class=\"course_details student_grades\">\n"));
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
                format_grade_percent_in(l, s)
            } else {
                no_grade_lbl.clone()
            };
            let cname = html_escape(e.course_name.as_deref().unwrap_or(""));
            let dropdown_html = gp_opt.map(|gp| gp_dropdown(l, gp, shell.shard * 10_000_000_000_000 + e.id)).unwrap_or_default();
            content.push_str(&format!(
                "  <tr>\n    <td class=\"course\"><a href=\"/courses/{}/grades/{}\">{cname}</a></td>\n    <td class=\"percent\">\n      {grade_str}\n    </td>\n    <td style=\"display: none;\"><a href=\"#\" title=\"{send_msg_title}\" class=\"no-hover\"><img alt=\"{send_msg_alt}\" src=\"{email_img}\" /></a></td>\n    <td class=\"grading_period_dropdown\">{dropdown_html}    </td>\n  </tr>\n",
                e.course_id, e.user_id
            ));
        }
        content.push_str("</table>\n");
    }

    if !observed.is_empty() {
        let obs_h = html_escape(&crate::i18n::t(
            l,
            "users.grades.linked_student_accounts",
            "Linked Student Accounts",
            &[],
        ));
        content.push_str(&format!("<h2 style=\"margin-top: 20px;\">{obs_h}</h2>\n<table class=\"course_details observer_grades\">\n"));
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
                (false, None, _) => no_grade_lbl.clone(),
            };
            // `User#pronouns` is nil unless the domain root `can_add_pronouns?`
            let (who, pronouns) = db::context_user_name(pool, e.user_id).await?.unwrap_or_default();
            let who_display = match pronouns.filter(|_| shell.root_settings.truthy("can_add_pronouns")) {
                Some(p) => format!("{who} ({})", crate::i18n::pronouns(l, &p)),
                None => who,
            };
            let dropdown_html = gp_opt.map(|gp| gp_dropdown(l, gp, shell.shard * 10_000_000_000_000 + e.id)).unwrap_or_default();
            content.push_str(&format!(
                "  <tr>\n    <td class=\"course\"><a href=\"/courses/{}/grades/{}\">{}, {}</a></td>\n    <td class=\"percent\">\n      {grade_str}\n    </td>\n    <td style=\"display: none;\"><a href=\"#\" title=\"{send_msg_title}\" class=\"no-hover\"><img alt=\"{send_msg_alt}\" src=\"{email_img}\" /></a></td>\n    <td class=\"grading_period_dropdown\">{dropdown_html}    </td>\n  </tr>\n",
                e.course_id,
                e.user_id,
                html_escape(&who_display),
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
        let teaching_h = html_escape(&crate::i18n::t(
            l,
            "users.grades.current_teacher_courses",
            "Courses I'm Teaching",
            &[],
        ));
        let no_grades_lbl = html_escape(&crate::i18n::t(l, "users.grades.no_grades", "no grades", &[]));
        let report_lbl = html_escape(&crate::i18n::t(
            l,
            "users.grades.links.teacher_activity",
            "Student Interactions Report",
            &[],
        ));
        let sep = crate::i18n::t(l, "number.format.separator", ".", &[]);
        let pct_fmt = crate::i18n::t(l, "number.percentage.format.format", "%n%", &[]);
        content.push_str(&format!("<h2 style=\"margin-top: 20px;\">{teaching_h}</h2>\n<table class=\"course_details teacher_grades\">\n"));
        for e in &teacher_by_course {
            let cname = html_escape(e.course_name.as_deref().unwrap_or(""));
            let (avg, cnt) = stats.get(&e.course_id).copied().unwrap_or((None, 0));
            let percent_html = if let Some(a) = avg {
                let label = html_escape(&crate::i18n::t_count(
                    l,
                    "users.grades.average_grades",
                    "average for 1 student",
                    "average for %{count} students",
                    cnt as i64,
                    &[],
                ));
                let shown = match rqd_standard.get(&e.course_id) {
                    Some(gs) => html_escape(&gs.score_to_grade(a)),
                    None if l == "en" => format!("{a:.2}%"),
                    None => pct_fmt.replace("%n", &format!("{a:.2}").replace('.', &sep)),
                };
                format!("{shown}\n        <div style=\"font-size: 0.6em; font-weight: normal;\">{label}</div>")
            } else {
                format!("<span style=\"font-weight: normal; font-size: 0.9em;\">{no_grades_lbl}</span>")
            };
            let report_html = if cnt > 0 {
                format!(
                    "<a href=\"{}/users/{me}/teacher_activity/course/{}\">{report_lbl}</a>",
                    req.base_url(),
                    e.course_id
                )
            } else {
                String::new()
            };
            content.push_str(&format!(
                "  <tr>\n    <td class=\"course\" style=\"vertical-align: middle;\"><a href=\"/courses/{}/grades\">{cname}</a></td>\n    <td class=\"percent\">\n      {percent_html}\n    </td>\n    <td style=\"display: none;\"><a href=\"#\" title=\"{send_msg_title}\" class=\"no-hover\"><img alt=\"{send_msg_alt}\" src=\"{email_img}\" /></a></td>\n    <td class=\"report\">\n      {report_html}\n    </td>\n  </tr>\n",
                e.course_id
            ));
        }
        content.push_str("</table>\n");
    }

    let short_name = shell.user.short_name().to_string();
    let user_crumb = if can_view_stats {
        Crumb::link(short_name, format!("{}/about/{me}", req.base_url()))
    } else {
        Crumb::text(short_name)
    };
    let mut env = Map::new();
    env.insert(
        "grades_for_student_url".into(),
        json!(format!("{}/grades_for_student", req.base_url())),
    );
    let page = Page {
        title: Some(crate::i18n::t(l, "users.page_title", "Grades", &[])),
        js_bundles: vec!["user_grades"],
        css_bundles: vec!["user_grades"],
        env,
        crumbs: vec![
            user_crumb,
            Crumb::link(crate::i18n::t(l, "users.crumbs.grades", "Grades", &[]), "/grades"),
        ],
        content,
        right_side: Some(String::new()),
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

/// `GET /users/:user_id/messages` (`messages#index`, 11 check-suite reqs).
async fn user_messages_page(req: Req, user_id_raw: String, headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    user_messages_page_for(req, user_id_raw, None, headers).await
}

async fn user_messages_page_for(mut req: Req, user_id_raw: String, show: Option<String>, _headers: axum::http::HeaderMap) -> Result<Response, Fallback> {
    req.ctx.localized = true;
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
        let msg = crate::i18n::t(
            &shell.locale,
            "application.errors.permission_denied",
            "You don't have permission to access that page",
            &[],
        );
        return crate::routes::auth::session_cookie::flash_redirect(
            &req.ctx,
            &format!("{}/", req.base_url()),
            "error",
            &msg,
            false,
        );
    }

    let Some(target) = db::find_user(pool, target_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let messages = if let Some(raw) = show.as_deref() {
        // `@context.messages.find(params[:id])`
        let id = parse_local_id(raw)?;
        let Some(m) = db::user_message(pool, target_id, id).await? else {
            return Err(Fallback::NOT_FOUND);
        };
        vec![m]
    } else {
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
        messages
    };
    let l = shell.locale.as_str();
    let user_name = html_escape(target.name.as_deref().unwrap_or(""));
    let mut content = format!(
        "<div id=\"messages_mount_point\" data-user-name=\"{user_name}\"></div>\n\n"
    );
    for m in &messages {
        content.push_str(&message_partial(&req, l, m)?);
    }
    // `get_context` makes the user the context: its crumb and `current_context`
    let target_name = target.name.clone().unwrap_or_default();
    let mut env = Map::new();
    // `named_context_url(@context, :context_url)` for a User is `/users/:id`;
    // the context crumb links there too, relative
    let user_url = format!("/users/{target_id}");
    env.insert(
        "current_context".into(),
        json!({
            "id": target_id.to_string(),
            "name": target_name,
            "type": "User",
            "url": format!("{}/users/{target_id}", req.base_url()),
        }),
    );
    let msgs_title = crate::i18n::t_inferred(l, "Messages", &[]);
    let (title, crumbs) = match show.as_deref() {
        None => (msgs_title.clone(), vec![Crumb::link(target_name.clone(), user_url.clone()), Crumb::text(msgs_title)]),
        // `add_crumb t("Messages"), url_for(action: :index)` then `add_crumb params[:id]`
        Some(raw) => (
            crate::i18n::t_inferred(l, "Message", &[]),
            vec![
                Crumb::link(target_name.clone(), user_url.clone()),
                Crumb::link(msgs_title, format!("{}/users/{user_id_raw}/messages", req.base_url())),
                Crumb::text(raw.to_string()),
            ],
        ),
    };
    let page = Page {
        title: Some(title),
        css_bundles: vec!["messages"],
        crumbs,
        instui_topnav: true,
        js_env_from_view: true,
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
    // `require_self_registration`: `manage_user_logins` on the root account,
    // or `self_registration_allowed_for?(params[:user][:initial_enrollment_type])`
    if req.params.has("user") {
        return Err(Fallback("users#new user params"));
    }
    let pool = req.ctx.app.db.default_pool();
    let root_id = req.ctx.domain_root_account.id;
    let self_reg = db::canvas_auth_provider_self_registration(pool, root_id).await?;
    let allowed = matches!(&self_reg, Some((true, t)) if t.as_deref().is_none_or(|t| t == "all"));
    if req.ctx.login.is_some() {
        if !allowed {
            return Err(Fallback("users#new logged in without self registration"));
        }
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
    if !allowed {
        let locale = crate::api::locale::infer(&req.ctx, crate::api::locale::Context::Account(root_id)).await?;
        let msg = crate::i18n::t(&locale, "users.no_self_registration", "Self registration has not been enabled for this account", &[]);
        return crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &format!("{}/", req.base_url()), "error", &msg, false);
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
async fn registration_form(mut req: Req, root_id: i64) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load_anonymous(&req).await?;
    if req.ctx.login.is_none() && req.ctx.session_cookie.is_none() {
        if let Some(rc) = &req.ctx.request_context {
            rc.forget_session_id();
        }
    }
    let l = shell.locale.as_str();
    let pool = req.ctx.app.db.default_pool();
    let root = canvas_db::accounts_rows::find_account(pool, root_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let settings = Settings::parse(root.settings.as_deref());
    // `recaptcha_enabled?`
    if settings.truthy("self_registration_captcha") {
        return Err(Fallback("users#new recaptcha"));
    }
    let reg_video = canvas_db::settings::get(pool, "registration_video")
        .await?
        .filter(|v| !v.is_empty());
    let reg_video_play = if reg_video.is_some() {
        canvas_db::settings::get(pool, "registration_video_url_with_play_params")
            .await?
            .filter(|v| !v.is_empty())
    } else {
        None
    };
    let fft_url = settings
        .str("fft_registration_url")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let login_handle = match settings.str("login_handle_name").filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None => {
            match canvas_db::accounts_ext_rows::first_active_auth_provider_type(pool, root_id).await?.as_deref() {
                Some(t) if t != "canvas" => crate::i18n::t_inferred(l, "Login", &[]),
                _ => crate::i18n::t(l, "authentication_provider.default_login_handle_name", "Email", &[]),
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
    let mut pp_map = Map::new();
    pp_map.insert("minimum_character_length".into(), json!("8"));
    pp_map.insert("maximum_login_attempts".into(), json!("10"));
    if let Some(raw) = root.settings.as_deref()
        && let Ok(canvas_core::yaml::Value::Hash(entries) | canvas_core::yaml::Value::HashWithIndifferentAccess(entries)) = canvas_core::yaml::decode(raw)
        && let Some((_, pp)) = entries.iter().find(|(k, _)| matches!(k, canvas_core::yaml::Value::Symbol(s) | canvas_core::yaml::Value::Str(s) if s == "password_policy"))
        && let Ok(Value::Object(m)) = crate::api::raised::yaml_as_json(pp)
    {
        for (k, v) in m {
            pp_map.insert(k, v);
        }
    }
    env.insert("PASSWORD_POLICY".into(), Value::Object(pp_map));
    let video_html = if let Some(ref url) = reg_video {
        env.insert("REGISTRATION_VIDEO_URL".into(), json!(reg_video_play));
        format!("      <h2 id=\"registration_video\"><a href={} title=\"Play the Canvas introduction video\">Watch a Video</a></h2>\n", html_escape(url))
    } else {
        String::new()
    };
    let teacher_html = match fft_url.as_deref() {
        Some(url) => format!("          <a id=\"signup_teacher\" href={} title=\"Teacher Signup\">I'm a Teacher</a>", html_escape(url)),
        None => "          <a href=\"#\" id=\"signup_teacher\" class=\"signup_link\" data-template=\"teacherDialog\" title=\"Teacher Signup\">I'm a Teacher</a>".to_string(),
    };
    let year = req.ctx.clock.now().format("%Y");
    let parent_title = html_escape(&crate::i18n::t_inferred(l, "Parent Signup", &[]));
    let parent_link = html_escape(&crate::i18n::t_inferred(l, "Parents sign up here", &[]));
    let privacy_lbl = html_escape(&crate::i18n::t(l, "users.new.privacy_policy", "Privacy Policy", &[]));
    let content = format!(
        "\n\n<div id=\"main\">\n  <div id=\"registration_header\">\n    <div class=\"registration-content\">\n      <h1><a href=\"http://www.instructure.com\">Instructure</a></h1>\n      <a id=\"registration_login\" href=\"/login\">Login</a>\n    </div>\n  </div>\n\n  <div id=\"registration_content\">\n    <div class=\"registration-content\">\n{video_html}      <div id=\"registration_options\">\n        <h2>Sign up now, it's free!</h2>\n{teacher_html}\n        <a href=\"#\" id=\"signup_student\" class=\"signup_link\" data-template=\"studentDialog\" title=\"Student Signup\">I'm a Student</a>\n        <a id=\"signup_parent\" class=\"signup_link\" data-template=\"newParentDialog\" data-path=\"/users\" title=\"{parent_title}\" href=\"#\">{parent_link}</a>\n      </div>\n    </div>\n  </div>\n\n  <div id=\"registration_footer\">\n    <div class=\"registration-content\">\n      <div class=\"left\">&copy; {year} <a href=\"http://www.instructure.com\">Instructure</a></div>\n      <div class=\"right\">\n        <span href=\"#\" class=\"terms_of_service_link\" id=\"terms_of_service_link\"></span>\n        <a href=\"{}\">{privacy_lbl}</a>\n      </div>\n    </div>\n  </div>\n</div>\n",
        html_escape(&privacy)
    );
    let common = assets::get().map_err(Fallback)?.css_url("common", &shell.css_variant(false)).map_err(Fallback)?;
    let ctx = AccountShell::load(&req, &shell, root_id, &[]).await?;
    let page = Page {
        title: Some(crate::i18n::t(l, "users.new.create_a_canvas_account", "Create a Canvas Account", &[])),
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
fn message_partial(req: &Req, l: &str, m: &db::UserMessageRow) -> Result<String, Fallback> {
    if m.context_type.as_deref() == Some("ErrorReport") {
        return Err(Fallback("messages#index ErrorReport reply address"));
    }
    let key = &req.ctx.app.encryption_keys[0];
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
    let t = |k: &str, d: &str| html_escape(&crate::i18n::t(l, k, d, &[]));
    let id_lbl = html_escape(&crate::i18n::t_inferred(l, "id", &[]));
    let subj_lbl = t("messages.message.titles.subject", "Subject");
    let to_lbl = t("messages.message.titles.to", "To");
    let from_lbl = t("messages.message.titles.from_name", "From Name");
    let reply_to_lbl = t("messages.message.titles.reply_to", "Reply to");
    let reply_lbl = t("messages.message.actions.reply", "Reply");
    let created_lbl = t("messages.message.titles.created_at", "Created at");
    let sent_lbl = t("messages.message.titles.sent_at", "Sent at");
    let delay_lbl = t("messages.message.titles.delay_for", "Delay for");
    let path_lbl = t("messages.message.titles.path_type", "Path type");
    let notif_lbl = t("messages.message.titles.notification_name", "Notification Name");
    let body_title = html_escape(&crate::i18n::t_inferred(l, "Message Body", &[]));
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
                <td class="td-label"><div>{id_lbl}</div></td>
                <td>{id}</td>
            </tr>
            <tr>
                <td class="td-label"><div>{subj_lbl}</div></td>
                <td>{subject}</td>
            </tr>
            <tr>
                <td class="td-label"><div>{to_lbl}</div></td>
                <td class="message-to">{to}</td>
            </tr>
            <tr>
                <td class="td-label"><div>{from_lbl}</div></td>
                <td>{from_name}</td>
            </tr>
            <tr>
                <td class="td-label"><div>{reply_to_lbl}</div></td>
                <td><span class="message-reply">{address}</span>
                    (<a class="reply-button" href="#" role="button">{reply_lbl}</a>)</td>
            </tr>
            <tr>
                <td class="td-label"><div>{created_lbl}</div></td>
                <td>{created}</td>
            </tr>
            <tr>
                <td class="td-label"><div>{sent_lbl}</div></td>
                <td>{sent}</td>
            </tr>
            <tr>
                <td class="td-label"><div>{delay_lbl}</div></td>
                <td>{delay}</td>
            </tr>
            <tr>
                <td class="td-label"><div>{path_lbl}</div></td>
                <td>{path_type}</td>
            </tr>
            <tr>
                <td class="td-label"><div>{notif_lbl}</div></td>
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
            <iframe class="message-html-body" src="{html_url}" title="{body_title}"></iframe>{open_link}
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
    let headers = req.headers().clone();
    page::serve(app, req, move |req| teacher_activity_page(req, user_id, course_id, headers)).await
}

/// `course.apply_enrollment_visibility(scope, teacher)` for a teacher whose
/// visible enrollments (`section_visibilities_for`) are all instructor
/// types: `None` at `:full` (the scope as is), else the teacher's sections
/// when every one is limited to its section (`:sections`). Student view
/// rows stay either way, since an instructor visibility is an admin one.
async fn teacher_visible_sections(
    pool: &canvas_db::PgPool,
    course_id: i64,
    teacher_id: i64,
    kinds: &[(String, String, bool)],
) -> Result<Option<Vec<i64>>, Fallback> {
    let visible: Vec<&(String, String, bool)> = kinds.iter().filter(|k| !matches!(k.1.as_str(), "rejected" | "inactive")).collect();
    let instructor = |k: &&(String, String, bool)| matches!(k.0.as_str(), "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment");
    if visible.is_empty() || !visible.iter().all(instructor) {
        return Err(Fallback("teacher_activity visibility beyond instructors"));
    }
    if !visible.iter().all(|k| k.2) {
        return Ok(None);
    }
    Ok(Some(db::visibility_section_ids(pool, course_id, teacher_id).await?))
}

/// `users#teacher_activity` for `course_id` (`users/teacher_activity.html.erb`).
async fn teacher_activity_page(
    mut req: Req,
    raw_user: String,
    raw_course: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let teacher_id = parse_local_id(&raw_user)?;
    let course_id = parse_local_id(&raw_course)?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let Some(teacher) = db::find_user(pool, teacher_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let Some(course_name) = db::active_course_name(pool, course_id).await? else {
        return Err(Fallback::NOT_FOUND);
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
        // `authorized_action`; nothing set `@context`
        return crate::routes::groups_collab::pages::render_unauthorized_no_context(&req, &shell, &headers).await;
    }
    // `user_has_been_instructor?` (not deleted Teacher/TA), else a flash redirect
    let kinds = db::user_course_enrollment_kinds(pool, course_id, teacher_id).await?;
    let instructor = |k: &&(String, String, bool)| matches!(k.0.as_str(), "TeacherEnrollment" | "TaEnrollment");
    if !kinds.iter().any(|k| instructor(&k)) {
        let msg = crate::i18n::t(&shell.locale, "users.errors.user_not_teacher", "That user is not a teacher in this course", &[]);
        let target = crate::redirect::back_or(&headers, &req.base_url(), format!("{}/", req.base_url()))
            .ok_or(Fallback("teacher_activity referer"))?;
        return crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &target, "error", &msg, true);
    }
    if !course_ok {
        return crate::routes::groups_collab::pages::render_unauthorized_no_context(&req, &shell, &headers).await;
    }
    let sections = teacher_visible_sections(pool, course_id, teacher_id, &kinds).await?;
    let me_instructor = me == teacher_id
        || db::user_course_enrollment_kinds(pool, course_id, me).await?.iter().any(|k| instructor(&k));

    let mut students = db::teacher_activity_students(pool, course_id).await?;
    if let Some(sections) = sections {
        let ids: Vec<i64> = students.iter().map(|s| s.enrollment_id).collect();
        let by_id: HashMap<i64, i64> = db::enrollment_section_ids(pool, &ids).await?.into_iter().collect();
        students.retain(|s| by_id.get(&s.enrollment_id).is_some_and(|sec| sections.contains(sec)));
    }
    let order: HashMap<i64, usize> = db::all_student_enrollment_ids_rails_order(pool, course_id)
        .await?
        .into_iter()
        .enumerate()
        .map(|(i, id)| (id, i))
        .collect();
    students.sort_by_key(|s| order.get(&s.enrollment_id).copied().unwrap_or(usize::MAX));
    let report = teacher_activity_report(pool, course_id, teacher_id, students).await?;
    let l = shell.locale.as_str();
    let mut o = String::from("\n<style type=\"text/css\" media=\"screen\">\n  a.view_full_link {\n    font-size: 85%;\n  }\n  table.report td {\n    vertical-align: top;\n  }\n</style>\n\n");
    let h1 = crate::i18n::t(
        l,
        "users.teacher_activity.headings.teacher_activity",
        "Teacher Activity Report for %{teacher}",
        &[("teacher", teacher.name.as_deref().unwrap_or(""))],
    );
    let _ = write!(o, "<h1>{}</h1>\n\n", html_escape(&h1));
    let base = req.base_url();
    teacher_activity_course_html(&mut o, l, now, &base, course_id, &course_name, me_instructor, &report, None);
    let page = Page {
        title: Some(crate::i18n::t(l, "users.teacher_activity.title", "Teacher Activity Report", &[])),
        js_bundles: vec!["teacher_activity_report"],
        css_bundles: vec!["reports"],
        js_env_from_view: true,
        crumbs: vec![Crumb::text(crate::i18n::t(
            l,
            "users.teacher_activity.crumbs.interaction_report",
            "Student Interactions Report",
            &[],
        ))],
        content: o,
        ..Page::default()
    };
    page::render(&req, &shell, page).await
}

/// `teacher_activity_report(teacher, course, enrollments)`: students in
/// sortable_name order, last interactions and ungraded submissions.
async fn teacher_activity_report(
    pool: &canvas_db::PgPool,
    course_id: i64,
    teacher_id: i64,
    students: Vec<db::TeacherActivityStudent>,
) -> Result<TaReport, Fallback> {
    let ids: Vec<i64> = students.iter().map(|s| s.user_id).collect();
    // `data[e.user.id] = ...` in enrollment order: a user keeps the first
    // one's place and the last one's enrollment
    let mut deduped: Vec<db::TeacherActivityStudent> = Vec::with_capacity(students.len());
    for st in students {
        match deduped.iter_mut().find(|d| d.user_id == st.user_id) {
            Some(d) => *d = st,
            None => deduped.push(st),
        }
    }
    let mut students = deduped;
    // `Canvas::ICU.collate_by(...) { sortable_name }`: the `en` collator is
    // the root ICU collation with numeric ordering, Postgres' "und-u-kn-true".
    // `sort { }` is glibc's merge sort, stable: equal names keep their order.
    let names: Vec<String> = students.iter().map(|s| s.sortable_name.clone().unwrap_or_default()).collect();
    let rank: HashMap<String, usize> =
        db::icu_order(pool, &names).await?.into_iter().enumerate().map(|(i, v)| (v, i)).collect();
    students.sort_by_key(|s| rank[s.sortable_name.as_deref().unwrap_or("")]);
    let last: HashMap<i64, NaiveDateTime> = db::teacher_last_interactions(pool, course_id, teacher_id, &ids).await?.into_iter().collect();
    let mut ungraded: HashMap<i64, Vec<(i64, Option<String>, Option<NaiveDateTime>)>> = HashMap::new();
    for (uid, aid, title, at) in db::ungraded_course_submissions(pool, course_id, &ids).await? {
        let list = ungraded.entry(uid).or_default();
        if list.last().is_some_and(|l| l.2 == at) {
            return Err(Fallback("teacher_activity submitted_at ties"));
        }
        list.push((aid, title, at));
    }

    Ok(TaReport { students, last, ungraded })
}

struct TaReport {
    students: Vec<db::TeacherActivityStudent>,
    last: HashMap<i64, NaiveDateTime>,
    ungraded: HashMap<i64, Vec<(i64, Option<String>, Option<NaiveDateTime>)>>,
}

/// One course block of `users/teacher_activity.html.erb`.
#[allow(clippy::too_many_arguments)]
fn teacher_activity_course_html(
    o: &mut String,
    l: &str,
    now: NaiveDateTime,
    base: &str,
    course_id: i64,
    course_name: &str,
    me_instructor: bool,
    r: &TaReport,
    full_link_teacher: Option<i64>,
) {
    let (students, last, ungraded) = (&r.students, &r.last, &r.ungraded);
    let dir_left = crate::i18n::direction(l, "left");
    let days = |t: NaiveDateTime| ((now - t).num_seconds() as f64 / 60.0 / 1440.0).abs() as i64;
    let ago = |n: i64, key: &str, zero_d: &str, one_d: &str, other_d: &str| {
        if n == 0 {
            crate::i18n::t(l, &format!("users.teacher_activity.{key}.zero"), zero_d, &[])
        } else {
            crate::i18n::t_count(l, &format!("users.teacher_activity.{key}"), one_d, other_d, n, &[])
        }
    };
    let sep = crate::i18n::t(l, "number.format.separator", ".", &[]);
    let pct_fmt = crate::i18n::t(l, "number.percentage.format.format", "%n%", &[]);
    let pct = |v: Option<f64>| {
        v.map(|v| {
            let s = format!("{:.1}", (v * 10.0).round() / 10.0);
            if l == "en" {
                format!("{s}%")
            } else {
                pct_fmt.replace("%n", &s.replace('.', &sep))
            }
        })
        .unwrap_or_default()
    };
    let _ = write!(*o, "  <h2>{}</h2>\n", html_escape(course_name));
    if students.is_empty() {
        let no_stu = html_escape(&crate::i18n::t(
            l,
            "users.teacher_activity.no_students",
            "There are no students to report on.",
            &[],
        ));
        let _ = writeln!(o, "    {no_stu}");
    } else {
        let h_stu = html_escape(&crate::i18n::t(l, "users.teacher_activity.headings.student_name", "Student", &[]));
        let h_last = html_escape(&crate::i18n::t(
            l,
            "users.teacher_activity.headings.last_interaction",
            "Last Student Interaction",
            &[],
        ));
        let h_cur = html_escape(&crate::i18n::t(l, "users.teacher_activity.headings.current_score", "Current Score", &[]));
        let h_fin = html_escape(&crate::i18n::t(l, "users.teacher_activity.headings.final_score", "Final Score", &[]));
        let h_ung = html_escape(&crate::i18n::t(
            l,
            "users.teacher_activity.headings.ungraded",
            "Ungraded Assignments",
            &[],
        ));
        let _ = write!(
            o,
            "  <table class='report sortable'>\n    <thead>\n      <tr>\n        <th>{h_stu}</th>\n        <th>{h_last}</th>\n        <th>{h_cur}</th>\n        <th>{h_fin}</th>\n        <th>{h_ung}</th>\n"
        );
        if me_instructor {
            o.push_str("          <th>&nbsp;</th>\n");
        }
        o.push_str("      </tr>\n    </thead>\n    <tbody>\n");
        let never_lbl = html_escape(&crate::i18n::t(l, "users.teacher_activity.last_time_never", "never", &[]));
        let msg_stu_title = html_escape(&crate::i18n::t(
            l,
            "users.teacher_activity.message_student",
            "Message this student",
            &[],
        ));
        for (idx, st) in students.iter().enumerate() {
            let name = st.name.clone().unwrap_or_default();
            let last_s = last.get(&st.user_id).map_or_else(
                || never_lbl.clone(),
                |t| html_escape(&ago(days(*t), "last_time", "less than 1 day ago", "1 day ago", "%{count} days ago")),
            );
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
                    "              <a href=\"/courses/{course_id}/gradebook/speed_grader?assignment_id={aid}&amp;student_id={}\">{}</a><br/>\n              <div style=\"padding-bottom: 5px; margin-top: -2px; padding-{dir_left}: 20px; font-size: 0.8em; color: #888;\">\n{}              </div>\n",
                    st.user_id,
                    html_escape(title.as_deref().unwrap_or("")),
                    at.map(|t| {
                        format!(
                            "                  {}\n",
                            html_escape(&ago(
                                days(t),
                                "submitted_time",
                                "submitted less than 1 day ago",
                                "submitted 1 day ago",
                                "submitted %{count} days ago"
                            ))
                        )
                    })
                    .unwrap_or_default()
                );
            }
            o.push_str("          </td>\n");
            if me_instructor {
                let _ = write!(
                    o,
                    "          <td>\n            <a href=\"{}\" class=\"message_student_link\" title=\"{msg_stu_title}\"><i class=\"icon-email\"></i></a>\n          </td>\n",
                    html_escape(&format!("/conversations?context_id=course_{course_id}&user_id={}&user_name={name}", st.user_id))
                );
            }
            o.push_str("        </tr>\n");
        }
        o.push_str("    </tbody>\n  </table>\n");
    }
    if let Some(t) = full_link_teacher {
        let link = crate::i18n::t(
            l,
            "users.teacher_activity.links.view_full_course",
            "View the full Student Interaction Report for %{course}",
            &[("course", course_name)],
        );
        let _ = write!(
            o,
            "    <div>\n      <a class=\"view_full_link\" href=\"{base}/users/{t}/teacher_activity/course/{course_id}\">{}</a>\n    </div>\n",
            html_escape(&link)
        );
    }
    o.push_str("  <br/>\n");
}

pub async fn teacher_activity_student(
    State(app): State<AppState>,
    Path((user_id, student_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| teacher_activity_student_page(req, user_id, student_id, headers)).await
}

/// `users#teacher_activity` for `student_id`: one block per active
/// student enrollment in a course the teacher has taught and the viewer
/// may report on.
async fn teacher_activity_student_page(
    mut req: Req,
    raw_user: String,
    raw_student: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    req.ctx.localized = true;
    let shell = Shell::load(&req).await?;
    let teacher_id = parse_local_id(&raw_user)?;
    let student_id = parse_local_id(&raw_student)?;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let Some(teacher) = db::find_user(pool, teacher_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let teacher_ok = teacher_id == me || {
        let scope = GroupScope { users: vec![UserId(me), UserId(teacher_id)], ..GroupScope::default() };
        let facts = load_groups(pool, &scope).await?;
        let fenv = canvas_flags::Env {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(shell.site_admin),
            domain_root_account_id: Some(shell.root.id),
            local: req.ctx.app.test_mode,
        };
        PolicyFlags::new(&req.ctx.app.flags)
            .settle(&fenv, |f| {
                let p = Policy::new(&facts, f, now);
                p.grants(&p.facts.users[&UserId(teacher_id)], Some(UserId(me)), "read_reports")
            })
            .await?
    };
    if !teacher_ok {
        // `authorized_action`; nothing set `@context`
        return crate::routes::groups_collab::pages::render_unauthorized_no_context(&req, &shell, &headers).await;
    }
    if db::find_user(pool, student_id).await?.is_none() {
        return Err(Fallback::NOT_FOUND);
    }
    let enrollments = db::active_student_enrollment_courses(pool, student_id).await?;
    let course_ids: Vec<i64> = enrollments.iter().map(|e| e.1).collect();
    if course_ids.len() != course_ids.iter().collect::<std::collections::HashSet<_>>().len() {
        return Err(Fallback("teacher_activity several enrollments per course"));
    }
    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: course_ids.iter().map(|c| CourseId(*c)).collect(),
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
    let course_ok: Vec<Option<bool>> = PolicyFlags::new(&req.ctx.app.flags)
        .settle(&fenv, |f| {
            let p = Policy::new(&facts, f, now);
            course_ids
                .iter()
                .map(|cid| {
                    p.facts.courses.get(&CourseId(*cid)).map(|c| {
                        p.grants(c, Some(UserId(me)), "read_reports") && p.grants(c, Some(UserId(me)), "view_all_grades")
                    })
                })
                .collect()
        })
        .await?;
    let l = shell.locale.as_str();
    let base = req.base_url();
    let mut o = String::from("\n<style type=\"text/css\" media=\"screen\">\n  a.view_full_link {\n    font-size: 85%;\n  }\n  table.report td {\n    vertical-align: top;\n  }\n</style>\n\n");
    let h1 = crate::i18n::t(
        l,
        "users.teacher_activity.headings.teacher_activity",
        "Teacher Activity Report for %{teacher}",
        &[("teacher", teacher.name.as_deref().unwrap_or(""))],
    );
    let _ = write!(o, "<h1>{}</h1>\n\n", html_escape(&h1));
    let mut any = false;
    let instructor = |k: &(String, String, bool)| matches!(k.0.as_str(), "TeacherEnrollment" | "TaEnrollment");
    for ((enrollment_id, course_id), ok) in enrollments.iter().zip(course_ok) {
        let Some(ok) = ok else {
            return Err(Fallback::NOT_FOUND);
        };
        let kinds = db::user_course_enrollment_kinds(pool, *course_id, teacher_id).await?;
        if !kinds.iter().any(instructor) || !ok {
            continue;
        }
        // `apply_enrollment_visibility(...).where(id: enrollment).first`
        if let Some(sections) = teacher_visible_sections(pool, *course_id, teacher_id, &kinds).await? {
            let sec = db::enrollment_section_ids(pool, &[*enrollment_id]).await?.first().map(|r| r.1);
            if !sec.is_some_and(|s| sections.contains(&s)) {
                continue;
            }
        }
        let Some((course_name, st)) = db::teacher_activity_enrollment(pool, *enrollment_id).await? else {
            return Err(Fallback::NOT_FOUND);
        };
        let me_instructor =
            me == teacher_id || db::user_course_enrollment_kinds(pool, *course_id, me).await?.iter().any(instructor);
        let report = teacher_activity_report(pool, *course_id, teacher_id, vec![st]).await?;
        teacher_activity_course_html(&mut o, l, now, &base, *course_id, &course_name, me_instructor, &report, Some(teacher_id));
        any = true;
    }
    if !any {
        let msg = crate::i18n::t(l, "users.errors.no_teacher_courses", "There are no courses shared between this teacher and student", &[]);
        let target = crate::redirect::back_or(&headers, &req.base_url(), format!("{}/", req.base_url()))
            .ok_or(Fallback("teacher_activity referer"))?;
        return crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &target, "error", &msg, true);
    }
    let page = Page {
        title: Some(crate::i18n::t(l, "users.teacher_activity.title", "Teacher Activity Report", &[])),
        js_bundles: vec!["teacher_activity_report"],
        css_bundles: vec!["reports"],
        js_env_from_view: true,
        crumbs: vec![Crumb::text(crate::i18n::t(
            l,
            "users.teacher_activity.crumbs.interaction_report",
            "Student Interactions Report",
            &[],
        ))],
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
