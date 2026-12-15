//! HTML page handlers for route group `assignments`:
//! - `GET /courses/:course_id/assignments/:assignment_id/moderate` (`assignments#show_moderate`)
//! - `GET /courses/:course_id/assignments/:assignment_id/peer_reviews` (`assignments#peer_reviews`)
//! - `GET /courses/:course_id/assignments/:id` (`assignments#show`)
//! - `GET /courses/:course_id/assignments/new` (`assignments#new`)
//! - `GET /courses/:course_id/assignments/:id/edit` (`assignments#edit`)
//! - `GET /courses/:course_id/assignments/syllabus` (`assignments#syllabus`)
//! - `GET /courses/:course_id/assignments/:assignment_id/rubric` (`assignments#rubric`)

use crate::page::error_pages::ErrorAt;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use axum::extract::{Path, Request, State};
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64_STD;
use canvas_db::assignments_store as store;
use canvas_db::feature_flags::ContextRef;
use canvas_db::files_store;
use canvas_db::outcomes_rubrics_rows as ordb;
use canvas_db::outcomes_rubrics_writes as orw;
use canvas_db::page_env_store as penv;
use canvas_db::serializer_assignment_rows as adb;
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::assignment::{AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::assignment_group::AssignmentGroupArgs;
use canvas_serializers::{Unported, View};
use chrono::{Datelike, NaiveDateTime, Timelike};
use minijinja::{Environment, context};
use serde_json::{Map, Value, json};
use yaml_rust2::Yaml;

mod similarity;
mod tool_page;

use super::{jwt_encryption_key, parse_id, random_uuid_v4};
use crate::AppState;
use crate::api::Fallback;
use crate::page::env_helpers::{
    ConditionalReleaseOpts, ContextActionSource, account_inherited_bool, insert_context_action_source,
    insert_tutorial_js_env, course_date_range_json, course_inherited_bool,
    insert_conditional_release_js_env, section_list_json,
};
use crate::page::rce::{RceContext, RceInputs, ToolContext, external_tools_display_hashes, insert_rce_js_env};
use crate::page::{self, CourseShell, Crumb, LoadOpts, Page, Req, Shell, assets};
use crate::policy_flags::PolicyFlags;

const SHOW_RIGHTS: &[&'static str] = &[
    "read",
    "read_as_admin",
    "manage_assignments_add",
    "manage_assignments_edit",
    "manage_assignments_delete",
    "manage_grades",
    "read_grades",
    "view_all_grades",
    "select_final_grade",
    "participate_as_student",
    "read_syllabus",
    "manage_tags_add",
    "manage_tags_manage",
    "manage_tags_delete",
    "manage_files_add",
    "manage_files_edit",
    "manage_grading_schemes",
    "set_grading_scheme",
    "manage_outcomes",
    "manage_rubrics",
    "manage_groups_add",
    "manage_groups_manage",
    "direct_share",
    "use_student_view",
    // `GradingPeriod#as_json_with_user_permissions`
    "manage",
    // `enrollment_visibility_level_for`
    "read_roster",
    "manage_students",
    "allow_course_admin_actions",
];

const SYLLABUS_RIGHTS: &[&'static str] = &[
    "read_announcements",
    "read",
    "read_syllabus",
    "read_as_admin",
    "use_student_view",
    "manage",
    "manage_files_add",
    "manage_files_edit",
    "manage_course_content_add",
    "manage_course_content_edit",
    "manage_course_content_delete",
];

const DEFAULT_GRADING_SCHEME: &[(&str, f64)] = &[
    ("A", 0.94),
    ("A-", 0.9),
    ("B+", 0.87),
    ("B", 0.84),
    ("B-", 0.8),
    ("C+", 0.77),
    ("C", 0.74),
    ("C-", 0.7),
    ("D+", 0.67),
    ("D", 0.64),
    ("D-", 0.61),
    ("F", 0.0),
];

fn templates() -> &'static Environment<'static> {
    static ENV: OnceLock<Environment<'static>> = OnceLock::new();
    ENV.get_or_init(|| {
        let mut e = Environment::new();
        // Match Rails ERB::Util.html_escape: escape & < > " ' (as &#39;), never `/`
        e.set_formatter(|out, state, value| {
            if matches!(state.auto_escape(), minijinja::AutoEscape::Html) && !value.is_safe() {
                let s = value.to_string();
                let mut escaped = String::with_capacity(s.len());
                for ch in s.chars() {
                    match ch {
                        '&' => escaped.push_str("&amp;"),
                        '<' => escaped.push_str("&lt;"),
                        '>' => escaped.push_str("&gt;"),
                        '"' => escaped.push_str("&quot;"),
                        '\'' => escaped.push_str("&#39;"),
                        _ => escaped.push(ch),
                    }
                }
                out.write_str(&escaped)?;
            } else {
                minijinja::escape_formatter(out, state, value)?;
            }
            Ok(())
        });
        e.add_function("t", crate::page::layout::template_t);
        e.add_function("label", crate::page::layout::template_label);
        e.add_function("t_html", crate::page::layout::template_t_html);
        e.add_template("edit.html", include_str!("../../../templates/assignments/edit.html"))
            .expect("edit.html template");
        e.add_template(
            "show_teacher.html",
            include_str!("../../../templates/assignments/show_teacher.html"),
        )
        .expect("show_teacher.html template");
        e.add_template(
            "submit_assignment.html",
            include_str!("../../../templates/assignments/submit_assignment.html"),
        )
        .expect("submit_assignment.html template");
        e.add_template(
            "student_overview.html",
            include_str!("../../../templates/assignments/student_overview.html"),
        )
        .expect("student_overview.html template");
        e.add_template(
            "show_student.html",
            include_str!("../../../templates/assignments/show_student.html"),
        )
        .expect("show_student.html template");
        e.add_template(
            "submission_sidebar.html",
            include_str!("../../../templates/assignments/submission_sidebar.html"),
        )
        .expect("submission_sidebar.html template");
        e.add_template(
            "show_sidebar.html",
            include_str!("../../../templates/assignments/show_sidebar.html"),
        )
        .expect("show_sidebar.html template");
        e.add_template("syllabus.html", include_str!("../../../templates/assignments/syllabus.html"))
            .expect("syllabus.html template");
        e.add_template(
            "syllabus_right_side.html",
            include_str!("../../../templates/assignments/syllabus_right_side.html"),
        )
        .expect("syllabus_right_side.html template");
        e.add_template(
            "rubrics_component.html",
            include_str!("../../../templates/assignments/rubrics_component.html"),
        )
        .expect("rubrics_component.html template");
        e.add_template(
            "rubric_full.html",
            include_str!("../../../templates/assignments/rubric_full.html"),
        )
        .expect("rubric_full.html template");
        e.add_template(
            "assignment_rubric_dialog.html",
            include_str!("../../../templates/assignments/assignment_rubric_dialog.html"),
        )
        .expect("assignment_rubric_dialog.html template");
        e.add_template(
            "rubric_dialog.html",
            include_str!("../../../templates/assignments/rubric_dialog.html"),
        )
        .expect("rubric_dialog.html template");
        e.add_template(
            "rubric_criterion_dialog.html",
            include_str!("../../../templates/assignments/rubric_criterion_dialog.html"),
        )
        .expect("rubric_criterion_dialog.html template");
        e.add_template(
            "rubric_empty.html",
            include_str!("../../../templates/assignments/rubric_empty.html"),
        )
        .expect("rubric_empty.html template");
        e.add_template(
            "peer_reviews.html",
            include_str!("../../../templates/assignments/peer_reviews.html"),
        )
        .expect("peer_reviews.html template");
        e.add_template(
            "peer_review_assignment.html",
            include_str!("../../../templates/assignments/peer_review_assignment.html"),
        )
        .expect("peer_review_assignment.html template");
        e.add_template(
            "peer_reviews_sidebar.html",
            include_str!("../../../templates/assignments/peer_reviews_sidebar.html"),
        )
        .expect("peer_reviews_sidebar.html template");
        e
    })
}

/// A template [`templates`] registers: every name is added there with an
/// `expect`, so the lookup can't fail.
fn template(name: &str) -> minijinja::Template<'static, 'static> {
    templates().get_template(name).expect("registered in templates()")
}

/// `rescue_action_in_public` for a `RecordNotFound` after `get_context`: `render_rescue_action`
/// clears the crumbs, writes `session[:last_error_id]` (nil: no `ErrorReport` for a 404) and
/// renders `shared/errors/404_message` in the course layout.
async fn record_not_found_page(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    headers: &axum::http::HeaderMap,
    // `show_student_view_button?`: the action is in `STUDENT_VIEW_PAGES`
    student_view_button: Option<String>,
) -> Result<Response, Fallback> {
    use crate::page::error_pages::{NotFound, render_not_found};
    let nf = NotFound {
        layout: Some(Box::new(move |p| ctx.page(Page { student_view_button, ..p }))),
        active_tab: Some("assignments"),
        ..NotFound::default()
    };
    render_not_found(req, Some(shell), headers, nf).await
}

/// AssignmentsController#setup_active_tab runs even for a missing or
/// unauthorized assignment. All three New Quizzes checks must hold.
async fn editor_tab(req: &Req, shell: &Shell, ctx: &CourseShell) -> Result<&'static str, Fallback> {
    if req.params.has("quiz_lti") {
        let env = flag_env(req, shell);
        let root = Target::existing(&env, ContextRef::Account(ctx.course.root_account_id)).await?;
        let course = Target::existing(&env, ContextRef::Course(ctx.course.id)).await?;
        if env.feature_enabled(&root, "newquizzes_on_quiz_page").await?
            && env.feature_enabled(&course, "quizzes_next").await?
        {
            let pool = req.ctx.app.db.default_pool();
            let ids: Vec<_> = canvas_db::lti_rows::account_chain(pool, ctx.course.account_id)
                .await?
                .into_iter()
                .map(|a| a.id)
                .collect();
            if store::course_quiz_lti_tool(pool, ctx.course.id, &ids).await?.is_some() {
                return Ok("quizzes");
            }
        }
    }
    Ok("assignments")
}

/// `add_crumb_on_new_quizzes`, the crumbs both `new` and `edit` add before
/// the enhanced edit page returns.
async fn new_quizzes_crumbs(
    req: &Req,
    shell: &Shell,
    root_target: &Target,
    tab: &str,
    course_id: i64,
    new_quiz: bool,
) -> Result<Vec<Crumb>, Fallback> {
    let l = &shell.locale;
    let quiz_tab = tab == "quizzes";
    let instui_nav = flag_env(req, shell).feature_enabled(root_target, "instui_nav").await?;
    let mut crumbs = vec![Crumb::link(
        if quiz_tab {
            crate::i18n::t(l, "crumbs.quizzes", "Quizzes", &[])
        } else {
            crate::i18n::t(l, "crumbs.assignments", "Assignments", &[])
        },
        format!("/courses/{course_id}/{tab}"),
    )];
    if new_quiz {
        let text = match (instui_nav, quiz_tab) {
            (false, _) => "Create new",
            (true, true) => "Create Quiz",
            (true, false) => "Create New Assignment",
        };
        crumbs.push(Crumb::text(crate::i18n::t_inferred(l, text, &[])));
    }
    Ok(crumbs)
}

/// [`record_not_found_page`] for `edit`, which runs `rce_js_env` before its
/// `find` (`ctx` loaded with `manage_files_add` and `manage_files_edit`).
async fn edit_not_found_page(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    headers: &axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    use crate::page::error_pages::{NotFound, render_not_found};
    let tab = editor_tab(req, shell, &ctx).await?;
    let env = crate::routes::discussions::pages::rce_env_for_course(req, shell, &ctx, ctx.course.id).await?;
    let nf = NotFound {
        layout: Some(Box::new(move |p| ctx.page(p))),
        active_tab: Some(tab),
        env,
    };
    render_not_found(req, Some(shell), headers, nf).await
}

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

pub async fn show_moderate(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| show_moderate_inner(req, course, assignment, headers)).await
}

pub async fn peer_reviews(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| peer_reviews_inner(req, course, assignment, headers)).await
}

pub async fn show_assignment(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| show_assignment_inner(req, course, id, headers, false)).await
}

pub(super) async fn show_assignment_borderless(
    req: Req,
    raw_course: String,
    raw_asg: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    show_assignment_inner(req, raw_course, raw_asg, headers, true).await
}

pub async fn new_assignment(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let req = Request::from_parts(parts, body);
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        new_assignment_inner(req, course, headers, facts)
    })
    .await
}

pub async fn edit_assignment(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let req = Request::from_parts(parts, body);
    crate::routes::auth::login_redirect::serve_user(app, req, move |req| {
        edit_assignment_inner(req, course, id, headers, facts)
    })
    .await
}

pub async fn syllabus(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    page::serve(app, Request::from_parts(parts, body), move |req| {
        syllabus_inner(req, course, headers, facts)
    }).await
}

pub async fn rubric(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    page::serve(app, req, move |req| rubric_inner(req, course, assignment, headers)).await
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn flag_env<'a>(req: &'a Req, shell: &Shell) -> FlagEnv<'a> {
    FlagEnv {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    }
}

fn emoji_deny_list(chain: &[penv::AccountSettingRow]) -> Value {
    let Some(root) = chain.first() else {
        return Value::Null;
    };
    let s = Settings::parse(root.settings.as_deref());
    match s.get("emoji_deny_list") {
        Some(Yaml::Array(items)) => Value::Array(
            items
                .iter()
                .filter_map(|v| match v {
                    Yaml::String(x) => Some(Value::String(x.clone())),
                    _ => None,
                })
                .collect(),
        ),
        Some(Yaml::String(x)) => Value::String(x.clone()),
        _ => Value::Null,
    }
}

async fn assignment_perm(
    req: &Req,
    shell: &Shell,
    course_id: i64,
    assignment_id: i64,
    right: &str,
) -> Result<bool, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let fenv = flag_env(req, shell);
    let gscope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(shell.site_admin), AccountId(shell.root.id)],
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &gscope).await?;
    load_coursework(
        pool,
        &mut facts,
        &CourseworkScope {
            assignments: vec![assignment_id],
            ..Default::default()
        },
    )
    .await?;
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let granted = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            facts
                .coursework
                .assignments
                .get(&assignment_id)
                .is_some_and(|a| p.grants(a, Some(UserId(me)), right))
        })
        .await?;
    Ok(granted)
}

/// Assignment#read and the overridden lock NewQuizzesController checks
/// before a student starts or resumes an attempt.
pub(crate) async fn native_assignment_allowed(
    req: &Req, shell: &Shell, course_id: i64, assignment_id: i64, taking: bool,
) -> Result<bool, Fallback> {
    if !assignment_perm(req, shell, course_id, assignment_id, "read").await? {
        return Ok(false);
    }
    if !taking {
        return Ok(true);
    }
    let pool = req.ctx.app.db.default_pool();
    let viewer = Some(shell.user.id);
    let now = req.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: vec![assignment_id],
        viewer,
        ..Default::default()
    };
    let mut rows = AssignmentRows::load(pool, &need, shell.root.id, now).await?;
    let (mut scope, coursework) = rows.policy_scopes(viewer, shell.root.id);
    scope.accounts.push(AccountId(shell.site_admin));
    let mut facts = load_groups(pool, &scope).await?;
    load_coursework(pool, &mut facts, &coursework).await?;
    let encryption_key = page_encryption_key(req)?;
    let jwt_key = jwt_encryption_key()?;
    let mut flags = PolicyFlags::new(&req.ctx.app.flags);
    loop {
        let lock = flags.settle(&flag_env(req, shell), |features| {
            let p = Policy::new(&facts, features, now);
            let view = View { p: &p, rows: &rows.base, viewer, domain_root: shell.root.id, origin: &shell.base_url };
            let av = AssignmentView { view: &view, rows: &rows, encryption_key, jwt_key };
            let Some(row) = rows.assignments.get(&assignment_id) else { return Ok(false) };
            av.assignment_lock_info_unchecked(row).map(|l| l.is_none())
        }).await?;
        match lock {
            Err(Unported(crate::routes::modules::progression::GATED_LOCK)) if rows.module_tag_locks.is_none() => {
                rows.module_tag_locks = Some(crate::routes::modules::progression::assignment_gated_locks(
                    &req.ctx, course_id, shell.user.id, &rows, assignment_id,
                ).await?);
            }
            result => return Ok(result?),
        }
    }
}

pub(crate) async fn native_return_url(
    req: &Req, shell: &Shell, course_id: i64, referer: Option<&str>,
) -> Result<Option<String>, Fallback> {
    let env = flag_env(req, shell);
    let target = Target::load(&env, ContextRef::Account(shell.root.id)).await?.ok_or(Fallback::NOT_FOUND)?;
    tool_page::quiz_return_url(shell, &env, &target, course_id, referer).await
}

pub(super) async fn account_allows_right(
    req: &Req,
    shell: &Shell,
    account_id: i64,
    right: &str,
) -> Result<bool, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();
    let fenv = flag_env(req, shell);
    let gscope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(account_id), AccountId(shell.site_admin), AccountId(shell.root.id)],
        ..Default::default()
    };
    let facts = load_groups(pool, &gscope).await?;
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let granted = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            p.grants(p.account(AccountId(account_id)), Some(UserId(me)), right)
        })
        .await?;
    Ok(granted)
}

// ---------------------------------------------------------------------------
// 1. `assignments#show_moderate` (`GET /courses/:id/assignments/:asg_id/moderate`)
// ---------------------------------------------------------------------------

async fn show_moderate_inner(
    req: Req,
    raw_course: String,
    raw_asg: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_asg)?;
    let course_id = parse_id(&raw_course, "course_id")?;
    let asg_id = parse_id(&raw_asg, "assignment_id")?;
    let shell = Shell::load_k5(&req).await?;
    let ctx = CourseShell::load_k5(&req, &shell, course_id, SHOW_RIGHTS).await?;

    let pool = req.ctx.app.db.default_pool();
    // `@context.assignments.find` raises `RecordNotFound`
    let Some(asg) = store::find_assignment_for_page(pool, course_id, asg_id).await? else {
        return record_not_found_page(&req, &shell, ctx, &headers, None).await;
    };
    if !asg.moderated_grading || asg.workflow_state != "published" {
        // `raise ActiveRecord::RecordNotFound`
        return record_not_found_page(&req, &shell, ctx, &headers, None).await;
    }

    let me = shell.user.id;
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let acct_select_final =
        account_allows_right(&req, &shell, course_env.account_id, "select_final_grade").await?;
    let permits_moderation = asg.final_grader_id == Some(me) || acct_select_final;
    if !permits_moderation {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts { env: Map::new(), active_tab: Some("assignments"), ..Default::default() },
        )
        .await;
    }

    let grades_published = !asg.moderated_grading || asg.grades_published_at.is_some();
    let can_manage_or_view = ctx.can("manage_grades") || ctx.can("view_all_grades");
    let can_view_grader_identities = if !can_manage_or_view {
        false
    } else if !(asg.moderated_grading && !grades_published) {
        true
    } else if asg.final_grader_id == Some(me) {
        asg.grader_names_visible_to_final_grader
    } else if acct_select_final {
        true
    } else if !asg.grader_comments_visible_to_graders {
        false
    } else {
        !asg.graders_anonymous_to_graders
    };

    let anonymize_students = asg.anonymous_grading && !grades_published;
    let can_view_student_identities = !anonymize_students && can_manage_or_view;

    let all_graders = store::moderation_graders_for_assignment(pool, asg.id).await?;
    let anon_by_uid: HashMap<i64, String> = all_graders
        .iter()
        .map(|g| (g.user_id, g.anonymous_id.clone()))
        .collect();

    let (current_grader_id, final_grader_id): (Value, Value) = if can_view_grader_identities {
        (
            json!(me),
            asg.final_grader_id.map_or(Value::Null, |id| json!(id)),
        )
    } else {
        (
            anon_by_uid
                .get(&me)
                .map_or(Value::Null, |a| Value::String(a.clone())),
            asg.final_grader_id
                .and_then(|id| anon_by_uid.get(&id))
                .map_or(Value::Null, |a| Value::String(a.clone())),
        )
    };

    let active_instructors: HashSet<i64> = store::active_instructor_user_ids(pool, course_id)
        .await?
        .into_iter()
        .collect();
    let active_anon_ids: HashSet<String> = active_instructors
        .iter()
        .filter_map(|uid| anon_by_uid.get(uid).cloned())
        .collect();

    let mut graders_json: Vec<Value> = Vec::new();
    for g in &all_graders {
        if !g.slot_taken {
            continue;
        }
        if asg.final_grader_id == Some(g.user_id) {
            continue;
        }
        if can_view_grader_identities {
            graders_json.push(json!({
                "id": g.id,
                "user_id": g.user_id,
                "grader_name": g.user_short_name,
                "grader_selectable": active_instructors.contains(&g.user_id),
            }));
        } else {
            graders_json.push(json!({
                "id": g.id,
                "anonymous_id": g.anonymous_id,
                "grader_selectable": active_anon_ids.contains(&g.anonymous_id),
            }));
        }
    }

    let final_grader_val = match asg.final_grader_id {
        Some(fid) => json!({
            "grader_id": final_grader_id,
            "id": fid,
        }),
        None => Value::Null,
    };

    let title = asg.title.clone().unwrap_or_default();
    let mut env = Map::new();
    env.insert(
        "ASSIGNMENT".into(),
        json!({
            "course_id": course_id,
            "grades_published": grades_published,
            "id": asg.id,
            "muted": asg.muted,
            "title": title,
        }),
    );
    env.insert(
        "CURRENT_USER".into(),
        json!({
            "can_view_grader_identities": can_view_grader_identities,
            "can_view_student_identities": can_view_student_identities,
            "grader_id": current_grader_id,
            "id": me,
        }),
    );
    env.insert("FINAL_GRADER".into(), final_grader_val);
    env.insert("GRADERS".into(), Value::Array(graders_json));

    let page = ctx.page_k5_mode(
        &shell,
        Page {
            title: Some(title.clone()),
            js_bundles: vec!["assignment_grade_summary"],
            css_bundles: vec!["assignment_grade_summary"],
            env,
            crumbs: vec![
                Crumb::link(
                    "Assignments",
                    format!("/courses/{course_id}/assignments"),
                ),
                Crumb::link(
                    title,
                    format!("{}/courses/{course_id}/assignments/{}", shell.base_url, asg.id),
                ),
                Crumb::text("Moderate"),
            ],
            active_tab: Some("assignments".into()),
            context_in_env: true,
            content: String::new(),
            ..Page::default()
        },
    );
    page::render(&req, &shell, page).await
}

// ---------------------------------------------------------------------------
// 2. `assignments#peer_reviews` (`GET /courses/:id/assignments/:asg_id/peer_reviews`)
// ---------------------------------------------------------------------------

async fn peer_reviews_inner(
    req: Req,
    raw_course: String,
    raw_asg: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_asg)?;
    let course_id = parse_id(&raw_course, "course_id")?;
    let asg_id = parse_id(&raw_asg, "assignment_id")?;
    let shell = Shell::load_k5(&req).await?;
    let pool = req.ctx.app.db.default_pool();
    // no `authorized_action` before this redirect, and nothing rendered: the
    // course's nav (and its badge counts) never loads
    if canvas_db::courses_rows::course_by_id(pool, course_id).await?.is_some_and(|c| c.workflow_state != "deleted")
        && let Some(a) = store::find_assignment_for_page(pool, course_id, asg_id).await?
        && a.workflow_state != "deleted"
        && !a.peer_reviews
    {
        let loc = format!("{}/courses/{course_id}/assignments/{}", shell.base_url, a.id);
        return Ok(crate::routes::auth::login_redirect::no_cache(crate::redirect::found(&loc)));
    }
    let ctx = CourseShell::load_k5(&req, &shell, course_id, SHOW_RIGHTS).await?;

    // `@context.assignments.active.find` raises `RecordNotFound`
    let asg = match store::find_assignment_for_page(pool, course_id, asg_id).await? {
        Some(a) if a.workflow_state != "deleted" => a,
        _ => return record_not_found_page(&req, &shell, ctx, &headers, None).await,
    };

    if !asg.peer_reviews {
        let loc = format!("{}/courses/{course_id}/assignments/{}", shell.base_url, asg.id);
        return Ok(crate::routes::auth::login_redirect::no_cache(crate::redirect::found(&loc)));
    }

    let fenv = flag_env(&req, &shell);
    let course_target = Target::existing(&fenv, ContextRef::Course(course_id))
        .await?;
    let pr_alloc = fenv
        .feature_enabled(&course_target, "peer_review_allocation_and_grading")
        .await?;
    let a2_student = fenv
        .feature_enabled(&course_target, "assignments_2_student")
        .await?;
    let has_pr_sub = store::peer_review_sub_for_parent(pool, asg.id)
        .await?
        .is_some();

    let me = shell.user.id;
    let is_admin = ctx.can("read_as_admin");
    let is_student_enrolled = store::user_has_active_student_enrollment(pool, course_id, me).await?;
    let a2_param_ok = req
        .params
        .get("assignments_2")
        .map_or(true, |v| !matches!(v.to_ascii_lowercase().as_str(), "false" | "0" | "f" | "no"));

    // Check `render_a2_peer_review_student_view?`
    if a2_student && pr_alloc && has_pr_sub && a2_param_ok && (!is_admin || is_student_enrolled) {
        let a2_obs = resolve_a2_observer(pool, &shell, course_id, me, &headers).await?;
        if a2_obs.student_to_view.is_none() {
            let loc = format!("{}/courses/{course_id}/assignments/{}", shell.base_url, asg.id);
            let mut res = redirect_with_flash(
                &req,
                &headers,
                &loc,
                "notice",
                "No student is being observed.",
            )?;
            if let Some(cookie) = a2_obs.delete_obs_cookie {
                res.headers_mut().append(axum::http::header::SET_COOKIE, cookie);
            }
            return Ok(res);
        }
        let emojis_enabled = fenv
            .feature_enabled(&course_target, "submission_comment_emojis")
            .await?;
        let course_env = penv::course_env(pool, course_id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        let root_target = Target::existing(&fenv, ContextRef::Account(course_env.root_account_id))
            .await?;
        let instui_nav = fenv.feature_enabled(&root_target, "instui_nav").await?;
        let rqd = store::course_restrict_quantitative_data(pool, course_id, course_env.account_id)
            .await?;

        let mut env = Map::new();
        env.insert("ASSIGNMENT_ID".into(), json!(asg.id));
        env.insert("EMOJIS_ENABLED".into(), json!(emojis_enabled));
        env.insert("restrict_quantitative_data".into(), json!(rqd && !is_admin));

        let title = asg.title.clone().unwrap_or_default();
        let mut crumbs = vec![Crumb::link(
            "Assignments",
            format!("/courses/{course_id}/assignments"),
        )];
        if instui_nav {
            crumbs.push(Crumb::link(
                title.clone(),
                format!("{}/courses/{course_id}/assignments/{}", shell.base_url, asg.id),
            ));
            crumbs.push(Crumb::text("Peer Reviews"));
        }

        let page = ctx.page_k5_mode(
            &shell,
            Page {
                title: Some(format!("{title} Peer Review")),
                js_bundles: vec!["assignments_peer_reviews_student"],
                css_bundles: vec!["assignments_2_student"],
                env,
                body_classes: vec!["full-width"],
                crumbs,
                active_tab: Some("assignments".into()),
                context_in_env: true,
                content: String::new(),
                ..Page::default()
            },
        );
        let mut res = page::render(&req, &shell, page).await?;
        if let Some(cookie) = a2_obs.delete_obs_cookie {
            res.headers_mut().append(axum::http::header::SET_COOKIE, cookie);
        }
        return Ok(res);
    }

    if pr_alloc && has_pr_sub {
        let can_grade = assignment_perm(&req, &shell, course_id, asg.id, "grade").await?;
        if can_grade && !is_student_enrolled {
            let loc = format!(
                "{}/courses/{course_id}/assignments/{}?open_allocation_tray=true",
                shell.base_url, asg.id
            );
            return Ok(crate::redirect::found(&loc));
        }
        let content = concat!(
            "<div id=\"unauthorized_message\" class=\"ic-Error-page\">\n",
            "      <img class=\"ic-Error-img\" role=\"presentation\" alt=\"\" aria-hidden=\"true\" src=\"/images/401_permissions.svg\">\n",
            "        <h1>Access Denied</h1>\n",
            "      <p>Please contact your Canvas Administrator, as one or more of the following feature options is not enabled to view this Peer Review Assignment:</p>\n",
            "        <ul>\n",
            "            <li>Peer Review Allocation and Grading</li>\n",
            "            <li>Assignment Enhancements - Student</li>\n",
            "            <li>Enhanced Rubrics</li>\n",
            "            <li>Performance and Usability Upgrades for SpeedGrader</li>\n",
            "        </ul>\n",
            "</div>\n",
        )
        .to_string();
        let mut page = ctx.page(Page {
            title: Some("Unauthorized".into()),
            body_classes: vec!["full-width"],
            active_tab: Some("assignments".into()),
            context_in_env: true,
            content,
            ..Page::default()
        });
        page.tabs = None;
        let mut res = page::render(&req, &shell, page).await?;
        *res.status_mut() = axum::http::StatusCode::UNAUTHORIZED;
        return Ok(res);
    }

    peer_reviews_classic(&req, &shell, ctx, &fenv, course_id, &asg, &headers).await
}

/// `conditional_release_js_env(@assignment, includes: :rule)` on `#show`:
/// `assignment` (when unlocked for the viewer), `course_id`, `stats_url`, and
/// `rule`, the active rule `rule_triggered_by` finds for this assignment.
#[allow(clippy::too_many_arguments)]
pub(in crate::routes) async fn insert_show_conditional_release_env(
    env: &mut Map<String, Value>,
    pool: &canvas_db::PgPool,
    course_env: &penv::CourseEnvRow,
    account_chain: &[penv::AccountSettingRow],
    account_ids: &[i64],
    course_grading_standard_id: Option<i64>,
    a_row: &adb::Assignment,
    asg_id: i64,
    unlocked: bool,
    now: NaiveDateTime,
) -> Result<bool, Fallback> {
    insert_conditional_release_js_env(
        env,
        pool,
        course_env,
        account_chain,
        true,
        &ConditionalReleaseOpts {
            active_rules_at: Some(now),
            can_read_or_manage_assignments: true,
        },
    )
    .await?;
    let Some(Value::Object(mut cyoe)) = env.remove("CONDITIONAL_RELEASE_ENV") else {
        return Ok(false);
    };
    let rules = cyoe.shift_remove("active_rules");
    let rule = rules
        .as_ref()
        .and_then(Value::as_array)
        .and_then(|rs| {
            rs.iter().find(|r| {
                let t = r.get("trigger_assignment_id");
                t.and_then(Value::as_i64) == Some(asg_id)
                    || t.and_then(Value::as_str) == Some(asg_id.to_string().as_str())
            })
        })
        .cloned()
        .unwrap_or(Value::Null);
    let mut m = Map::new();
    if unlocked {
        let scheme = assignment_grading_scheme_map(
            pool,
            course_env.id,
            course_grading_standard_id,
            a_row.grading_standard_id,
            account_ids,
            now,
        )
        .await?;
        m.insert("assignment".into(), cr_assignment_attributes(asg_id, a_row, scheme));
    }
    m.extend(cyoe);
    let triggers = !rule.is_null();
    m.insert("rule".into(), rule);
    env.insert("CONDITIONAL_RELEASE_ENV".into(), Value::Object(m));
    Ok(triggers)
}

/// The `filter_speed_grader_by_student_group?` part of `assignments#show`:
/// `env[:group_categories]` (eligible categories with their groups) and the
/// user's saved `selected_student_group_id`.
async fn student_group_filter_env(
    req: &Req,
    shell: &Shell,
    ctx: &CourseShell,
    course_id: i64,
    root_account_id: i64,
    group_category_id: Option<i64>,
) -> Result<(Value, Option<Value>), Fallback> {
    use canvas_db::groups_collab_store as gdb;
    use canvas_serializers::Rows;
    use canvas_serializers::group::{GroupNeed, GroupRows, group_category_json};
    let pool = req.ctx.app.db.default_pool();
    let me: Option<i64> = (!shell.anonymous).then_some(shell.user.id);
    let can_view_tags = ["manage_tags_add", "manage_tags_manage", "manage_tags_delete"]
        .iter()
        .any(|r| ctx.can(r));
    // `active_combined_group_and_differentiation_tag_categories` or `group_categories.active`
    let mut cats =
        gdb::list_context_group_categories(pool, "Course", course_id, (!can_view_tags).then_some(false)).await?;
    if let Some(gc) = group_category_id {
        cats.retain(|c| c.id == gc);
    }
    let need = GroupNeed {
        categories: cats.clone(),
        include_category_groups: true,
        viewer: me,
        ..Default::default()
    };
    let gr = GroupRows::load(pool, &need).await?;
    let rows = Rows::load(pool, &gr.serializer_need(None), shell.root.id).await?;
    let mut scope = gr.policy_scope(me, shell.root.id);
    let r_scope = rows.policy_scope(me, shell.root.id);
    scope.users.extend(r_scope.users);
    scope.accounts.extend(r_scope.accounts);
    scope.accounts.push(AccountId(shell.site_admin));
    scope.accounts.push(AccountId(root_account_id));
    scope.courses.extend(r_scope.courses);
    let facts = load_groups(pool, &scope).await?;
    let fenv = flag_env(req, shell);
    let now = req.ctx.clock.now_naive();
    let origin = req.base_url();
    let includes = vec!["groups".to_string()];
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let list = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            let v = View { p: &p, rows: &rows, viewer: me, domain_root: shell.root.id, origin: &origin };
            cats.iter()
                .map(|c| group_category_json(&v, &gr, c.id, &includes, now).map(Value::Object))
                .collect::<Result<Vec<Value>, Unported>>()
        })
        .await??;

    // `get_preference(:gradebook_settings, @context.global_id).dig("filter_rows_by", "student_group_id")`,
    // kept when it names an active group of an eligible category
    let selected = if let Some(uid) = me {
        let shard = canvas_db::default_shard_id(pool).await?;
        let settings = crate::routes::gradebook::get_gradebook_settings_map(
            pool,
            uid,
            &crate::routes::gradebook::PrefSubKey::Int(crate::routes::gradebook::global_id(shard, course_id)),
        )
        .await?;
        settings
            .get("filter_rows_by")
            .and_then(|f| f.get("student_group_id"))
            .filter(|v| !v.is_null() && v.as_str() != Some(""))
            .cloned()
            .filter(|v| {
                let as_id = v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()));
                as_id.is_some_and(|gid| gr.category_groups.values().flatten().any(|g| *g == gid))
            })
    } else {
        None
    };
    Ok((Value::Array(list), selected))
}

/// `AssignmentsController#set_default_tool_env!`: the root account's default
/// assignment tool, when it has both a url and a name.
pub(super) fn default_tool_env(root_settings: &Settings) -> Vec<(&'static str, Value)> {
    let val = |k: &str| match root_settings.get(k) {
        Some(Yaml::String(s)) => Value::String(s.clone()),
        Some(Yaml::Boolean(b)) => Value::Bool(*b),
        Some(Yaml::Integer(i)) => json!(i),
        _ => Value::Null,
    };
    let (url, name) = (val("default_assignment_tool_url"), val("default_assignment_tool_name"));
    // `root_account_settings[:url] && [:name]`: present and not false
    let truthy = |v: &Value| !matches!(v, Value::Null | Value::Bool(false));
    if !truthy(&url) || !truthy(&name) {
        return vec![];
    }
    vec![
        ("DEFAULT_ASSIGNMENT_TOOL_URL", url),
        ("DEFAULT_ASSIGNMENT_TOOL_NAME", name),
        ("DEFAULT_ASSIGNMENT_TOOL_BUTTON_TEXT", val("default_assignment_tool_button_text")),
        ("DEFAULT_ASSIGNMENT_TOOL_INFO_MESSAGE", val("default_assignment_tool_info_message")),
    ]
}

/// `ConditionalRelease::Service.assignment_attributes`, for callers that already
/// ruled out a non-default grading standard.
fn cr_assignment_attributes(id: i64, a: &adb::Assignment, grading_scheme: Map<String, Value>) -> Value {
    json!({
        "id": id,
        "title": a.title,
        "description": a.description,
        "points_possible": a.points_possible,
        "grading_type": a.grading_type,
        "submission_types": a.submission_types,
        "grading_scheme": Value::Object(grading_scheme),
    })
}

/// `flash.now[:notice] = "Assignment successfully submitted." if params[:submitted]`
fn show_flash_now(req: &Req, locale: &str) -> Vec<(&'static str, String)> {
    if req.params.has("submitted") {
        vec![("notice", crate::i18n::t(locale, "assignments.assignment_submit_success", "Assignment successfully submitted.", &[]))]
    } else {
        vec![]
    }
}

/// `flash[key] = msg; redirect_to loc`: the flash rides in the session cookie.
fn redirect_with_flash(
    req: &Req,
    headers: &axum::http::HeaderMap,
    loc: &str,
    flash_key: &str,
    msg: &str,
) -> Result<Response, Fallback> {
    let cookie = session_flash_cookie(req, headers, flash_key, msg);
    let mut res = crate::routes::modules::redirect_302(loc, true)?;
    res.headers_mut().append(axum::http::header::SET_COOKIE, cookie);
    Ok(res)
}

fn session_flash_cookie(
    req: &Req,
    headers: &axum::http::HeaderMap,
    flash_key: &str,
    msg: &str,
) -> axum::http::HeaderValue {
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
    sess.to_set_cookie(key, now)
}

async fn rewrite_assignment_description(
    req: &Req,
    shell: &Shell,
    fenv: &canvas_flags::Env<'_>,
    root_target: &Target,
    course_id: i64,
    asg_id: i64,
    desc_raw: &str,
    viewer: Option<i64>,
    with_location: bool,
) -> Result<String, Fallback> {
    if desc_raw.trim().is_empty() {
        return Ok(String::new());
    }
    if syllabus_body_is_plain(desc_raw) {
        return Ok(desc_raw.to_string());
    }
    let faa = with_location && fenv.feature_enabled(root_target, "file_association_access").await?;
    let loc = format!("assignment_{asg_id}");
    let c = crate::user_content::Content {
        ctx_type: "Course",
        ctx_id: course_id,
        media_ctx: None,
        location: faa.then_some(loc.as_str()),
        viewer,
        is_public: false,
    };
    let ureq = crate::user_content::Req { ctx: &req.ctx, origin: &shell.base_url, no_verifiers: false };
    crate::user_content::rewrite_html(&ureq, desc_raw, &c).await
}

struct A2ObserverState {
    observer_options: Value,
    student_to_view: Option<i64>,
    active_enrollment: Option<store::ContextEnrollmentInfo>,
    is_observer: bool,
    is_student_ctx: bool,
    delete_obs_cookie: Option<axum::http::HeaderValue>,
}

async fn resolve_a2_observer(
    pool: &canvas_db::PgPool,
    shell: &Shell,
    course_id: i64,
    me: i64,
    headers: &axum::http::HeaderMap,
) -> Result<A2ObserverState, Fallback> {
    // `ObserverEnrollmentsHelper#observed_users(@current_user, session, @context.id)`
    let (has_own, mut obs_rows) = canvas_db::k5_rows::observed_users_for_course(pool, me, course_id).await?;
    if obs_rows.len() > 1 {
        obs_rows.sort_by(|a, b| {
            let ka = canvas_core::icu_collation::collation_key(a.1.as_deref().unwrap_or(""));
            let kb = canvas_core::icu_collation::collation_key(b.1.as_deref().unwrap_or(""));
            ka.cmp(&kb).then_with(|| a.0.cmp(&b.0))
        });
    }
    let mut uids: Vec<i64> = Vec::with_capacity(obs_rows.len() + usize::from(has_own));
    if has_own {
        uids.push(me);
    }
    for (uid, _) in &obs_rows {
        if !uids.contains(uid) {
            uids.push(*uid);
        }
    }
    let rows = store::observed_user_rows(pool, &uids).await?;
    let by_id: HashMap<i64, &store::ObservedUserRow> = rows.iter().map(|r| (r.id, r)).collect();
    let users_json: Vec<Value> = uids
        .iter()
        .filter_map(|uid| by_id.get(uid))
        .map(|u| {
            let name = u.name.as_deref().unwrap_or("");
            json!({
                "id": u.id.to_string(),
                "name": name,
                "created_at": u.created_at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
                "sortable_name": u.sortable_name.as_deref().unwrap_or(name),
                "short_name": u.short_name.as_deref().unwrap_or(name),
            })
        })
        .collect();

    let cookie_name = format!("k5_observed_user_for_{me}");
    let cookie_hdr = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
    let cookie_val = cookie_hdr.and_then(|hdr| {
        hdr.split(';').find_map(|part| {
            let (k, v) = part.trim().split_once('=')?;
            (k.trim() == cookie_name).then_some(v.trim())
        })
    });
    let selected = cookie_val
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|id| uids.contains(id))
        .or_else(|| uids.first().copied());
    let delete_obs_cookie = if cookie_val.is_some() && selected.is_some() && selected == uids.first().copied() {
        axum::http::HeaderValue::from_str(&format!(
            "{cookie_name}=; path=/; max-age=0; expires=Thu, 01 Jan 1970 00:00:00 GMT"
        ))
        .ok()
    } else {
        None
    };

    let ctx_enr = store::context_enrollment_info(pool, course_id, me).await?;
    let is_observer = ctx_enr.as_ref().is_some_and(|e| e.enrollment_type == "ObserverEnrollment");
    let is_student_ctx = ctx_enr
        .as_ref()
        .is_some_and(|e| matches!(e.enrollment_type.as_str(), "StudentEnrollment" | "StudentViewEnrollment"));
    let (student_to_view, active_enrollment) = if is_observer {
        if let Some(sel_id) = selected {
            match store::active_or_pending_observer_enrollment_for(pool, course_id, me, sel_id).await? {
                Some(enr) => (Some(sel_id), Some(enr)),
                None => (None, None),
            }
        } else {
            (None, None)
        }
    } else {
        (Some(me), ctx_enr)
    };

    let can_add_observee = store::observer_has_active_observation_link(pool, me).await?;
    let observer_options = json!({
        "OBSERVED_USERS_LIST": users_json,
        "CAN_ADD_OBSERVEE": can_add_observee,
    });
    let _ = shell;
    Ok(A2ObserverState {
        observer_options,
        student_to_view,
        active_enrollment,
        is_observer,
        is_student_ctx,
        delete_obs_cookie,
    })
}

/// `AbstractAssignment#enrollment_active_for_assignment?(user)`
async fn enrollment_active_for_assignment(
    pool: &canvas_db::PgPool,
    course_id: i64,
    asg_id: i64,
    a_row: &adb::Assignment,
    rows: &AssignmentRows,
    student_id: i64,
) -> Result<bool, Fallback> {
    let active_sections = store::user_active_student_section_ids(pool, course_id, student_id).await?;
    if active_sections.is_empty() {
        return Ok(false);
    }
    let module_ids = store::assignment_context_module_ids(pool, asg_id).await?;
    let mod_ovs = if module_ids.is_empty() {
        vec![]
    } else {
        store::active_overrides_for_object_with_modules(pool, "assignment_id", asg_id, &module_ids).await?
    };
    let mut all_ovs: Vec<(Option<String>, Option<i64>, i64)> = Vec::new();
    if !module_ids.is_empty() {
        for o in &mod_ovs {
            all_ovs.push((o.set_type.clone(), o.set_id, o.id));
        }
    } else {
        for o in &rows.overrides {
            if o.assignment_id == Some(asg_id) && o.workflow_state == "active" {
                all_ovs.push((o.set_type.clone(), o.set_id, o.id));
            }
        }
    }
    if all_ovs.is_empty() {
        return Ok(true);
    }
    if !a_row.only_visible_to_overrides || all_ovs.iter().any(|(st, _, _)| st.as_deref() == Some("Course")) {
        return Ok(true);
    }
    // Check ADHOC, Group, CourseSection in priority order
    let adhoc_ids: Vec<i64> = all_ovs.iter().filter(|(st, _, _)| st.as_deref() == Some("ADHOC")).map(|(_, _, id)| *id).collect();
    if !adhoc_ids.is_empty() {
        let pairs = store::override_list_adhoc_students(pool, &adhoc_ids, course_id).await?;
        if pairs.iter().any(|(_, u)| *u == student_id) {
            return Ok(true);
        }
    }
    let group_ids: Vec<i64> = all_ovs.iter().filter(|(st, _, _)| st.as_deref() == Some("Group")).filter_map(|(_, sid, _)| *sid).collect();
    if !group_ids.is_empty() && store::user_in_any_group(pool, &group_ids, student_id).await? {
        return Ok(true);
    }
    for (st, sid, _) in &all_ovs {
        if st.as_deref() == Some("CourseSection") && sid.is_some_and(|s| active_sections.contains(&s)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The classic `assignments/peer_reviews.html.erb` page.
async fn peer_reviews_classic(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    fenv: &canvas_flags::Env<'_>,
    course_id: i64,
    asg: &store::AssignmentPageRow,
    headers: &axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    use canvas_db::gradebook_rows as gdb;
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    if !assignment_perm(req, shell, course_id, asg.id, "grade").await? {
        let mut env = Map::new();
        env.insert("ASSIGNMENT_ID".into(), json!(asg.id));
        env.insert("COURSE_ID".into(), json!(course_id));
        return crate::routes::discussions::pages::render_course_unauthorized(
            req,
            shell,
            ctx,
            headers,
            crate::routes::discussions::pages::CourseUnauthOpts { env, active_tab: Some("assignments"), ..Default::default() },
        )
        .await;
    }
    let search_term = req.params.get("search_term").filter(|v| !v.is_empty());
    let selected_option = req.params.get("selected_option");
    let page_no: i64 = match req.params.get("page") {
        None => 1,
        Some(v) => {
            let n = crate::api::paginate::ruby_to_i128(v);
            if n < 1 || n > i64::MAX as i128 {
                use crate::page::error_pages::{NotFound, render_not_found};
                let mut env = Map::new();
                env.insert("ASSIGNMENT_ID".into(), json!(asg.id));
                env.insert("COURSE_ID".into(), json!(course_id));
                let nf = NotFound { layout: Some(Box::new(move |p| ctx.page(p))), active_tab: Some("assignments"), env };
                return render_not_found(req, Some(shell), headers, nf).await;
            }
            n as i64
        }
    };
    let meta = store::peer_reviews_page_meta(pool, asg.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;

    // `students_visible_to(@current_user)`: `apply_enrollment_visibility`
    let vis_rows = gdb::user_course_visibilities(pool, course_id, me).await?;
    let has_admin = ["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"]
        .iter()
        .any(|r| ctx.can(r));
    let vis = gdb::EnrollmentVisibilityFilter::from_rights(me, &vis_rows, ctx.can("read_roster"), has_admin);
    let all_students = if vis.none {
        vec![]
    } else {
        store::peer_review_students(
            pool,
            course_id,
            asg.id,
            vis.section_ids.as_deref(),
            vis.restricted_user_ids.as_deref(),
        )
        .await?
    };
    let subs = store::peer_review_submissions(pool, asg.id).await?;
    let sub_ids: Vec<i64> = subs.iter().map(|s| s.id).collect();
    let requests = store::assigned_assessments_for_active_users(pool, course_id, &sub_ids).await?;

    let clean_ws = |s: &str| -> String {
        s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase()
    };
    let clean_ws_comma = |s: &str| -> String {
        s.chars().filter(|c| !c.is_whitespace() && *c != ',').collect::<String>().to_lowercase()
    };
    let students: Vec<&store::PeerReviewStudentRow> = if let Some(term) = search_term {
        let needle = clean_ws_comma(term);
        let match_reviewer = |st: &store::PeerReviewStudentRow| {
            clean_ws(&st.name).contains(&needle)
                || st.sortable_name.as_deref().is_some_and(|sn| clean_ws_comma(sn).contains(&needle))
        };
        let matching_assessors = || -> HashSet<i64> {
            let sub_owner: HashMap<i64, i64> = subs.iter().map(|s| (s.id, s.user_id)).collect();
            let student_names: HashMap<i64, &str> = all_students.iter().map(|st| (st.id, st.name.as_str())).collect();
            requests
                .iter()
                .filter(|r| {
                    r.asset_user_id
                        .and_then(|uid| student_names.get(&uid).copied())
                        .is_some_and(|n| clean_ws(n).contains(&needle))
                        || r.asset_user_sortable_name
                            .as_deref()
                            .is_some_and(|sn| clean_ws_comma(sn).contains(&needle))
                })
                .filter_map(|r| sub_owner.get(&r.assessor_asset_id).copied())
                .collect()
        };
        match selected_option {
            Some("reviewer") => all_students.iter().filter(|st| match_reviewer(st)).collect(),
            Some("student") => {
                let assessors = matching_assessors();
                all_students.iter().filter(|st| assessors.contains(&st.id)).collect()
            }
            Some("all") => {
                let mut seen = HashSet::new();
                let mut out: Vec<&store::PeerReviewStudentRow> = Vec::new();
                for st in &all_students {
                    if match_reviewer(st) && seen.insert(st.id) {
                        out.push(st);
                    }
                }
                let assessors = matching_assessors();
                for st in &all_students {
                    if assessors.contains(&st.id) && seen.insert(st.id) {
                        out.push(st);
                    }
                }
                out
            }
            _ => return Err(Fallback::nil_method("paginate")),
        }
    } else {
        all_students.iter().collect()
    };

    let now = req.ctx.clock.now_naive();
    let total_pages = (students.len() as i64 + 9) / 10;
    // `WillPaginate::InvalidPage`: Rails renders its 404 page
    if page_no > total_pages.max(1) {
        use crate::page::error_pages::{NotFound, render_not_found};
        let mut env = Map::new();
        env.insert("ASSIGNMENT_ID".into(), json!(asg.id));
        env.insert("COURSE_ID".into(), json!(course_id));
        let nf = NotFound { layout: Some(Box::new(move |p| ctx.page(p))), active_tab: Some("assignments"), env };
        return render_not_found(req, Some(shell), headers, nf).await;
    }
    let start = ((page_no - 1) * 10) as usize;
    let mut page_students = Vec::new();
    for st in students.iter().skip(start).take(10) {
        let sub = subs.iter().find(|s| s.user_id == st.id);
        let mut reqs: Vec<&store::AssignedAssessmentRow> = sub
            .map(|s| requests.iter().filter(|r| r.assessor_asset_id == s.id).collect())
            .unwrap_or_default();
        // `Canvas::ICU.collate_by(...) { |r| r.asset.user.sortable_name }`
        let keys: Vec<String> = reqs
            .iter()
            .map(|r| r.asset_user_sortable_name.clone().unwrap_or_default())
            .collect();
        let order = canvas_db::courses_rows::icu_sort_order(pool, &keys).await?;
        reqs = order.into_iter().map(|i| reqs[i]).collect();
        let req_vals: Vec<Value> = reqs
            .iter()
            .filter(|r| r.asset_user_id.is_some())
            .map(|r| {
                let user = r.assessor_name.clone().unwrap_or_else(|| "User".to_string());
                let reminder = if r.workflow_state == "assigned" {
                    format!(
                        "Remind {user} about Assessment, last notified {}",
                        canvas_serializers::locked_for::datetime_string_event(r.updated_at, now)
                    )
                } else {
                    format!("Remind {user} about Assessment")
                };
                json!({
                    "id": r.id,
                    "workflow_state": r.workflow_state,
                    "completed": r.workflow_state == "completed",
                    "asset_user_id": r.asset_user_id,
                    "asset_user_name": r.asset_user_sortable_name.clone().unwrap_or_default(),
                    "asset_user_pronouns": if shell.root_settings.truthy("can_add_pronouns") { r.asset_user_pronouns.clone() } else { None },
                    "reminder": reminder,
                })
            })
            .collect();
        page_students.push(json!({
            "id": st.id,
            "name": st.name,
            "last_name_first": st.sortable_name.clone().unwrap_or_default(),
            "pronouns": if shell.root_settings.truthy("can_add_pronouns") { st.pronouns.clone() } else { None },
            "has_submission": sub.is_some_and(|s| s.submission_type.is_some()),
            "has_sub": sub.is_some(),
            "requests": req_vals,
        }));
    }
    let dropdown: Vec<Value> = all_students
        .iter()
        .map(|st| json!({"id": st.id, "last_name_first": st.sortable_name.clone().unwrap_or_default()}))
        .collect();

    // `current_submissions_and_assessors[:submissions].count`: students of the
    // course (visible to everyone, checked above) with a submission
    let current_count = {
        let mut student_ids = store::course_student_user_ids_not_fake(pool, course_id).await?;
        // `students_with_visibility`: the differentiated assignment's visible students
        if !store::assignment_visible_to_everyone(pool, asg.id).await? {
            let ids: Vec<i64> = student_ids.iter().copied().collect();
            let visible = canvas_db::modules_rows::visible_students_for_assignment(pool, course_id, &ids, asg.id).await?;
            student_ids.retain(|id| visible.contains(id));
        }
        subs.iter()
            .filter(|s| s.submission_type.is_some())
            .filter(|s| {
                !(meta.automatic_peer_reviews && meta.peer_reviews_assign_at.is_none())
                    || s.cached_due_date.is_some_and(|d| d <= now)
            })
            .filter(|s| student_ids.contains(&s.user_id))
            .count()
    };
    let has_rubric = store::assignment_grading_rubric_association_active(pool, asg.id).await?;
    let title = asg.title.clone().unwrap_or_default();
    let extra_q = req.params.to_query(&["page"]);
    let base = if extra_q.is_empty() {
        format!(
            "/courses/{course_id}/assignments/{}/peer_reviews?context_id={course_id}&amp;context_type=Course",
            asg.id
        )
    } else {
        format!(
            "/courses/{course_id}/assignments/{}/peer_reviews?context_id={course_id}&amp;context_type=Course&amp;{}",
            asg.id,
            extra_q.replace('&', "&amp;")
        )
    };
    let csrf_input = syllabus_csrf_input(req);
    let content = template("peer_reviews.html")
        .render(context! {
            title => &title,
            course_id => course_id,
            assignment_id => asg.id,
            has_rubric => has_rubric,
            students => page_students,
            dropdown => dropdown,
            csrf_input => &csrf_input,
            pagination => will_paginate(page_no, total_pages, true, |p| format!("{base}&amp;page={p}")),
        })
        .map_err(|e| Fallback::template_error("peer_reviews", &e))?;
    let right_side = template("peer_reviews_sidebar.html")
        .render(context! {
            course_id => course_id,
            assignment_id => asg.id,
            has_submissions => !subs.is_empty(),
            has_current_submissions => current_count > 0,
            has_group_category => meta.group_category_id.is_some(),
            intra_group_peer_reviews => meta.intra_group_peer_reviews,
            peer_review_count => meta.peer_review_count.unwrap_or(0),
            csrf_input => &csrf_input,
        })
        .map_err(|e| Fallback::template_error("peer_reviews_sidebar", &e))?;

    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let root_target = Target::existing(fenv, ContextRef::Account(course_env.root_account_id))
        .await?;
    let instui_nav = fenv.feature_enabled(&root_target, "instui_nav").await?;
    let mut crumbs = vec![Crumb::link("Assignments", format!("/courses/{course_id}/assignments"))];
    if instui_nav {
        crumbs.push(Crumb::link(title.clone(), format!("{}/courses/{course_id}/assignments/{}", shell.base_url, asg.id)));
        crumbs.push(Crumb::text("Peer Reviews"));
    }
    let mut env = Map::new();
    env.insert("ASSIGNMENT_ID".into(), json!(asg.id));
    env.insert("COURSE_ID".into(), json!(course_id));
    let course_name = course_env.name.clone().unwrap_or_default();
    let page = ctx.page_k5_mode(
        shell,
        Page {
            title: Some(format!("{course_name}: {title}: Peer Reviews")),
            js_bundles: vec!["assignments_peer_reviews"],
            css_bundles: vec!["assignments_peer_review"],
            env,
            crumbs,
            active_tab: Some("assignments".into()),
            context_in_env: true,
            content,
            right_side: Some(right_side),
            ..Page::default()
        },
    );
    page::render(req, shell, page).await
}

/// `will_paginate` with `WillPaginateHelper::AccessibleLinkRenderer`.
/// The view supplies its style and the escaped URL for each page.
pub(crate) fn will_paginate(current: i64, total: i64, bottom_margin: bool, href: impl Fn(i64) -> String) -> String {
    if total <= 1 {
        return String::new();
    }
    let (inner, outer) = (4i64, 1i64);
    let (mut from, mut to) = (current - inner, current + inner);
    if to > total {
        from -= to - total;
        to = total;
    }
    if from < 1 {
        to += 1 - from;
        from = 1;
        to = to.min(total);
    }
    let mut pages: Vec<Option<i64>> = Vec::new();
    if outer + 3 < from {
        pages.extend((1..=outer + 1).map(Some));
        pages.push(None);
    } else {
        pages.extend((1..from).map(Some));
    }
    pages.extend((from..=to).map(Some));
    if total - outer - 2 > to {
        pages.push(None);
        pages.extend((total - outer..=total).map(Some));
    } else {
        pages.extend((to + 1..=total).map(Some));
    }
    // `rel_value`: "prev"/"next", plus "start" for page 1
    let rel = |p: i64| match (p == current - 1, p == current + 1, p == 1) {
        (true, _, true) => " rel=\"prev start\"",
        (true, _, false) => " rel=\"prev\"",
        (_, true, true) => " rel=\"next start\"",
        (_, true, false) => " rel=\"next\"",
        (_, _, true) => " rel=\"start\"",
        _ => "",
    };
    let mut parts = Vec::new();
    if current > 1 {
        parts.push(format!(
            "<a class=\"previous_page\" aria-label=\"Previous Page\"{} href=\"{}\">&#8592; Previous</a>",
            rel(current - 1),
            href(current - 1)
        ));
    } else {
        parts.push("<span class=\"previous_page disabled\" aria-label=\"Previous Page\">&#8592; Previous</span>".into());
    }
    for p in pages {
        parts.push(match p {
            None => "<span class=\"gap\">&hellip;</span>".into(),
            Some(p) if p == current => format!("<em class=\"current\" aria-label=\"Page {p}\">{p}</em>"),
            Some(p) => format!("<a{} aria-label=\"Page {p}\" href=\"{}\">{p}</a>", rel(p), href(p)),
        });
    }
    if current < total {
        parts.push(format!(
            "<a class=\"next_page\" aria-label=\"Next Page\" rel=\"next\" href=\"{}\">Next &#8594;</a>",
            href(current + 1)
        ));
    } else {
        parts.push("<span class=\"next_page disabled\" aria-label=\"Next Page\">Next &#8594;</span>".into());
    }
    let style = if bottom_margin {
        " style=\"margin-bottom: 1em;\""
    } else {
        ""
    };
    format!(
        "<div role=\"navigation\" aria-label=\"Pagination\" class=\"pagination\"{style}>{}</div>",
        parts.join(" ")
    )
}

// ---------------------------------------------------------------------------
// Shared page helpers for `#show`, `#new`, and `#edit`
// ---------------------------------------------------------------------------

fn sign_secure_params_jwt(lti_assignment_id: &str) -> Result<String, Fallback> {
    let payload = json!({ "lti_assignment_id": lti_assignment_id });
    Ok(crate::routes::lti::crypto::sign_jwt_hs256(
        &payload,
        jwt_encryption_key()?,
    ))
}

fn account_inherited_i64(chain: &[penv::AccountSettingRow], key: &str) -> i64 {
    let mut value: i64 = 0;
    for acc in chain {
        let s = Settings::parse(acc.settings.as_deref());
        let Some(raw) = s.get(key) else { continue };
        if raw.is_null() {
            continue;
        }
        let (val_yaml, locked) = match raw {
            Yaml::Hash(h) => {
                let v = h
                    .get(&Yaml::String("value".into()))
                    .or_else(|| h.get(&Yaml::String(":value".into())));
                let locked = h
                    .get(&Yaml::String("locked".into()))
                    .or_else(|| h.get(&Yaml::String(":locked".into())))
                    .is_some_and(|l| matches!(l, Yaml::Boolean(true)));
                (v, locked)
            }
            other => (Some(other), false),
        };
        let parsed = match val_yaml {
            Some(Yaml::Integer(n)) => *n,
            Some(Yaml::String(s)) => s.parse().unwrap_or(0),
            _ => 0,
        };
        if locked {
            return parsed;
        }
        value = parsed;
    }
    value
}

pub(crate) fn course_inherited_string(
    course_settings: Option<&str>,
    account_chain: &[penv::AccountSettingRow],
    key: &str,
) -> Option<String> {
    let mut acc_val: Option<String> = None;
    for acc in account_chain {
        let s = Settings::parse(acc.settings.as_deref());
        let Some(raw) = s.get(key) else { continue };
        if raw.is_null() {
            continue;
        }
        let (val_yaml, locked) = match raw {
            Yaml::Hash(h) => {
                let v = h
                    .get(&Yaml::String("value".into()))
                    .or_else(|| h.get(&Yaml::String(":value".into())));
                let locked = h
                    .get(&Yaml::String("locked".into()))
                    .or_else(|| h.get(&Yaml::String(":locked".into())))
                    .is_some_and(|l| matches!(l, Yaml::Boolean(true)));
                (v, locked)
            }
            other => (Some(other), false),
        };
        let parsed = match val_yaml {
            Some(Yaml::String(s)) => Some(s.clone()),
            _ => None,
        };
        if locked {
            return parsed;
        }
        if parsed.is_some() {
            acc_val = parsed;
        }
    }
    let cs = Settings::parse(course_settings);
    match cs.get(key) {
        Some(Yaml::String(s)) => Some(s.clone()),
        _ => acc_val,
    }
}

/// `Course#usage_rights_required?`: an inherited setting. `chain` runs root
/// first; the first locked account value wins, then the course's own value,
/// then the nearest account's value.
fn inherited_usage_rights_required<'a>(
    course_settings: Option<&str>,
    chain: impl Iterator<Item = Option<&'a str>>,
) -> bool {
    let mut account_val = false;
    for s in chain {
        if let Some((val, locked)) = Settings::parse(s).inheritable("usage_rights_required") {
            if locked {
                return val;
            }
            account_val = val;
        }
    }
    Settings::parse(course_settings)
        .inheritable("usage_rights_required")
        .map_or(account_val, |(val, _)| val)
}

fn course_setting_bool(course_settings: Option<&str>, key: &str) -> bool {
    let cs = Settings::parse(course_settings);
    match cs.get(key) {
        Some(Yaml::Boolean(b)) => *b,
        Some(Yaml::String(s)) => matches!(s.as_str(), "true" | "1" | "yes"),
        _ => false,
    }
}

async fn root_outcome_group_json_for_course(
    req: &Req,
    course_id: i64,
    course_name: Option<&str>,
    root_account_id: i64,
    can_manage_outcomes: bool,
) -> Result<Value, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let group = match ordb::find_root_outcome_group(pool, Some(("Course", course_id))).await? {
        Some(g) => g,
        None => {
            // write-safety: find-or-create root outcome group; Rails' rerun finds it
            orw::create_outcome_group(
                pool,
                Some(("Course", course_id)),
                None,
                course_name.unwrap_or(""),
                None,
                None,
                root_account_id,
                req.ctx.clock.now_naive(),
            )
            .await?
        }
    };
    let prefix = format!("/api/v1/courses/{course_id}");
    let mut h = Map::new();
    h.insert("id".into(), json!(group.id));
    h.insert("title".into(), Value::String(group.title));
    h.insert("vendor_guid".into(), group.vendor_guid.map_or(Value::Null, Value::String));
    h.insert("url".into(), Value::String(format!("{prefix}/outcome_groups/{}", group.id)));
    h.insert("subgroups_url".into(), Value::String(format!("{prefix}/outcome_groups/{}/subgroups", group.id)));
    h.insert("outcomes_url".into(), Value::String(format!("{prefix}/outcome_groups/{}/outcomes", group.id)));
    h.insert("can_edit".into(), json!(can_manage_outcomes));
    h.insert("import_url".into(), Value::String(format!("{prefix}/outcome_groups/{}/import", group.id)));
    h.insert("context_id".into(), group.context_id.map_or(Value::Null, Value::from));
    h.insert("context_type".into(), group.context_type.map_or(Value::Null, Value::String));
    h.insert("description".into(), group.description.map_or(Value::Null, Value::String));
    Ok(Value::Object(h))
}

fn default_grading_scheme_json() -> Value {
    Value::Array(
        DEFAULT_GRADING_SCHEME
            .iter()
            .map(|(label, bound)| json!([label, bound]))
            .collect(),
    )
}

/// `shared/_grading_standard`'s locals for the edit page's letter grade form.
struct GradingStandardForm {
    id: Option<i64>,
    title: String,
    update_url: String,
    read_only: bool,
    first_name: String,
    rows: Vec<Value>,
}

impl GradingStandardForm {
    /// `GradingStandard.default_instance` (no id, so the update URL rescues to "#").
    fn default_instance() -> Self {
        let data: Vec<(String, SchemeBound)> =
            DEFAULT_GRADING_SCHEME.iter().map(|&(n, b)| (n.to_string(), SchemeBound::Float(b))).collect();
        GradingStandardForm {
            id: None,
            title: "Default Grading Scheme".into(),
            update_url: "#".into(),
            read_only: false,
            first_name: data[0].0.clone(),
            rows: grading_scheme_template_rows(&data),
        }
    }

    fn from_row(row: &store::EditGradingStandardRow, course_id: i64, assessed: bool) -> Result<Self, String> {
        let raw_data = scheme_data(row.data.as_deref()).ok_or("Invalid grading standard data")?;
        let data = upgrade_scheme_data(raw_data, row.version.unwrap_or_default())?;
        let first_name = data
            .first()
            .map(|(n, _)| n.clone())
            .ok_or("undefined method '[]' for nil")?;
        // The partial rescues a missing polymorphic context to @context,
        // then rescues a failed URL lookup to "#".
        let update_url = match (row.context_type.as_deref(), row.context_id) {
            (Some("Course"), Some(id)) => format!("/courses/{id}/grading_standards/{}", row.id),
            (Some("Account"), Some(id)) => format!("/accounts/{id}/grading_standards/{}", row.id),
            (None, _) | (_, None) => format!("/courses/{course_id}/grading_standards/{}", row.id),
            _ => "#".into(),
        };
        Ok(GradingStandardForm {
            id: Some(row.id),
            title: row.title.clone().unwrap_or_default(),
            update_url,
            read_only: assessed,
            first_name,
            rows: grading_scheme_template_rows(&data),
        })
    }
}

/// `GradingStandard.upgrade_data(data, version)` + `data=` rounding to 4 decimals.
fn upgrade_scheme_data(
    mut data: Vec<(String, SchemeBound)>,
    version: i32,
) -> Result<Vec<(String, SchemeBound)>, String> {
    match version {
        2 => Ok(data),
        1 => {
            if !data.is_empty() {
                for i in 0..data.len() - 1 {
                    let next_val = match data[i + 1].1 {
                        SchemeBound::Float(f) => f,
                        SchemeBound::Int(n) => n as f64,
                    };
                    let v = ((next_val + 0.01) * 10_000.0).round() / 10_000.0;
                    data[i].1 = SchemeBound::Float(v);
                }
                if let Some(last) = data.last_mut() {
                    last.1 = SchemeBound::Int(0);
                }
            }
            Ok(data)
        }
        _ => Err(format!("Unknown GradingStandard data version: {version}")),
    }
}

fn scheme_bound_json(b: SchemeBound) -> Value {
    match b {
        SchemeBound::Float(f) => json!(f),
        SchemeBound::Int(n) => json!(n),
    }
}

/// Resolve `Course#grading_standard_or_default` (`grading_scheme`, `points_based`, `scaling_factor`).
pub(super) async fn course_grading_standard_env(
    pool: &canvas_db::PgPool,
    course_id: i64,
    course_gs_id: Option<i64>,
    account_ids: &[i64],
    now: NaiveDateTime,
) -> Result<(Value, bool, f64), Fallback> {
    let gs_id = if let Some(id) = course_gs_id.filter(|&i| i > 0) {
        Some(id)
    } else {
        let concluded = canvas_db::submissions_grading::load_grading_course(pool, course_id)
            .await?
            .is_some_and(|c| c.is_concluded(now));
        if concluded {
            None
        } else {
            let nearest_first: Vec<i64> = account_ids.iter().rev().copied().collect();
            store::account_chain_default_grading_standard_id(pool, &nearest_first).await?
        }
    };
    if let Some(id) = gs_id {
        if let Some(row) = store::grading_standard_env_by_id(pool, id).await? {
            if let Some(raw) = scheme_data(row.data.as_deref()) {
                let data = upgrade_scheme_data(raw, row.version.unwrap_or(1))
                    .map_err(|message| Fallback::raised("RuntimeError", message))?;
                let arr = Value::Array(
                    data.into_iter()
                        .map(|(n, b)| json!([n, scheme_bound_json(b)]))
                        .collect(),
                );
                return Ok((arr, row.points_based, row.scaling_factor));
            }
        }
    }
    Ok((default_grading_scheme_json(), false, 1.0))
}

async fn assignment_grading_scheme_map(
    pool: &canvas_db::PgPool,
    course_id: i64,
    course_gs_id: Option<i64>,
    asg_gs_id: Option<i64>,
    account_ids: &[i64],
    now: NaiveDateTime,
) -> Result<Map<String, Value>, Fallback> {
    if let Some(id) = asg_gs_id.filter(|&i| i > 0) {
        if let Some(row) = store::grading_standard_env_by_id(pool, id).await? {
            if let Some(raw) = scheme_data(row.data.as_deref()) {
                let data = upgrade_scheme_data(raw, row.version.unwrap_or(1))
                    .map_err(|message| Fallback::raised("RuntimeError", message))?;
                return Ok(data
                    .into_iter()
                    .map(|(n, b)| (n, scheme_bound_json(b)))
                    .collect());
            }
        }
    }
    let (arr, _, _) =
        course_grading_standard_env(pool, course_id, course_gs_id, account_ids, now).await?;
    let mut map = Map::new();
    if let Value::Array(items) = arr {
        for item in items {
            if let Value::Array(mut pair) = item {
                if pair.len() == 2 {
                    let v = pair.pop().unwrap();
                    if let Some(k) = pair.pop().and_then(|x| x.as_str().map(str::to_string)) {
                        map.insert(k, v);
                    }
                }
            }
        }
    }
    Ok(map)
}

/// A `grading_standards.data` bound: Ruby Floats and Integers print differently
/// through `I18n.n` ("94.0" vs "0").
#[derive(Clone, Copy)]
enum SchemeBound {
    Float(f64),
    Int(i64),
}

/// `grading_standards.data` when every bound is a YAML Float or Integer in 0..=1
/// (a BigDecimal would print through `I18n.n` differently again).
fn scheme_data(raw: Option<&str>) -> Option<Vec<(String, SchemeBound)>> {
    let val = canvas_core::yaml::decode(raw?).ok()?;
    val.as_array()?
        .iter()
        .map(|row| match row.as_array()? {
            [name, canvas_core::yaml::Value::Float(f)] if f.is_finite() && (0.0..=1.0).contains(f) => {
                Some((name.as_str()?.to_string(), SchemeBound::Float(*f)))
            }
            [name, canvas_core::yaml::Value::Int(n)] if (0..=1).contains(n) => {
                Some((name.as_str()?.to_string(), SchemeBound::Int(*n)))
            }
            _ => None,
        })
        .collect()
}

fn grading_scheme_template_rows(data: &[(String, SchemeBound)]) -> Vec<Value> {
    // `_grading_standard.html.erb` prints `I18n.n((x * 100).round(2))`: "94.0" for a
    // Float, "0" for an Integer; only the top row's upper bound is the Integer `I18n.n(100)`
    let ruby_float = |v: f64| if v.fract() == 0.0 { format!("{v:.1}") } else { format!("{v}") };
    let mut rows = Vec::with_capacity(data.len());
    let mut prev: Option<String> = None;
    for (name, bound) in data {
        // the rounded bound, and the input's `I18n.n(row[1] * 100)` on the unrounded value
        let (lower_str, lower_raw) = match *bound {
            SchemeBound::Float(f) => (ruby_float((f * 100.0 * 100.0).round() / 100.0), ruby_float(f * 100.0)),
            SchemeBound::Int(n) => ((n * 100).to_string(), (n * 100).to_string()),
        };
        rows.push(json!({
            "name": name,
            "upper": prev.clone().unwrap_or_else(|| "100".to_string()),
            "lower": lower_str,
            "lower_raw": lower_raw,
        }));
        prev = Some(lower_str);
    }
    rows
}

fn page_encryption_key(req: &Req) -> Result<&str, Fallback> {
    Ok(req.ctx.app.encryption_keys.current())
}

fn readable_submission_types(l: &str, raw: Option<&str>) -> Option<String> {
    let s = raw.unwrap_or("").trim();
    if s.is_empty() || matches!(s, "none" | "not_graded" | "wiki_page") {
        return None;
    }
    let parts: Vec<String> = s
        .split(',')
        .filter_map(|t| {
            let (key, default) = match t.trim() {
                "online_quiz" => ("submission_types.a_quiz", "a quiz"),
                "online_upload" => ("submission_types.a_file_upload", "a file upload"),
                "online_text_entry" => ("submission_types.a_text_entry_box", "a text entry box"),
                "online_url" => ("submission_types.a_website_url", "a website url"),
                "student_annotation" => ("student_annotation", "a student annotation"),
                "discussion_topic" => ("submission_types.a_discussion_post", "a discussion post"),
                "wiki_page" => ("submission_types.a_content_page", "a content page"),
                "media_recording" => ("submission_types.a_media_recording", "a media recording"),
                "on_paper" => ("submission_types.on_paper", "on paper"),
                "external_tool" => ("submission_types.external_tool", "an external tool"),
                "peer_review" => ("submission_types.peer_review", "a peer review"),
                _ => return None,
            };
            Some(crate::i18n::t(l, &format!("assignment.{key}"), default, &[]))
        })
        .collect();
    to_sentence(l, &parts.iter().map(String::as_str).collect::<Vec<_>>(), true)
}

/// `Array#to_sentence` (`:or` for Canvas' `ToSentenceWithSimpleOr`)
pub(crate) fn to_sentence(l: &str, parts: &[&str], or: bool) -> Option<String> {
    let conn = |name: &str, default: &str| {
        let key = if or && name != "words_connector" { format!("support.array.or.{name}") } else { format!("support.array.{name}") };
        crate::i18n::t(l, &key, default, &[])
    };
    match parts.len() {
        0 => None,
        1 => Some(parts[0].to_string()),
        2 => Some(format!("{}{}{}", parts[0], conn("two_words_connector", if or { " or " } else { " and " }), parts[1])),
        n => Some(format!(
            "{}{}{}",
            parts[..n - 1].join(&conn("words_connector", ", ")),
            conn("last_word_connector", if or { ", or " } else { ", and " }),
            parts[n - 1]
        )),
    }
}

/// `n(round_if_whole(points)) || t(:no_points, "None")`
fn format_points_display(l: &str, pts: Option<f64>) -> String {
    format_points_display_in(l, "assignments.show.no_points", pts)
}

fn format_points_display_in(l: &str, none_key: &str, pts: Option<f64>) -> String {
    match pts {
        None => crate::i18n::t(l, none_key, "None", &[]),
        Some(v) if (v - v.round()).abs() < 1e-9 => format!("{}", v.round() as i64),
        Some(v) => format!("{v}").replace('.', &crate::i18n::t(l, "number.format.separator", ".", &[])),
    }
}

fn present_local_time(l: &str, dt: NaiveDateTime) -> String {
    crate::i18n::time_string(l, dt)
}

/// `Utils::DatePresenter#as_string`: `today?` and the rest compare the day's
/// local midnight (a TimeWithZone) with Dates, which are midnight UTC; so the
/// words only show where they line up. `midnight_utc` is None for `:no_words`.
fn present_local_date(l: &str, dt: NaiveDateTime, now: NaiveDateTime, midnight_utc: Option<NaiveDateTime>) -> String {
    let today = now.date();
    if let Some(m) = midnight_utc {
        let day = |n: i64| (today + chrono::Duration::days(n)).and_time(chrono::NaiveTime::MIN);
        let word = if m == day(0) {
            Some(crate::i18n::t(l, "date.days.today", "Today", &[]))
        } else if m == day(1) {
            Some(crate::i18n::t(l, "date.days.tomorrow", "Tomorrow", &[]))
        } else if m == day(-1) {
            Some(crate::i18n::t(l, "date.days.yesterday", "Yesterday", &[]))
        } else if m >= day(0) && m < day(7) {
            Some(crate::i18n::date_format(l, dt, "weekday", "%A"))
        } else {
            None
        };
        // `return string if string && string.strip.present?`
        if let Some(w) = word.filter(|w| !w.trim().is_empty()) {
            return w;
        }
    }
    crate::i18n::date_string(l, dt, now)
}

fn local_datetime_string(l: &str, dt: NaiveDateTime, now: NaiveDateTime) -> String {
    let (d, t) = (present_local_date(l, dt, now, None), present_local_time(l, dt));
    crate::i18n::t(l, "time.event", "%{date} at %{time}", &[("date", &d), ("time", &t)])
}

/// `Time.zone` and the course's `time_zone`, for the dates `assignments#show`
/// prints with `datetime_string` and `context_sensitive_datetime_title`.
struct ShowZones {
    user: crate::routes::calendar::tz::CalTz,
    course: crate::routes::calendar::tz::CalTz,
    now: NaiveDateTime,
    locale: String,
}

impl ShowZones {
    async fn load(pool: &canvas_db::PgPool, shell: &Shell, course_id: i64, root_account_id: i64, now: NaiveDateTime) -> Result<Self, Fallback> {
        let stored = store::course_write_meta(pool, course_id).await?.time_zone;
        let course = crate::time_parse::course_zone(pool, stored.as_deref(), root_account_id).await?;
        Ok(ShowZones { user: shell.zone()?, course, now, locale: shell.locale.clone() })
    }

    fn local(&self, t: NaiveDateTime) -> NaiveDateTime {
        self.user.utc_to_local(t)
    }

    /// `datetime_string(t)`
    fn datetime(&self, t: NaiveDateTime) -> String {
        local_datetime_string(&self.locale, self.local(t), self.local(self.now))
    }

    /// `date_string(t)`, or `date_string(t, :no_words)`
    fn date(&self, t: NaiveDateTime, no_words: bool) -> String {
        let local = self.local(t);
        let midnight = (!no_words).then(|| self.user.local_to_utc(local.date().and_time(chrono::NaiveTime::MIN)));
        present_local_date(&self.locale, local, self.local(self.now), midnight)
    }

    /// `time_string(t)`
    fn time(&self, t: NaiveDateTime) -> String {
        present_local_time(&self.locale, self.local(t))
    }

    /// `context_sensitive_datetime_title(t, course, just_text: true)`: the
    /// course's time too when it prints differently.
    fn title(&self, t: NaiveDateTime) -> String {
        let local = self.datetime(t);
        let l = self.locale.as_str();
        let course = local_datetime_string(l, self.course.utc_to_local(t), self.course.utc_to_local(self.now));
        if course == local {
            local
        } else {
            let (lo, co) = (crate::i18n::t(l, "helpers.local", "Local", &[]), crate::i18n::t(l, "helpers.course", "Course", &[]));
            format!("{lo}: {local}<br>{co}: {course}")
        }
    }
}

fn is_fancy_midnight(dt: NaiveDateTime) -> bool {
    dt.hour() == 23 && dt.minute() == 59 && dt.second() == 59
}

/// `OverrideListPresenter#visible_due_dates` over `dates_hash_visible_to(user)`
/// for a viewer with full enrollment visibility, as rows for `_override_list`,
/// and the due date of `assignment_overridden_for(viewer)`.
async fn override_list_rows(
    pool: &canvas_db::PgPool,
    course_id: i64,
    asg_id: i64,
    a: &adb::Assignment,
    has_active_overrides: bool,
    can_manage: bool,
    cr_enabled: bool,
    limited_viewer: bool,
    viewer_id: i64,
    zones: &ShowZones,
    l: &str,
) -> Result<(Vec<Value>, Option<NaiveDateTime>), Fallback> {
    struct Date {
        id: Option<i64>,
        due_at: Option<NaiveDateTime>,
        unlock_at: Option<NaiveDateTime>,
        lock_at: Option<NaiveDateTime>,
        title: Option<String>,
        base: bool,
    }
    let module_ids = store::assignment_context_module_ids(pool, asg_id).await?;
    let (mut overrides, mut adhoc) = store::override_list_overrides(pool, asg_id, course_id, &module_ids).await?;
    let adhoc_ids: Vec<i64> = adhoc.iter().map(|o| o.id).collect();
    let mut students: HashMap<i64, Vec<i64>> = HashMap::new();
    if !adhoc_ids.is_empty() {
        for (ov, user) in store::override_list_adhoc_students(pool, &adhoc_ids, course_id).await? {
            students.entry(ov).or_default().push(user);
        }
    }
    if limited_viewer {
        let vis_rows = canvas_db::gradebook_rows::user_course_visibilities(pool, course_id, viewer_id).await?;
        let vis = canvas_db::gradebook_rows::EnrollmentVisibilityFilter::from_rights(viewer_id, &vis_rows, true, true);
        let visible_students: HashSet<i64> = store::visible_all_student_user_ids(pool, course_id, &vis)
            .await?
            .into_iter()
            .collect();
        for list in students.values_mut() {
            list.retain(|u| visible_students.contains(u));
        }
        adhoc.retain(|o| students.get(&o.id).is_some_and(|v| !v.is_empty()));
        if let Some(ref sec_ids) = vis.section_ids {
            overrides.retain(|o| {
                if o.context_module_id.is_some() && o.set_type.as_deref() == Some("CourseSection") {
                    o.set_id.is_some_and(|sid| sec_ids.contains(&sid))
                } else {
                    true
                }
            });
        }
    }
    overrides.extend(adhoc);
    // `reject { set_type == "Noop" }` unless conditional release is on
    if !cr_enabled {
        overrides.retain(|o| o.set_type.as_deref() != Some("Noop"));
    }
    let viewer_due_at = overridden_due_at_for_admin(pool, course_id, a, &overrides, can_manage).await?;
    // `visible_to_everyone`: the base dates join `all_dates_visible_to`
    let (modules_with_overrides, course_overrides) =
        store::override_list_everyone_facts(pool, asg_id, &module_ids).await?;
    let visible_to_everyone = course_overrides
        || (!a.only_visible_to_overrides
            && (module_ids.is_empty() || module_ids.iter().any(|m| !modules_with_overrides.contains(m))));

    // `get_overridden_assignees`, only when there are module overrides
    let ids_of = |st: &str| -> Vec<i64> {
        overrides.iter().filter(|o| o.set_type.as_deref() == Some(st)).filter_map(|o| o.set_id).collect()
    };
    let dups = |ids: Vec<i64>| -> HashSet<i64> {
        let mut seen = HashSet::new();
        ids.into_iter().filter(|i| !seen.insert(*i)).collect()
    };
    let has_module = overrides.iter().any(|o| o.context_module_id.is_some());
    let (dup_sections, dup_groups, dup_students) = if has_module {
        let st: Vec<i64> = overrides
            .iter()
            .filter(|o| o.set_type.as_deref() == Some("ADHOC"))
            .flat_map(|o| students.get(&o.id).cloned().unwrap_or_default())
            .collect();
        (dups(ids_of("CourseSection")), dups(ids_of("Group")), dups(st))
    } else {
        Default::default()
    };

    let mut result: Vec<Date> = Vec::new();
    let mut everyone: Vec<Date> = Vec::new();
    let mut section_override_count = 0usize;
    for o in &overrides {
        if o.unassign_item {
            continue;
        }
        let mut title = Some(o.title.clone());
        if o.context_module_id.is_some() {
            match o.set_type.as_deref() {
                Some("CourseSection") if o.set_id.is_some_and(|s| dup_sections.contains(&s)) => continue,
                Some("Group") if o.set_id.is_some_and(|g| dup_groups.contains(&g)) => continue,
                Some("ADHOC") => {
                    let mut ids = students.get(&o.id).cloned().unwrap_or_default();
                    if !dup_students.is_empty() {
                        ids.retain(|u| !dup_students.contains(u));
                        if ids.is_empty() {
                            continue;
                        }
                    }
                    if !ids.is_empty() {
                        title = Some(format!("{} students", ids.len()));
                    }
                }
                _ => {}
            }
        }
        if o.set_type.as_deref() == Some("CourseSection") {
            section_override_count += 1;
        }
        let d = Date {
            id: Some(o.id),
            due_at: o.due_at,
            unlock_at: o.unlock_at,
            lock_at: o.lock_at,
            title,
            base: false,
        };
        if o.set_type.as_deref() == Some("Course") {
            everyone.push(d);
        } else {
            result.push(d);
        }
    }
    if visible_to_everyone {
        everyone.push(Date {
            id: None,
            due_at: a.due_at,
            unlock_at: a.unlock_at,
            lock_at: a.lock_at,
            title: None,
            base: true,
        });
    }
    let active_sections = store::course_active_section_count(pool, course_id).await? as usize;
    let include_everyone =
        !everyone.is_empty() && !(active_sections > 0 && section_override_count == active_sections);
    if include_everyone {
        if everyone.len() > 1 {
            everyone.retain(|d| !d.base);
        }
        let mut e = everyone.swap_remove(0);
        e.title = Some(crate::i18n::t_inferred(l, if result.is_empty() { "Everyone" } else { "Everyone else" }, &[]));
        result.push(e);
    }
    // Rails' stable `sort_by`: dated first, ascending, undated last
    result.sort_by_key(|d| (d.due_at.is_none(), d.due_at));

    // `due_for`: current students of the assignment's own ADHOC overrides
    let counts: HashMap<i64, i64> = store::adhoc_current_override_counts(pool, course_id, asg_id)
        .await?
        .into_iter()
        .collect();
    // `multiple_due_dates?`: the assignment's own active overrides
    let multiple_due_dates = has_active_overrides;
    let rows = result
        .into_iter()
        .map(|d| {
            let due_for = match d.id.and_then(|id| counts.get(&id)) {
                Some(&n) => crate::i18n::t_count(l, "assignment_override.student_count", "%{count} student", "%{count} students", n, &[]),
                None => d.title.clone().unwrap_or_else(|| {
                    if multiple_due_dates {
                        crate::i18n::t(l, "overrides.everyone_else", "Everyone else", &[])
                    } else {
                        crate::i18n::t(l, "overrides.everyone", "Everyone", &[])
                    }
                }),
            };
            let na = crate::i18n::t_inferred(l, "N/A", &[]);
            let (d_str, d_sr, d_tip) = format_override_date_cell(d.due_at, zones, true, &na);
            let (u_str, u_sr, u_tip) = format_override_date_cell(d.unlock_at, zones, false, &na);
            let (l_str, l_sr, l_tip) = format_override_date_cell(d.lock_at, zones, false, &na);
            json!({
                "due_at": d_str, "due_sr": d_sr, "due_title": d_tip,
                "due_for": due_for,
                "unlock_at": u_str, "unlock_sr": u_sr, "unlock_title": u_tip,
                "lock_at": l_str, "lock_sr": l_sr, "lock_title": l_tip,
            })
        })
        .collect();
    Ok((rows, viewer_due_at))
}

/// `AssignmentOverrideApplicator.assignment_overridden_for(assignment, admin).due_at`,
/// from the admin's override list (`overrides_for_assignment_and_user`).
async fn overridden_due_at_for_admin(
    pool: &canvas_db::PgPool,
    course_id: i64,
    a: &adb::Assignment,
    overrides: &[store::ListedOverride],
    can_manage: bool,
) -> Result<Option<NaiveDateTime>, Fallback> {
    // overrides after the first unassigned one don't apply
    let applied: Vec<&store::ListedOverride> = overrides.iter().take_while(|o| !o.unassign_item).collect();
    let mut due = a.due_at;
    if !applied.is_empty() {
        // `override_for_due_at` / `select_override` (`:max`, an admin)
        let candidates: Vec<&store::ListedOverride> = if applied.iter().all(|o| o.context_module_id.is_some()) {
            applied.clone()
        } else {
            applied.iter().copied().filter(|o| o.due_at_overridden).collect()
        };
        let selected = candidates
            .iter()
            .find(|o| o.set_type.as_deref() == Some("ADHOC"))
            .or_else(|| candidates.iter().find(|o| o.due_at.is_none()))
            .or_else(|| candidates.iter().fold(None, |m: Option<&&store::ListedOverride>, o| match m {
                Some(b) if b.due_at >= o.due_at => Some(b),
                _ => Some(o),
            }));
        if let Some(o) = selected {
            due = o.due_at;
        }
    }
    // teachers see the assignment's date when it is more lenient, unless every
    // section has an override
    if can_manage {
        let mut overridden: Vec<i64> = applied
            .iter()
            .filter(|o| o.set_type.as_deref() == Some("CourseSection"))
            .filter_map(|o| o.set_id)
            .collect();
        let mut sections = store::course_active_section_ids(pool, course_id).await?;
        overridden.sort_unstable();
        sections.sort_unstable();
        if overridden != sections {
            let course_due = applied
                .iter()
                .find(|o| o.set_type.as_deref() == Some("Course"))
                .and_then(|o| o.due_at)
                .or(a.due_at);
            due = match (course_due, due) {
                (Some(x), Some(y)) => Some(x.max(y)),
                _ => None,
            };
        }
    }
    Ok(due)
}

fn format_override_date_cell(
    dt: Option<NaiveDateTime>,
    zones: &ShowZones,
    is_due: bool,
    na: &str,
) -> (String, String, Option<String>) {
    match dt {
        None => ("-".into(), na.into(), None),
        Some(t) => {
            let display = if is_due && is_fancy_midnight(zones.local(t)) {
                zones.date(t, true)
            } else {
                zones.datetime(t)
            };
            let title = zones.title(t);
            (display, title.clone(), Some(title))
        }
    }
}

/// `_grade_assignment`'s re-upload note: an `mt` heredoc, so its inferred key
/// covers the text as written.
const REUPLOAD_MESSAGE: &str = "  If you made changes to the student submission files you downloaded
  before, just zip them back up and upload the zip with the form below.
  Students will see the modified files in their comments for the submission.

  *Make sure you don't change the names of the submission files so we can recognize them.*
";

fn ruby_round_if_whole_attr(pts: Option<f64>) -> String {
    match pts {
        None => String::new(),
        Some(v) if (v - v.round()).abs() < 1e-9 => format!("{v:.1}"),
        Some(v) => format!("{v}"),
    }
}

// ---------------------------------------------------------------------------
// 3. `assignments#show` (`GET /courses/:id/assignments/:id`)
// ---------------------------------------------------------------------------

/// `show`'s first line, for a non-HTML format: `render body: "endpoint does
/// not support #{request.format.symbol}", status: :bad_request`. Only
/// `require_context` (`api_find(Course.active, ..)`) and `load_canvas_career`
/// run before it; no authorization.
async fn show_unsupported_format(
    req: &Req,
    headers: &axum::http::HeaderMap,
    raw_course: &str,
    raw_asg: &str,
    symbol: &str,
    xhr: bool,
) -> Result<Response, Fallback> {
    let course_id = parse_id(raw_course, "course_id")?;
    let asg_id = parse_id(raw_asg, "assignment_id")?;
    let pool = req.ctx.app.db.default_pool();
    let Some(course) = canvas_db::courses_rows::course_by_id(pool, course_id)
        .await?
        .filter(|c| c.workflow_state != "deleted")
    else {
        return Err(Fallback::NOT_FOUND);
    };
    // `load_canvas_career`
    if let Some(res) = crate::routes::career_redirect(req, headers).await? {
        return Ok(res);
    }
    if let Some(parent_id) = store::find_peer_review_sub_parent(pool, course_id, asg_id).await? {
        let site_admin = crate::site_admin::id(&req.ctx).await?;
        let fenv = FlagEnv {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(req.ctx.domain_root_account.id),
            local: req.ctx.app.test_mode,
        };
        let course_target = Target::existing(&fenv, ContextRef::Course(course_id)).await?;
        if fenv.feature_enabled(&course_target, "peer_review_allocation_and_grading").await? {
            let loc = format!("{}/courses/{course_id}/assignments/{parent_id}/peer_reviews", req.base_url());
            return Ok(crate::redirect::found(&loc));
        }
    }
    Ok(super::unregistered::unsupported_format(symbol, xhr))
}

async fn show_assignment_inner(
    mut req: Req,
    raw_course: String,
    raw_asg: String,
    headers: axum::http::HeaderMap,
    borderless: bool,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    let raw_asg = if borderless {
        crate::api::format::segment(&raw_asg)?
    } else {
        match crate::api::format::split(&raw_asg)? {
            // `new.xml` is `assignments#new`: Rails routes it before `#show`
            (id, crate::api::format::Format::Other(ext)) if crate::api::format::numeric(id) => {
                let xhr = headers.get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest"));
                return show_unsupported_format(&req, &headers, &raw_course, id, crate::api::format::mime_symbol(ext), xhr).await;
            }
            _ => crate::api::format::html_id(&raw_asg, "assignments#show suffix on a non-numeric id")?,
        }
    };
    let course_id = parse_id(&raw_course, "course_id")?;
    let asg_id = parse_id(&raw_asg, "assignment_id")?;
    req.ctx.localized = true;
    let shell = if borderless {
        Shell::load_borderless(&req).await?
    } else if req.ctx.login.is_some() {
        Shell::load_k5(&req).await?
    } else if crate::routes::auth::login_redirect::anon_can_read_course(&req, course_id).await?
        || store::find_assignment_for_page(req.ctx.app.db.default_pool(), course_id, asg_id).await?.is_none()
    {
        Shell::load_anonymous(&req).await?
    } else {
        let cookie = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
        return crate::routes::auth::login_redirect::unauthorized_to_login(&req, cookie)
            .map(crate::routes::auth::login_redirect::no_cache);
    };
    let ctx = CourseShell::load_opts(
        &req,
        &shell,
        course_id,
        SHOW_RIGHTS,
        crate::page::LoadOpts { k5: true, borderless, ..Default::default() },
    )
    .await?;
    let pool = req.ctx.app.db.default_pool();
    let fenv = flag_env(&req, &shell);
    let course_target = Target::existing(&fenv, ContextRef::Course(course_id))
        .await?;

    // `before_action :redirect_peer_review_sub_assignment`
    let pr_alloc = fenv
        .feature_enabled(&course_target, "peer_review_allocation_and_grading")
        .await?;
    if pr_alloc {
        if let Some(parent_id) = store::find_peer_review_sub_parent(pool, course_id, asg_id).await? {
            let loc = format!("{}/courses/{course_id}/assignments/{parent_id}", shell.base_url);
            return Ok(crate::redirect::found(&loc));
        }
    }

    // `@context.assignments.find` raises `RecordNotFound`
    let Some(asg_page) = store::find_assignment_for_page(pool, course_id, asg_id).await? else {
        let student_view = ctx.can("use_student_view").then(|| format!("/courses/{course_id}/student_view/1"));
        return record_not_found_page(&req, &shell, ctx, &headers, student_view).await;
    };
    if asg_page.workflow_state == "deleted" {
        let loc = format!("{}/courses/{course_id}/assignments", shell.base_url);
        let msg = crate::i18n::t(&shell.locale, "assignments.notices.assignment_delete", "This assignment has been deleted", &[]);
        return redirect_with_flash(&req, &headers, &loc, "notice", &msg);
    }

    let me: Option<i64> = (!shell.anonymous).then_some(shell.user.id);
    let now = req.ctx.clock.now_naive();

    // Load full assignment rows & policy once so visibility, lock_info, and permissions match Rails.
    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: vec![asg_id],
        viewer: me,
        include_peer_review: pr_alloc,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, shell.root.id, now).await?;
    let (mut gscope, cw_scope) = rows.policy_scopes(me, shell.root.id);
    gscope.accounts.push(AccountId(shell.site_admin));
    let mut facts = load_groups(pool, &gscope).await?;
    load_coursework(pool, &mut facts, &cw_scope).await?;
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let enc_key = page_encryption_key(&req)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    let mut rows = rows;
    let settled = loop {
        let r = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            let a_fact = facts
                .coursework
                .assignments
                .get(&asg_id)
                .ok_or(Unported("show assignment policy fact missing"))?;
            let can_read = p.grants(a_fact, me.map(UserId), "read");
            if !can_read {
                return Ok((false, false, None, (None, None, None), false, false, false, false, false));
            }
            let v = View {
                p: &p,
                rows: &rows.base,
                viewer: me,
                domain_root: shell.root.id,
                origin: &shell.base_url,
            };
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let a_row = &rows.assignments[&asg_id];
            // `visible_to_user?`: `DifferentiableAssignment.filter` counts observed students
            let visible = me.is_none() || av.assignment_visible_to_viewer_with_observed(a_row, me);
            let lock = av.assignment_lock_info(a_row)?;
            let eff_dates = av.overridden_dates_for(a_row, me);
            let can_update = p.grants(a_fact, me.map(UserId), "update");
            let can_grade = p.grants(a_fact, me.map(UserId), "grade");
            let can_manage_assign_to = p.grants(a_fact, me.map(UserId), "manage_assign_to");
            // the `submit` policy also needs `!locked_for?(user)`, module locks included
            let can_submit = p.grants(a_fact, me.map(UserId), "submit") && lock.is_none();
            let can_read_own_sub = p.grants(a_fact, me.map(UserId), "read_own_submission");
            Ok::<_, Unported>((
                true,
                visible,
                lock,
                eff_dates,
                can_update,
                can_grade,
                can_manage_assign_to,
                can_submit,
                can_read_own_sub,
            ))
        })
        .await?;
        match r {
            Err(Unported(m))
                if m == crate::routes::modules::progression::GATED_LOCK
                    && rows.module_tag_locks.is_none() =>
            {
                let Some(uid) = me else { break Err(Unported(m)) };
                let locks = crate::routes::modules::progression::assignment_gated_locks(
                    &req.ctx, course_id, uid, &rows, asg_id,
                )
                .await?;
                rows.module_tag_locks = Some(locks);
            }
            r => break r,
        }
    };
    let (
        can_read,
        visible,
        lock,
        eff_dates,
        can_update,
        can_grade,
        can_manage_assign_to,
        can_submit,
        can_read_own_sub,
    ) = settled?;

    if !can_read {
        if shell.anonymous {
            let cookie = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
            return crate::routes::auth::login_redirect::unauthorized_to_login(&req, cookie)
                .map(crate::routes::auth::login_redirect::no_cache);
        }
        // `js_env({ ASSIGNMENT_POINTS_POSSIBLE: nil })` ran first
        let mut env = Map::new();
        env.insert("ASSIGNMENT_POINTS_POSSIBLE".into(), Value::Null);
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts { env: env, active_tab: Some("assignments"), ..Default::default() },
        )
        .await;
    }
    if !visible {
        let loc = format!("{}/courses/{course_id}/assignments", shell.base_url);
        return redirect_with_flash(
            &req,
            &headers,
            &loc,
            "error",
            "The assignment you requested is not available to your course section.",
        );
    }

    // Redirect linked quiz / discussion_topic (before view rendering).
    if let Some(quiz_id) = asg_page.quiz_id {
        let loc = format!("{}/courses/{course_id}/quizzes/{quiz_id}", shell.base_url);
        return Ok(crate::redirect::found(&loc));
    }
    if let Some(topic_id) = asg_page.discussion_topic_id {
        let loc = format!(
            "{}/courses/{course_id}/discussion_topics/{topic_id}",
            shell.base_url
        );
        return Ok(crate::redirect::found(&loc));
    }

    let a_row = rows
        .assignments
        .get(&asg_id)
        .ok_or(Fallback::NOT_FOUND)?;

    let is_external_tool = a_row.submission_types.as_deref() == Some("external_tool");
    let is_wiki_page = a_row.submission_types.as_deref() == Some("wiki_page");
    let is_quiz_lti = is_external_tool && tool_page::quiz_lti(&req, rows.external_tool_tags.get(&asg_id)).await?;

    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let index_meta = store::course_index_meta(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let account_chain = penv::account_chain_settings(pool, course_env.account_id).await?;
    if is_wiki_page {
        let cr_on = course_inherited_bool(
            course_env.settings.as_deref(),
            &account_chain,
            "conditional_release",
            false,
        );
        if cr_on {
            if let Some((wp_id, _wp_url, wp_state)) = store::find_wiki_page_for_assignment(pool, asg_id).await? {
                if wp_state == "active" || can_update {
                    let loc = format!("{}/courses/{course_id}/pages/{wp_id}", shell.base_url);
                    return Ok(crate::redirect::found(&loc));
                }
            }
        }
    }
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let root_target = Target::existing(&fenv, ContextRef::Account(course_env.root_account_id))
        .await?;
    let site_admin_target = Target::existing(&fenv, ContextRef::Account(shell.site_admin))
        .await?;
    let account_target = Target::existing(&fenv, ContextRef::Account(course_env.account_id))
        .await?;

    // `@context.grading_periods?`; the policy reads closed periods itself
    let has_grading_periods = store::course_has_grading_periods(pool, course_id, index_meta.enrollment_term_id).await?;
    let pledge = similarity::load(pool, a_row, &rows, &account_ids, &shell.locale).await?;
    // `asset_processor_eula_js_env`: `Lti::EulaUiService.eula_launch_urls`
    let eula_launch_urls = match me {
        Some(uid) if fenv.feature_enabled(&root_target, "lti_asset_processor").await? => {
            crate::routes::lti::eula_launch_urls(pool, &shell.default_host, uid, asg_id).await?
        }
        _ => json!([]),
    };

    let is_admin = me.is_some() && ctx.can("read_as_admin");
    let in_module = store::assignment_in_any_context_module(pool, asg_id).await?;
    // `MarkDonePresenter.new(self, @context, params["module_item_id"], @current_user, @assignment)`
    let mark_done = match me {
        Some(uid) if in_module && !is_admin => {
            mark_done_state(&req, pool, course_id, asg_id, uid, ctx.can("participate_as_student")).await?
        }
        _ => None,
    };

    // `context_module_action(:read)` unless locked without `can_view`.
    if let Some(uid) = me {
        use crate::routes::modules::progression;
        if lock.as_ref().and_then(|l| l.context_module.as_ref())
            .is_some_and(|cm| cm.workflow_state != "unpublished" && cm.unlock_at.is_some_and(|t| t > now))
        {
            // available_for? checks the pending module's progression even
            // when the date alone tells the serializer it is locked.
            let tags = progression::assignment_all_tags(&rows, asg_id);
            progression::gated_tag_locks_including_pending(&req.ctx, course_id, uid, &tags, true).await?;
        } else if !lock.as_ref().is_some_and(|l| l.can_view != Some(true)) {
            let tags = progression::assignment_all_tags(&rows, asg_id);
            progression::read_action(&req.ctx, course_id, uid, &tags).await?;
        }
    }

    let a2_student = fenv
        .feature_enabled(&course_target, "assignments_2_student")
        .await?;
    let a2_teacher = fenv
        .feature_enabled(&course_target, "assignments_2_teacher")
        .await?;
    let a2_enh_teacher = fenv
        .feature_enabled(&course_target, "assignment_enhancements_teacher_view")
        .await?;
    let a2_param_ok = !borderless
        && req
            .params
            .get("assignments_2")
            .map_or(true, |v| !matches!(v.to_ascii_lowercase().as_str(), "false" | "0" | "f" | "no"));

    let has_pr_sub = store::peer_review_sub_for_parent(pool, asg_id).await?.is_some();
    let title = a_row.title.clone().unwrap_or_default();

    // --- Branch A: A2 Student View (`render_a2_student_view?`) ---
    let mut a2_fallthrough_obs: Option<Value> = None;
    let mut a2_fallthrough_notice: Option<String> = None;
    let mut a2_delete_cookie: Option<axum::http::HeaderValue> = None;
    if let Some(uid) = me {
      if a2_student
        && !is_admin
        && !is_quiz_lti
        && a2_param_ok
        && req.params.get("display") != Some("borderless")
      {
        let a2_obs = resolve_a2_observer(pool, &shell, course_id, uid, &headers).await?;
        a2_delete_cookie = a2_obs.delete_obs_cookie;
        if let Some(student_id) = a2_obs.student_to_view {
            if can_read_own_sub && ctx.can("read_grades") {
                let own = store::find_student_submission_for_page(pool, asg_id, uid).await?;
                if let Some(sub) = own.filter(|s| submission_is_graded(s) || s.submission_type.is_some()) {
                    // write-safety: see enqueue_submission_module_action
                    enqueue_submission_module_action(pool, req.ctx.app.test_mode, sub.id, now).await?;
                }
            }
            let (grading_scheme_json, gs_points_based, gs_scaling_factor) =
                course_grading_standard_env(pool, course_id, index_meta.grading_standard_id, &account_ids, now).await?;
            let can_submit_from_sec =
                enrollment_active_for_assignment(pool, course_id, asg_id, a_row, &rows, student_id).await?;
            let enr_state_json = a2_obs
                .active_enrollment
                .as_ref()
                .map(|e| Value::String(e.state_based_on_date().to_string()))
                .unwrap_or(Value::Null);

            let reviewee_id_param = req.params.get("reviewee_id").filter(|s| !s.is_empty());
            let anon_asset_param = req.params.get("anonymous_asset_id").filter(|s| !s.is_empty());
            let peer_review_mode_param = reviewee_id_param.is_some() || anon_asset_param.is_some();

            let current_a2_sub = store::find_a2_submission_by_user(pool, asg_id, student_id).await?;
            let target_a2_sub = if let (Some(rid_s), false) = (reviewee_id_param, a_row.anonymous_peer_reviews) {
                if let Ok(rid) = rid_s.parse::<i64>() {
                    store::find_a2_submission_by_user(pool, asg_id, rid).await?
                } else {
                    None
                }
            } else if let Some(aid_s) = anon_asset_param {
                store::find_a2_submission_by_anonymous_id(pool, asg_id, aid_s).await?
            } else {
                current_a2_sub.clone()
            };

            let non_digital = matches!(
                a_row.submission_types.as_deref(),
                Some("none" | "on_paper" | "not_graded")
            );
            let is_submitted = |s: &store::A2SubmissionRow| non_digital || s.submission_type.is_some();
            let peer_review_available = target_a2_sub.as_ref().is_some_and(is_submitted)
                && current_a2_sub.as_ref().is_some_and(is_submitted);
            let peer_review_mode_enabled = target_a2_sub.is_some() && peer_review_mode_param;

            let a2_mark_done = if student_id != uid && in_module {
                mark_done_state(&req, pool, course_id, asg_id, student_id, true).await?
            } else {
                mark_done
            };
            let mod_item_ctx: Option<Value> =
                a2_mark_done.map(|(id, module_id, done)| json!({ "done": done, "id": id, "module_id": module_id }));

            // Log asset access just like Rails `log_asset_access(@assignment, "assignments", @assignment.assignment_group)`
            let ag_code = a_row
                .assignment_group_id
                .map(|gid| format!("assignment_group_{gid}"))
                .unwrap_or_else(|| "unknown".into());
            let _ = canvas_db::courses_rows::log_course_asset_access(
                pool,
                uid,
                course_id,
                course_env.root_account_id,
                &format!("assignment_{asg_id}"),
                "assignments",
                &ag_code,
                // `@context_membership`: get_context's enrollment
                canvas_db::assignments_store::context_enrollment_type(pool, course_id, uid).await?.as_deref(),
                Some(&title),
                now,
            )
            .await;

            let stickers = fenv
                .feature_enabled(&course_target, "submission_stickers")
                .await?;
            let orig_reports = fenv
                .feature_enabled(&site_admin_target, "originality_reports_for_a2")
                .await?;
            let enhanced_rubrics = fenv
                .feature_enabled(&course_target, "enhanced_rubrics")
                .await?;
            let confetti = fenv
                .feature_enabled(&root_target, "confetti_for_assignments")
                .await?;
            let emojis = fenv
                .feature_enabled(&course_target, "submission_comment_emojis")
                .await?;
            let rqd = store::course_restrict_quantitative_data(pool, course_id, course_env.account_id)
                .await?;
            let course_pacing = course_setting_bool(course_env.settings.as_deref(), "enable_course_paces");
            let graphql_sub_id = target_a2_sub
                .as_ref()
                .map(|s| Value::String(B64_STD.encode(format!("Submission-{}", s.id))))
                .unwrap_or(Value::Null);
            let peer_display_name = if a_row.anonymous_peer_reviews {
                Value::String(crate::i18n::t_inferred(&shell.locale, "Anonymous student", &[]))
            } else if let Some(ref s) = target_a2_sub {
                if s.user_id == uid {
                    Value::String(shell.user.name.clone().unwrap_or_default())
                } else {
                    match store::user_name_by_id(pool, s.user_id).await? {
                        Some(n) => Value::String(n),
                        None => Value::Null,
                    }
                }
            } else {
                Value::Null
            };

            let mut env = Map::new();
            env.insert("ASSIGNMENT_POINTS_POSSIBLE".into(), if is_external_tool {
                json!(a_row.points_possible)
            } else {
                Value::Null
            });
            env.insert("media_comment_asset_string".into(), json!(format!("user_{uid}")));
            if is_external_tool && (lock.is_none() || can_update) {
                let tag = rows.external_tool_tags.get(&asg_id)
                    .filter(|t| t.content_type.as_deref().is_none_or(|ty| ty == "ContextExternalTool"));
                let tool = if let Some(tag) = tag {
                    let course = canvas_db::modules_rows::find_course(pool, course_id).await?.ok_or(Fallback::NOT_FOUND)?;
                    let controls = fenv.feature_enabled(&root_target, "lti_registrations_next").await?;
                    crate::routes::lti::tool_finder::course_tag_tool(
                        pool, &course, tag.url.as_deref(), tag.content_id, controls,
                    ).await?
                } else {
                    None
                };
                let settings = crate::routes::lti::settings::parse_settings(tool.as_ref().and_then(|t| t.settings.as_deref()))?;
                env.insert("LTI_TOOL".into(), json!("true"));
                env.insert("LTI_TOOL_ID".into(), json!(tool.as_ref().map(|t| t.id)));
                env.insert("LTI_TOOL_SELECTION_WIDTH".into(), json!(settings.get("selection_width")));
                env.insert("LTI_TOOL_SELECTION_HEIGHT".into(), json!(settings.get("selection_height")));
            }
            if a2_obs.is_student_ctx {
                env.insert("ASSET_PROCESSOR_EULA_LAUNCH_URLS".into(), eula_launch_urls.clone());
            }
            env.insert("OBSERVER_OPTIONS".into(), a2_obs.observer_options);
            env.insert("enrollment_state".into(), enr_state_json);
            env.insert("can_submit_assignment_from_section".into(), json!(can_submit_from_sec));
            env.insert("stickers_enabled".into(), json!(stickers));

            let files_tab_enabled = ctx.tab_enabled(page::nav::TAB_FILES);
            insert_rce_js_env(
                &mut env,
                &RceInputs {
                    pool,
                    test_mode: req.ctx.app.test_mode,
                    domain: &req.host,
                    has_user: true,
                    context: RceContext::Course {
                        account_id: course_env.account_id,
                        can_upload_files: ctx.can("manage_files_add"),
                        can_edit_files: ctx.can("manage_files_edit"),
                        read_as_admin: false,
                        files_tab_enabled,
                    },
                    account_chain: Some(&account_chain),
                },
            )
            .await?;

            env.insert("a2_student_view".into(), json!(true));
            env.insert("peer_review_mode_enabled".into(), json!(peer_review_mode_enabled));
            env.insert("peer_review_available".into(), json!(peer_review_available));
            env.insert("peer_display_name".into(), peer_display_name);
            env.insert("originality_reports_for_a2_enabled".into(), json!(orig_reports));
            env.insert("restrict_quantitative_data".into(), json!(rqd));
            env.insert("grading_scheme".into(), grading_scheme_json);
            env.insert("points_based".into(), json!(gs_points_based));
            env.insert("scaling_factor".into(), json!(gs_scaling_factor));
            env.insert("enhanced_rubrics_enabled".into(), json!(enhanced_rubrics));
            env.insert("course_pacing_enabled".into(), json!(course_pacing));
            env.insert(
                "peer_review_allocation_and_grading".into(),
                json!(pr_alloc && has_pr_sub),
            );
            if peer_review_mode_param {
                let rev_sub_id = current_a2_sub
                    .as_ref()
                    .map(|s| Value::String(B64_STD.encode(format!("Submission-{}", s.id))))
                    .unwrap_or(Value::Null);
                env.insert(
                    "reviewee_id".into(),
                    if a_row.anonymous_peer_reviews {
                        Value::Null
                    } else {
                        reviewee_id_param.map_or(Value::Null, |s| Value::String(s.to_string()))
                    },
                );
                env.insert(
                    "anonymous_asset_id".into(),
                    anon_asset_param.map_or(Value::Null, |s| Value::String(s.to_string())),
                );
                env.insert("REVIEWER_SUBMISSION_ID".into(), rev_sub_id);
            }
            env.insert("belongs_to_unpublished_module".into(), json!(false));
            if let Some(cmi) = mod_item_ctx {
                env.insert("CONTEXT_MODULE_ITEM".into(), cmi);
            }
            if pledge.text.is_some() {
                env.insert("SIMILARITY_PLEDGE".into(), json!({
                    "EULA_URL": pledge.eula, "COMMENTS": pledge.comments, "PLEDGE_TEXT": pledge.text,
                }));
            }
            env.insert("ASSIGNMENT_ID".into(), Value::String(raw_asg.to_string()));
            env.insert("CONFETTI_ENABLED".into(), json!(confetti));
            env.insert("EMOJIS_ENABLED".into(), json!(emojis));
            env.insert("EMOJI_DENY_LIST".into(), emoji_deny_list(&account_chain));
            env.insert("COURSE_ID".into(), json!(course_id));
            env.insert("ISOBSERVER".into(), json!(a2_obs.is_observer));
            env.insert("ORIGINALITY_REPORTS_FOR_A2".into(), json!(orig_reports));
            // `assignment_prereqs`: the lock hash when locked by `unlock_at`, the module
            // item sequence when locked without `can_view`.
            let prereqs = match &lock {
                // a module lock carries its module: `@locked` as a whole
                Some(l) if l.unlock_at.is_some() && l.context_module.is_some() => Value::Object(l.to_json()),
                Some(l) if l.unlock_at.is_some() => {
                    let mut m = Map::new();
                    m.insert("unlock_at".into(), json!(l.unlock_at.map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string())));
                    m.insert("asset_string".into(), json!(l.asset_string));
                    Value::Object(m)
                }
                Some(l) if l.can_view != Some(true) => {
                    // `context_module_sequence_items_by_asset_id(@assignment.id, "Assignment")`
                    let course_row = canvas_db::modules_rows::find_course(pool, course_id)
                        .await?
                        .ok_or(Fallback::NOT_FOUND)?;
                    crate::routes::modules::sequence_items_by_asset_id(
                        &req.ctx,
                        &shell.base_url,
                        false,
                        &course_row,
                        Some(uid),
                        is_admin,
                        "Assignment",
                        &asg_id.to_string(),
                    )
                    .await?
                }
                _ => json!({}),
            };
            env.insert("PREREQS".into(), prereqs);
            env.insert("SUBMISSION_ID".into(), graphql_sub_id);

            let mut flash_now = show_flash_now(&req, &shell.locale);
            if a2_obs.active_enrollment.as_ref().is_some_and(|e| {
                e.workflow_state == "invited" && e.state_based_on_date() == "invited"
            }) {
                let accept_url = format!(
                    "{}/courses/{course_id}/enrollment_invitation?accept=true",
                    shell.base_url
                );
                let html = crate::i18n::t_wrapped(
                    &shell.locale,
                    "",
                    "You'll need to *accept the enrollment invitation* before you can fully participate in this course.",
                    &[],
                    &[&format!("<a data-method=\"POST\" data-url=\"{accept_url}\" href=\"#\">\\1</a>")],
                );
                flash_now.push(("html_notice", html));
            }

            let page = ctx.page_k5_mode(
                &shell,
                Page {
                    flash_now,
                    title: None,
                    js_bundles: vec!["assignments_show_student"],
                    css_bundles: vec!["assignments_2_student"],
                    env,
                    crumbs: vec![
                        Crumb::link(
                            crate::i18n::t(&shell.locale, "crumbs.assignments", "Assignments", &[]),
                            format!("/courses/{course_id}/assignments"),
                        ),
                        Crumb::link(
                            title,
                            format!("{}/courses/{course_id}/assignments/{asg_id}", shell.base_url),
                        ),
                    ],
                    active_tab: Some("assignments".into()),
                    context_in_env: true,
                    content: String::new(),
                    ..Page::default()
                },
            );
            let mut res = page::render(&req, &shell, Page { immersive_reader_page: true, ..page }).await?;
            if let Some(c) = a2_delete_cookie {
                res.headers_mut().append(axum::http::header::SET_COOKIE, c);
            }
            return Ok(res);
        } else {
            a2_fallthrough_obs = Some(a2_obs.observer_options);
            a2_fallthrough_notice = Some("No student is being observed.".into());
        }
      }
    }

    // --- Branch A2: Classic Student / Observer / Public View (`!is_admin`) ---
    if !is_admin {
        return show_classic_student_view(
            &req,
            &shell,
            ctx,
            &fenv,
            &course_target,
            &root_target,
            &site_admin_target,
            &account_target,
            &headers,
            course_id,
            asg_id,
            a_row,
            &course_env,
            &account_chain,
            &account_ids,
            &rows,
            &pledge,
            lock,
            eff_dates,
            can_update,
            can_submit,
            can_read_own_sub,
            pr_alloc,
            a2_student,
            has_pr_sub,
            in_module,
            mark_done,
            borderless,
            has_grading_periods,
            a2_fallthrough_obs,
            a2_fallthrough_notice,
            a2_delete_cookie,
            now,
        )
        .await;
    }

    let me = me.expect("is_admin requires login");

    // AbstractAssignment#low_level_locked_for? with check_policies
    // ignores locks for read_as_admin, as does assignment_lock_info.
    // --- Teacher / Admin Views (A2 Teacher OR Classic Teacher) ---
    let filter_sg_flag = fenv
        .feature_enabled(&root_target, "filter_speed_grader_by_student_group")
        .await?;
    let filter_sg_enabled = filter_sg_flag
        && course_setting_bool(
            course_env.settings.as_deref(),
            "filter_speed_grader_by_student_group",
        )
        && !(a_row.group_category_id.is_some() && !a_row.grade_group_students_individually);
    let student_group_filter = if filter_sg_enabled {
        Some(student_group_filter_env(&req, &shell, &ctx, course_id, course_env.root_account_id, a_row.group_category_id).await?)
    } else {
        None
    };

    let assign_to_tags =
        account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false);
    let can_manage_tags = ctx.can("manage_tags_add")
        || ctx.can("manage_tags_manage")
        || ctx.can("manage_tags_delete");
    let post_grades_flag = fenv.feature_enabled(&course_target, "post_grades").await?;
    let post_to_sis = post_grades_flag
        || store::has_post_grades_lti_tool(pool, course_id, &account_ids).await?;
    let new_sis_integrations = fenv
        .feature_enabled(&account_target, "new_sis_integrations")
        .await?;
    let sis_syncing = account_inherited_bool(&account_chain, "sis_syncing", false);
    let sis_due_date_flag =
        account_inherited_bool(&account_chain, "sis_require_assignment_due_date", false);
    let due_date_required = sis_syncing && sis_due_date_flag && new_sis_integrations;

    let root_og = root_outcome_group_json_for_course(
        &req,
        course_id,
        course_env.name.as_deref(),
        course_env.root_account_id,
        ctx.can("manage_outcomes"),
    )
    .await?;
    let sections = penv::active_course_sections(pool, course_id).await?;
    let user_sub = store::find_user_submission_page(pool, asg_id, me).await?;
    let own = if can_read_own_sub && ctx.can("read_grades") {
        store::find_student_submission_for_page(pool, asg_id, me).await?
            .filter(|s| submission_is_graded(s) || s.submission_type.is_some())
    } else {
        None
    };
    if let Some(sub) = &own {
        // write-safety: see enqueue_submission_module_action
        enqueue_submission_module_action(pool, req.ctx.app.test_mode, sub.id, now).await?;
    }

    let large_roster_default =
        account_inherited_bool(&account_chain, "large_course_rosters", false);
    let large_roster = course_inherited_bool(
        course_env.settings.as_deref(),
        &account_chain,
        "large_roster",
        large_roster_default,
    );
    let can_view_sg_link = !large_roster
        && a_row.grading_type.as_deref() != Some("not_graded")
        && (ctx.can("manage_grades") || ctx.can("view_all_grades"));

    let mut env = Map::new();
    env.insert("ASSIGNMENT_POINTS_POSSIBLE".into(), Value::Null);
    env.insert(
        "media_comment_asset_string".into(),
        Value::String(format!("user_{me}")),
    );
    env.insert("COURSE_ID".into(), json!(course_id));
    env.insert(
        "MODULE_ITEM_ID".into(),
        req.params
            .get("module_item_id")
            .map_or(Value::Null, |s| Value::String(s.to_string())),
    );
    env.insert("ROOT_OUTCOME_GROUP".into(), root_og);
    env.insert("HAS_GRADING_PERIODS".into(), json!(has_grading_periods));
    env.insert("VALID_DATE_RANGE".into(), course_date_range_json(&course_env));
    env.insert("POST_TO_SIS".into(), json!(post_to_sis));
    env.insert("DUE_DATE_REQUIRED_FOR_ACCOUNT".into(), json!(due_date_required));
    env.insert(
        "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
        json!(assign_to_tags),
    );
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(can_manage_tags),
    );
    env.insert(
        "PEER_REVIEW_ALLOCATION_AND_GRADING_ENABLED".into(),
        json!(pr_alloc),
    );
    env.insert("HAS_PEER_REVIEW_SUB_ASSIGNMENT".into(), json!(has_pr_sub));
    env.insert(
        "CAN_EDIT_ASSIGNMENTS".into(),
        json!(ctx.can("manage_assignments_edit")),
    );
    env.insert("SECTION_LIST".into(), section_list_json(&sections, true));
    if let Some(ref s) = user_sub {
        env.insert("SUBMISSION_ID".into(), json!(s.id));
    }
    let a11y_checker = (fenv.feature_enabled(&account_target, "a11y_checker").await?
        && fenv.feature_enabled(&course_target, "a11y_checker_eap").await?)
        || fenv.feature_enabled(&account_target, "a11y_checker_ga1").await?;
    // `!submission&.has_submission? && @assignment.annotated_document?`
    let annotated_document = a_row.submission_types.as_deref().is_some_and(|t| t.contains("student_annotation"));
    let first_annotation_submission =
        annotated_document && !user_sub.as_ref().is_some_and(|s| s.submission_type.is_some());
    env.insert("FIRST_ANNOTATION_SUBMISSION".into(), json!(first_annotation_submission));
    env.insert(
        "SETTINGS".into(),
        json!({
            "open_registration": false,
            "collapse_global_nav": if shell.anonymous { Value::Null } else { json!(shell.prefs.truthy("collapse_global_nav")) },
            "release_notes_badge_disabled": if shell.anonymous { Value::Null } else { json!(false) },
            "can_add_pronouns": shell.root_settings.truthy("can_add_pronouns"),
            "show_sections_in_course_tray": shell.root_settings.not_false("show_sections_in_course_tray"),
            "enable_content_a11y_checker": a11y_checker,
            "suppress_assignments": shell.root_settings.truthy("suppress_assignments"),
            "filter_speed_grader_by_student_group": filter_sg_enabled,
        }),
    );
    if let Some((cats, selected)) = student_group_filter {
        env.insert("group_categories".into(), cats);
        if let Some(sel) = selected {
            env.insert("selected_student_group_id".into(), sel);
        }
    }
    if can_view_sg_link && a_row.workflow_state != "unpublished" {
        env.insert(
            "speed_grader_url".into(),
            Value::String(format!(
                "/courses/{course_id}/gradebook/speed_grader?assignment_id={asg_id}"
            )),
        );
    }
    if is_external_tool {
        // `content_tag_redirect` runs before the RCE env and the A2 teacher views
        let desc = rewrite_assignment_description(
            &req,
            &shell,
            &fenv,
            &root_target,
            course_id,
            asg_id,
            a_row.description.as_deref().unwrap_or(""),
            Some(me),
            false,
        )
        .await?;
        let active = super::rubric_views::load_active_rubric(&req, &shell, pool, &ctx, course_id, asg_id).await?;
        let rqd = store::course_restrict_quantitative_data(pool, course_id, course_env.account_id).await?;
        let sidebar = if !is_quiz_lti && own.is_some() {
            let zones = ShowZones::load(pool, &shell, course_id, course_env.root_account_id, now).await?;
            Some(submission_sidebar(&req, &ctx, &fenv, course_id, a_row, own.as_ref(), &zones, rqd).await?)
        } else {
            None
        };
        let rubrics = tool_page::rubrics(
            &req, &shell, &ctx, &fenv, &course_target, &root_target, &site_admin_target,
            a_row, active.as_ref(), can_update, a2_student, is_quiz_lti, in_module, false,
            own.as_ref(), &mut env,
        ).await?;
        let overview = if ctx.can("participate_as_student") {
            let zones = ShowZones::load(pool, &shell, course_id, course_env.root_account_id, now).await?;
            let paces = course_setting_bool(course_env.settings.as_deref(), "enable_course_paces");
            Some(tool_overview(a_row, eff_dates, paces, &zones, rqd, own.as_ref()))
        } else {
            None
        };
        let quiz_return_url = if is_quiz_lti {
            let referer = headers.get(axum::http::header::REFERER).and_then(|v| v.to_str().ok());
            tool_page::quiz_return_url(&shell, &fenv, &root_target, course_id, referer).await?
        } else {
            None
        };
        let page = tool_page::ToolPage {
            course_id,
            assignment_id: asg_id,
            assignment_group_id: a_row.assignment_group_id,
            title: &title,
            points_possible: a_row.points_possible,
            lti_context_id: a_row.lti_context_id.as_deref(),
            submission_types: a_row.submission_types.as_deref().unwrap_or(""),
            omit_from_final_grade: a_row.omit_from_final_grade,
            description: &desc,
            overview,
            can_update,
            can_edit_assignments: ctx.can("manage_assignments_edit"),
            can_view_sg_link,
            rubrics,
            sidebar,
            xhr: page::error_pages::is_xhr(&headers),
            quiz_lti: is_quiz_lti,
            quiz_return_url,
            module_tag_id: if in_module { canvas_db::lti13_launch::assignment_first_module_tag_id(pool, asg_id).await? } else { None },
            mark_done,
            borderless,
            env,
        };
        return tool_page::render(&req, &shell, ctx, page).await;
    }

    let files_tab_enabled = ctx.tab_enabled(page::nav::TAB_FILES);
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &req.host,
            has_user: true,
            context: RceContext::Course {
                account_id: course_env.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: true,
                files_tab_enabled,
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;
    env.insert("ASSIGNMENT_ID".into(), json!(asg_id));
    env.insert("PREREQS".into(), json!({}));

    // Log asset access, only once no Fallback can follow, so Rails doesn't log it twice.
    let ag_code = a_row
        .assignment_group_id
        .map(|gid| format!("assignment_group_{gid}"))
        .unwrap_or_else(|| "unknown".into());
    let asset_code = format!("assignment_{asg_id}");
    let log_title = title.clone();
    // `@context_membership`: get_context's enrollment
    let membership = canvas_db::assignments_store::context_enrollment_type(pool, course_id, me).await?;
    let log_access = || {
        canvas_db::courses_rows::log_course_asset_access(
            pool,
            me,
            course_id,
            course_env.root_account_id,
            &asset_code,
            "assignments",
            &ag_code,
            membership.as_deref(),
            Some(&log_title),
            now,
        )
    };

    let student_view_button = ctx
        .can("use_student_view")
        .then(|| format!("/courses/{course_id}/student_view/1"));

    // --- Branch B: A2 Teacher View ---
    if a2_teacher && a2_param_ok {
        let page = ctx.page_k5_mode(
            &shell,
            Page {
                flash_now: show_flash_now(&req, &shell.locale),
                title: Some(title.clone()),
                js_bundles: vec!["assignments_show_teacher_deprecated"],
                css_bundles: vec!["assignments_2_teacher"],
                env,
                crumbs: vec![
                    Crumb::link(
                        crate::i18n::t(&shell.locale, "crumbs.assignments", "Assignments", &[]),
                        format!("/courses/{course_id}/assignments"),
                    ),
                    Crumb::link(
                        title,
                        format!("{}/courses/{course_id}/assignments/{asg_id}", shell.base_url),
                    ),
                ],
                active_tab: Some("assignments".into()),
                context_in_env: true,
                content: String::new(),
                student_view_button,
                ..Page::default()
            },
        );
        let resp = page::render(&req, &shell, Page { immersive_reader_page: true, ..page }).await?;
        let _ = log_access().await;
        return Ok(resp);
    }
    if a2_enh_teacher {
        let page = ctx.page_k5_mode(
            &shell,
            Page {
                flash_now: show_flash_now(&req, &shell.locale),
                title: Some(title.clone()),
                js_bundles: vec!["assignments_show_teacher"],
                css_bundles: vec!["assignment_enhancements_teacher_view"],
                env,
                crumbs: vec![
                    Crumb::link(
                        crate::i18n::t(&shell.locale, "crumbs.assignments", "Assignments", &[]),
                        format!("/courses/{course_id}/assignments"),
                    ),
                    Crumb::link(
                        title,
                        format!("{}/courses/{course_id}/assignments/{asg_id}", shell.base_url),
                    ),
                ],
                active_tab: Some("assignments".into()),
                context_in_env: true,
                content: String::new(),
                student_view_button,
                ..Page::default()
            },
        );
        let resp = page::render(&req, &shell, Page { immersive_reader_page: true, ..page }).await?;
        let _ = log_access().await;
        return Ok(resp);
    }

    // --- Branch C: Classic Teacher View ---
    let l = shell.locale.as_str();
    let active_rubric =
        super::rubric_views::load_active_rubric(&req, &shell, pool, &ctx, course_id, asg_id).await?;
    let has_active_rubric = active_rubric.is_some();
    let enh_rubrics_site = fenv
        .feature_enabled(&site_admin_target, "enhanced_rubrics_assignments")
        .await?;
    let enh_rubrics_course = fenv
        .feature_enabled(&course_target, "enhanced_rubrics")
        .await?;
    let enhanced_rubrics = enh_rubrics_site && enh_rubrics_course;
    // `mastery_scales_js_env`
    let mastery_scales = fenv.feature_enabled(&root_target, "account_level_mastery_scales").await?;
    crate::routes::outcomes_rubrics::html::insert_mastery_scales_js_env(
        &mut env,
        &req,
        mastery_scales,
        "Course",
        course_id,
        course_env.account_id,
    )
    .await?;
    // `@external_tools`: the `homework_submission` tools for an upload or URL assignment
    let hw_tools = if a_row
        .submission_types
        .as_deref()
        .is_some_and(|st| st.contains("online_upload") || st.contains("online_url"))
    {
        external_tools_display_hashes(
            pool,
            &shell.base_url,
            "homework_submission",
            ToolContext::Course(course_id),
            &account_ids,
            &[],
            |r: &str| ctx.try_can(r),
        )
        .await?
    } else {
        vec![]
    };
    let (hw_tool_tabs, external_tools_json) =
        tool_page::homework_tools(&req, &shell, course_env.account_id, course_env.root_account_id, &hw_tools).await?;
    // `_submit_assignment` renders for a teacher who can also submit
    let submit = if can_submit {
        Some(submit_form(&req, &fenv, &course_target, &root_target, &course_env, &account_chain, a_row, me, &hw_tool_tabs, l).await?)
    } else {
        None
    };
    // `assignment_submission_button` in the teacher header, from `@current_user_submission`
    let st_raw = a_row.submission_types.as_deref().unwrap_or("");
    let expects_submission = !st_raw.is_empty()
        && !matches!(st_raw, "on_paper" | "external_tool" | "none" | "not_graded" | "wiki_page");
    let (show_submit_button, submit_button_text, submit_late_class, submit_disabled) = if can_submit && expects_submission {
        let raw_sub = store::find_student_submission_for_page(pool, asg_id, me).await?;
        let cur = if can_read_own_sub && ctx.can("read_grades") {
            raw_sub.as_ref().filter(|s| submission_is_graded(s) || s.submission_type.is_some())
        } else {
            None
        };
        let attempts_left = cur.and_then(|s| {
            a_row
                .allowed_attempts
                .filter(|&n| n > 0)
                .map(|n| (n + s.extra_attempts.unwrap_or(0) - s.attempt.unwrap_or(0)).max(0))
        });
        (
            true,
            if cur.is_some_and(|s| s.submission_type.is_some()) { "New Attempt" } else { "Start Assignment" },
            if cur.is_some_and(|s| submission_is_late(s, now)) { "late" } else { "" },
            attempts_left == Some(0),
        )
    } else {
        (false, "", "", false)
    };
    let has_reupload_progress = store::assignment_has_reupload_progress(pool, asg_id).await?;
    let desc_raw = a_row.description.as_deref().unwrap_or("");
    let desc_rewritten = rewrite_assignment_description(
        &req,
        &shell,
        &fenv,
        &root_target,
        course_id,
        asg_id,
        desc_raw,
        Some(me),
        true,
    )
    .await?;
    let active_ovs: Vec<&adb::AssignmentOverride> = rows
        .overrides
        .iter()
        .filter(|o| o.assignment_id == Some(asg_id) && o.workflow_state == "active")
        .collect();
    let zones = ShowZones::load(pool, &shell, course_id, course_env.root_account_id, now).await?;

    let tool_ctx = ToolContext::Course(course_id);
    let can_right = |r: &str| ctx.try_can(r);
    let assignment_menu_tools = external_tools_display_hashes(
        pool,
        &shell.base_url,
        "assignment_menu",
        tool_ctx,
        &account_ids,
        &[],
        can_right,
    )
    .await?;
    // `external_tools_menu_items(@assignment_menu_tools, in_list: true,
    // url_params: {assignments: [id]})`, rendered in the teacher's menu
    let assignment_menu_html = assignment_menu_items(&assignment_menu_tools, asg_id);

    let confetti = fenv
        .feature_enabled(&root_target, "confetti_for_assignments")
        .await?;
    let emojis = fenv
        .feature_enabled(&course_target, "submission_comment_emojis")
        .await?;
    let outcomes_decay = fenv
        .feature_enabled(&root_target, "outcomes_new_decaying_average_calculation")
        .await?;
    let can_manage_groups = ctx.can("manage_groups_add") || ctx.can("manage_groups_manage");
    let show_additional_sg = fenv
        .feature_enabled(&site_admin_target, "additional_speedgrader_links")
        .await?;

    env.insert("EULA_URL".into(), json!(pledge.eula));
    env.insert("EXTERNAL_TOOLS".into(), external_tools_json);
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "context": {
                "read_as_admin": is_admin,
                "manage_assignments_edit": ctx.can("manage_assignments_edit"),
            },
            "assignment": {
                "update": can_update,
                "submit": can_submit,
            },
            "can_manage_groups": can_manage_groups,
            "manage_rubrics": can_update,
        }),
    );
    env.insert("SIMILARITY_PLEDGE".into(), json!(pledge.text));
    env.insert("CONFETTI_ENABLED".into(), json!(confetti));
    env.insert("EMOJIS_ENABLED".into(), json!(emojis));
    env.insert("EMOJI_DENY_LIST".into(), emoji_deny_list(&account_chain));
    env.insert(
        "USER_ASSET_STRING".into(),
        Value::String(format!("user_{me}")),
    );
    env.insert(
        "OUTCOMES_NEW_DECAYING_AVERAGE_CALCULATION".into(),
        json!(outcomes_decay),
    );
    if let Some(due_time) =
        course_inherited_string(course_env.settings.as_deref(), &account_chain, "default_due_time")
    {
        if !due_time.is_empty() {
            env.insert("DEFAULT_DUE_TIME".into(), json!(due_time));
        }
    }
    if enhanced_rubrics {
        let rubric_self_assess = enh_rubrics_course
            && a2_student
            && fenv
                .feature_enabled(&root_target, "rubric_self_assessment")
                .await?;
        let ai_rubrics = enh_rubrics_course
            && fenv.feature_enabled(&root_target, "ai_rubrics").await?;
        super::rubric_views::insert_enhanced_rubrics_env(
            &mut env,
            pool,
            a_row,
            active_rubric.as_ref(),
            now,
            ai_rubrics,
            rubric_self_assess,
        )
        .await?;
    }
    env.insert(
        "AI_FEEDBACK_LINK".into(),
        json!("https://inst.bid/ai/feedback"),
    );
    if let Some(mc) = super::blueprint::master_course_data(pool, course_id, asg_id, is_admin).await? {
        env.insert("MASTER_COURSE_DATA".into(), mc);
    }

    // the teacher can update, so the assignment is unlocked;
    // `ConditionalRelease::Service.triggers_mastery_paths?` for the sidebar
    let triggers_mastery_paths = insert_show_conditional_release_env(
        &mut env,
        pool,
        &course_env,
        &account_chain,
        &account_ids,
        index_meta.grading_standard_id,
        a_row,
        asg_id,
        true,
        now,
    )
    .await?;

    // `OverrideListPresenter#visible_due_dates`: we are inside the `is_admin`
    // (`read_as_admin`) branch so full admin visibility applies.
    let limited_viewer = store::viewer_limited_to_sections(pool, course_id, me).await?;
    let can_manage = ["manage_assignments_add", "manage_assignments_edit", "manage_assignments_delete"]
        .iter()
        .any(|r| ctx.can(r));
    // `ConditionalRelease::Service.enabled_in_context?` keeps Noop overrides
    let cr_enabled = course_inherited_bool(
        course_env.settings.as_deref(),
        &account_chain,
        "conditional_release",
        false,
    );
    let (ov_rows, viewer_due_at) =
        override_list_rows(pool, course_id, asg_id, a_row, !active_ovs.is_empty(), can_manage, cr_enabled, limited_viewer, me, &zones, l).await?;

    // Sidebar data
    let can_view_grades = ctx.can("view_all_grades");
    let mut submitted_count = 0usize;
    let mut graded_count = 0usize;
    let mut resubmitted_count = 0usize;
    let mut downloadable = false;
    if can_view_grades || can_grade {
        // `apply_enrollment_visibility(@context.all_student_enrollments, @current_user)`
        let vis_rows = canvas_db::gradebook_rows::user_course_visibilities(pool, course_id, me).await?;
        let has_admin = ["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"]
            .iter()
            .any(|r| ctx.can(r));
        let vis = canvas_db::gradebook_rows::EnrollmentVisibilityFilter::from_rights(me, &vis_rows, ctx.can("read_roster"), has_admin);
        let student_ids = store::visible_all_student_user_ids(pool, course_id, &vis).await?;
        let subs = store::assignment_sidebar_submissions(pool, asg_id, &student_ids).await?;
        submitted_count = subs.len();
        // `downloadable_submissions?` asks `@context.student_enrollments`
        // (no concluded students), or a group assignment's representatives
        let downloadable_ids = if subs.is_empty() {
            vec![]
        } else if let Some(gc_id) = a_row.group_category_id.filter(|_| !a_row.grade_group_students_individually) {
            let visible_assigned = if a_row.only_visible_to_overrides || in_module {
                let vneed = AssignmentNeed {
                    course: Some(course_id),
                    assignments: vec![asg_id],
                    include_visibility: true,
                    ..AssignmentNeed::default()
                };
                let vrows = AssignmentRows::load(pool, &vneed, shell.root.id, now).await?;
                let (mut vgscope, vcw_scope) = vrows.policy_scopes(None, shell.root.id);
                vgscope.accounts.push(AccountId(shell.site_admin));
                let mut vfacts = load_groups(pool, &vgscope).await?;
                load_coursework(pool, &mut vfacts, &vcw_scope).await?;
                let mut vpflags = PolicyFlags::new(&req.ctx.app.flags);
                let vis_ids: Vec<i64> = vpflags
                    .settle(&fenv, |features| {
                        let p = Policy::new(&vfacts, features, now);
                        let v = View {
                            p: &p,
                            rows: &vrows.base,
                            viewer: None,
                            domain_root: shell.root.id,
                            origin: &shell.base_url,
                        };
                        let av = AssignmentView {
                            view: &v,
                            rows: &vrows,
                            encryption_key: &enc_key,
                            jwt_key,
                        };
                        let va = &vrows.assignments[&asg_id];
                        student_ids
                            .iter()
                            .copied()
                            .filter(|&uid| av.assignment_visible_to_student(va, uid, false))
                            .collect::<Vec<_>>()
                    })
                    .await?;
                Some(vis_ids)
            } else {
                None
            };
            store::assignment_group_representative_ids(
                pool,
                course_id,
                asg_id,
                gc_id,
                &vis,
                visible_assigned.as_deref(),
            )
            .await?
        } else {
            store::visible_active_student_user_ids(pool, course_id, &vis).await?
        };
        let downloadable_subs = store::assignment_sidebar_submissions(pool, asg_id, &downloadable_ids).await?;
        downloadable = downloadable_subs.iter().any(|s| {
            matches!(s.submission_type.as_deref(), Some("online_upload" | "online_url" | "online_text_entry"))
        });
        for s in &subs {
            // `Submission#graded?`: `excused || (!!score && workflow_state == "graded")`
            let is_graded = s.excused == Some(true) || (s.score.is_some() && s.workflow_state == "graded");
            if is_graded {
                graded_count += 1;
            }
            if is_graded && s.grade_matches_current_submission == Some(false) {
                resubmitted_count += 1;
            }
        }
    }
    let st_supports_dl = a_row.submission_types.as_deref().is_some_and(|st| {
        st.contains("online_upload") || st.contains("online_text_entry") || st.contains("online_url")
    });
    let show_download_submissions = submitted_count > 0 && st_supports_dl && downloadable;
    let submissions_downloaded = if show_download_submissions {
        store::assignment_submissions_downloads(pool, asg_id).await? > 0
    } else {
        false
    };

    let show_moderation_link = if asg_page.moderated_grading {
        let acct_sf =
            account_allows_right(&req, &shell, course_env.account_id, "select_final_grade").await?;
        asg_page.final_grader_id == Some(me) || acct_sf
    } else {
        false
    };
    let published = a_row.workflow_state == "published";
    let can_direct_share = ctx.can("direct_share");
    let can_link_to_sg = show_additional_sg && can_view_sg_link;
    // `@assignment_menu_tools.present? || @can_direct_share`
    let show_more_menu = can_direct_share || !assignment_menu_html.is_empty();
    let show_peer_review_widget = can_grade && pr_alloc && a_row.peer_reviews && has_pr_sub;
    let show_legacy_pr_link = can_grade && a_row.peer_reviews && (!pr_alloc || !has_pr_sub);
    let show_paces_notice =
        course_setting_bool(course_env.settings.as_deref(), "enable_course_paces") && in_module;
    let description_html = if desc_raw.trim().is_empty() {
        crate::i18n::t_inferred(l, "No additional details were added for this assignment.", &[])
    } else {
        desc_rewritten
    };
    // `allowed_extensions.to_sentence` when the assignment takes uploads
    let file_types_display = if a_row.submission_types.as_deref().is_some_and(|st| st.contains("online_upload")) {
        let exts = allowed_extensions(a_row)?;
        to_sentence(l, &exts.iter().map(String::as_str).collect::<Vec<_>>(), false)
    } else {
        None
    };
    let allowed_attempts = a_row.allowed_attempts.filter(|&n| n > 0);
    // the sidebar shows `@assignment`, overridden for the viewer
    let due_timestamp = viewer_due_at.map_or(0, |d| d.and_utc().timestamp());
    let due_date_string = viewer_due_at
        .map(|d| zones.local(d).format("%m/%d/%Y").to_string())
        .unwrap_or_default();
    let due_time_string = viewer_due_at
        .map(|d| zones.local(d).format("%I:%M%p").to_string().to_lowercase())
        .unwrap_or_default();

    let asset_manifest = assets::get().map_err(Fallback)?;
    let find_png = asset_manifest
        .url_for("images/find.png")
        .unwrap_or_else(|| "/images/find.png".into());
    let rubric_comment_png = asset_manifest
        .url_for("images/rubric_comment.png")
        .unwrap_or_else(|| "/images/rubric_comment.png".into());

    let non_scoring_rubrics = fenv
        .feature_enabled(&root_target, "non_scoring_rubrics")
        .await?;
    let range_rating_enabled = fenv
        .feature_enabled(&root_target, "rubric_criterion_range")
        .await?;
    let show_grading = !matches!(
        a_row.submission_types.as_deref(),
        Some("online_quiz" | "not_graded")
    );
    let legacy_rubrics_html = if !enhanced_rubrics {
        let active_rubric_html = if let Some(ref ar) = active_rubric {
            super::rubric_views::render_active_rubric_html(
                pool,
                templates(),
                ar,
                &super::rubric_views::RenderRubricOpts {
                    course_id,
                    base_url: &shell.base_url,
                    locale: &shell.locale,
                    find_png: &find_png,
                    rubric_comment_png: &rubric_comment_png,
                    editable: can_update,
                    edit_view: ar.can_update_assoc,
                    restrict_quantitative_data: false,
                    non_scoring_rubrics,
                    range_rating_enabled,
                    show_grading_checkbox: show_grading,
                    viewer_is_student: store::user_has_active_student_enrollment(pool, course_id, me).await?,
                },
            )
            .await?
        } else {
            String::new()
        };
        template("rubrics_component.html")
            .render(context! {
                course_id => course_id,
                assignment_id => asg_id,
                base_url => &shell.base_url,
                find_png => &find_png,
                rubric_comment_png => &rubric_comment_png,
                has_module_tags => in_module,
                can_update => can_update,
                non_scoring_rubrics => non_scoring_rubrics,
                show_grading => show_grading,
                show_external_tools_div => true,
                active_rubric_html => &active_rubric_html,
                has_active_rubric => has_active_rubric,
                locale => l,
            })
            .map_err(|e| Fallback::template_error("rubrics_component", &e))?
    } else {
        String::new()
    };

    let content = template("show_teacher.html")
        .render(context! {
            annotated_document => annotated_document,
            first_annotation_submission => first_annotation_submission,
            annotatable_attachment_id => a_row.annotatable_attachment_id,
            omit_from_final_grade => a_row.omit_from_final_grade,
            title => &title,
            assignment_id => asg_id,
            course_id => course_id,
            base_url => &shell.base_url,
            published => published,
            can_publish_toggle => can_update,
            can_manage_assign_to => can_manage_assign_to,
            points_possible_attr => ruby_round_if_whole_attr(a_row.points_possible),
            can_manage_assignments_edit => ctx.can("manage_assignments_edit"),
            can_update => can_update,
            show_moderation_link => show_moderation_link,
            show_more_menu => show_more_menu,
            can_link_to_speed_grader => can_link_to_sg,
            can_direct_share => can_direct_share,
            assignment_menu_html => &assignment_menu_html,
            description_html => &description_html,
            restrict_quantitative_data => false,
            points_display => format_points_display(l, a_row.points_possible),
            turnitin_active => pledge.turnitin,
            vericite_active => pledge.vericite,
            pledge_text => &pledge.text,
            eula_url => &pledge.eula,
            turnitin_comments => a_row.turnitin_enabled.then_some(pledge.comments.as_deref()).flatten(),
            vericite_comments => a_row.vericite_enabled.then_some(pledge.comments.as_deref()).flatten(),
            submitting_display => readable_submission_types(l, a_row.submission_types.as_deref()).unwrap_or_else(|| crate::i18n::t(l, "assignments.show.no_submission", "Nothing", &[])),
            file_types_display => file_types_display,
            allowed_attempts => allowed_attempts,
            show_paces_notice => show_paces_notice,
            override_rows => ov_rows,
            enhanced_rubrics => enhanced_rubrics,
            show_rubric_section => can_update,
            has_active_rubric => has_active_rubric,
            show_peer_review_widget => show_peer_review_widget,
            due_timestamp => due_timestamp,
            due_date_string => &due_date_string,
            due_time_string => &due_time_string,
            legacy_rubrics_html => &legacy_rubrics_html,
            show_rubric_self_assessment => false,
            has_module_tags => in_module,
            locale => l,
            show_submit_button => show_submit_button,
            submit_button_text => crate::i18n::t_inferred(l, submit_button_text, &[]),
            submit_late_class => submit_late_class,
            submit_disabled => submit_disabled,
            ..submit.as_ref().map(|f| f.ctx.clone()).unwrap_or_default()
        })
        .map_err(|e| Fallback::template_error("show_teacher", &e))?;

    let ajax_loader_small_url = if show_download_submissions {
        assets::get()
            .map_err(Fallback)?
            .path_to_asset("images/ajax-loader-small.gif")
    } else {
        String::new()
    };
    let right_side = template("show_sidebar.html")
        .render(context! {
            course_id => course_id,
            assignment_id => asg_id,
            can_view_grades => can_view_grades,
            can_grade => can_grade,
            has_reupload_progress => has_reupload_progress,
            can_view_speed_grader_link => can_view_sg_link,
            show_download_submissions => show_download_submissions,
            submissions_downloaded => submissions_downloaded,
            ajax_loader_small_url => ajax_loader_small_url,
            csrf_input => syllabus_csrf_input(&req),
            show_legacy_peer_reviews_link => show_legacy_pr_link,
            submitted_count => submitted_count,
            graded_count => graded_count,
            resubmitted_count => resubmitted_count,
            show_crs_graphs => ctx.can("view_all_grades") && triggers_mastery_paths,
            download_message_html => crate::i18n::mt(l, "submissions.submission_download.download_message", "**Your student submissions are being gathered** and compressed into a zip file. This may take some time, depending on the size and number of submission files.", &[]),
            reupload_message_html => crate::i18n::mt(l, &crate::i18n::inferred_key(REUPLOAD_MESSAGE).unwrap_or_default(), REUPLOAD_MESSAGE, &[]),
            resubmission_count_text => crate::i18n::t_count(l, "assignments.grade_assignment.resubmission_count", "1 Ungraded Re-submission", "%{count} Ungraded Re-submissions", resubmitted_count as i64, &[]),
            locale => l,
        })
        .map_err(|e| Fallback::template_error("show_sidebar", &e))?;

    let (mut js_bundles, mut css_bundles) = if enhanced_rubrics {
        (vec!["assignment_show"], vec!["assignments"])
    } else if can_update {
        (
            vec!["assignment_show", "edit_rubric"],
            vec!["assignments", "learning_outcomes", "side_tabs_table"],
        )
    } else {
        (
            vec!["assignment_show", "edit_rubric"],
            vec!["assignments", "learning_outcomes"],
        )
    };
    // `submissions/_submission_download` (in the sidebar) calls `js_bundle :submission_download`
    if show_download_submissions {
        js_bundles.insert(1, "submission_download");
    }
    if let Some(f) = &submit {
        // `_submit_assignment` renders after the details, before the rubrics component
        let mut at = 1 + usize::from(show_download_submissions);
        js_bundles.insert(at, "submit_assignment");
        if f.reminder_bundle {
            at += 1;
            js_bundles.insert(at, "group_submission_reminder");
        }
        css_bundles.insert(1, "tinymce");
        env.insert("SUBMIT_ASSIGNMENT".into(), f.env.clone());
    }
    // the view's rubric partial adds this after the controller's env and the
    // submit partial's
    if !enhanced_rubrics && can_update {
        env.insert(
            "context_rubric_associations_url".into(),
            Value::String(format!("/courses/{course_id}/rubric_associations")),
        );
    }
    // `asset_processor_eula_js_env`: only when `@context_enrollment` is a student's
    if store::context_enrollment_type(pool, course_id, me)
        .await?
        .is_some_and(|t| matches!(t.as_str(), "StudentEnrollment" | "StudentViewEnrollment"))
    {
        env.insert("ASSET_PROCESSOR_EULA_LAUNCH_URLS".into(), eula_launch_urls.clone());
    }

    let page = ctx.page_k5_mode(
        &shell,
        Page {
            flash_now: show_flash_now(&req, &shell.locale),
            title: Some(title.clone()),
            js_bundles,
            css_bundles,
            env,
            crumbs: vec![
                Crumb::link(
                    crate::i18n::t(l, "crumbs.assignments", "Assignments", &[]),
                    format!("/courses/{course_id}/assignments"),
                ),
                Crumb::link(
                    title,
                    format!("{}/courses/{course_id}/assignments/{asg_id}", shell.base_url),
                ),
            ],
            active_tab: Some("assignments".into()),
            context_in_env: true,
            content,
            right_side: Some(right_side),
            student_view_button,
            ..Page::default()
        },
    );
    let resp = page::render(&req, &shell, Page { immersive_reader_page: true, ..page }).await?;
    let _ = log_access().await;
    Ok(resp)
}

/// Canvas::LockExplanation for the classic show template. The controller
/// removes lock_at when unlock_at is present before rendering this view.
fn assignment_lock_explanation(
    info: &canvas_serializers::locked_for::LockInfo,
    zones: &ShowZones,
    origin: &str,
    course_id: i64,
) -> String {
    use crate::i18n::t_wrapped;
    let l = &zones.locale;
    if let Some(unlock) = info.unlock_at {
        return t_wrapped(l, "messages.assignment_locked_until",
            "This assignment is locked until %{date}.", &[("date", &zones.datetime(unlock))], &[]);
    }
    if let Some(lock) = info.lock_at {
        return t_wrapped(l, "messages.assignment_locked_at",
            "This assignment was locked %{at}.", &[("at", &zones.datetime(lock))], &[]);
    }
    let Some(cm) = &info.context_module else {
        return t_wrapped(l, "messages.assignment_locked", "This assignment is currently locked.", &[], &[]);
    };
    if cm.workflow_state == "unpublished" {
        return t_wrapped(l, "messages.assignment_unpublished_module",
            "This assignment is part of an unpublished module and is not available yet.", &[], &[]);
    }
    let name = cm.name.as_deref().unwrap_or_default();
    let mut html = if let Some(unlock) = cm.unlock_at.filter(|t| *t > zones.now) {
        t_wrapped(l, "messages.assignment_module_time_locked",
            "This assignment is part of the module *%{module}*, which is locked until %{time}.",
            &[("module", name), ("time", &zones.datetime(unlock))], &["<b>\\1</b>"])
    } else {
        t_wrapped(l, "messages.assignment_locked_module",
            "This assignment is part of the module *%{module}* and hasn't been unlocked yet.",
            &[("module", name)], &["<b>\\1</b>"])
    };
    canvas_serializers::locked_for::append_prerequisites(
        &mut html, origin, course_id, cm.id, &info.asset_string,
        |wrapper| t_wrapped(l, "messages.visit_modules_page",
            "*Visit the course modules page for information on how to unlock this content.*", &[], &[wrapper]),
    );
    html
}

fn parse_comma_ids(raw: Option<&str>) -> Vec<i64> {
    let Some(s) = raw else { return vec![] };
    s.split(',')
        .filter_map(|p| p.trim().parse::<i64>().ok())
        .collect()
}

/// `TextHelper#readable_duration`.
fn readable_duration(l: &str, total_seconds: i64) -> String {
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let tc = crate::i18n::t_count_inferred;
    if hours >= 1 && minutes == 0 {
        tc(l, "1 hour", "%{count} hours", hours, &[])
    } else if hours > 1 {
        let h = hours.to_string();
        tc(l, "%{hours} hours and 1 minute", "%{hours} hours and %{count} minutes", minutes, &[("hours", &h)])
    } else if hours == 1 {
        tc(l, "1 hour and 1 minute", "1 hour and %{count} minutes", minutes, &[])
    } else if minutes >= 1 {
        tc(l, "1 minute", "%{count} minutes", minutes, &[])
    } else {
        crate::i18n::t_inferred(l, "less than a minute", &[])
    }
}

/// `assignments/_student_assignment_overview` on the tool page.
fn tool_overview(
    a_row: &adb::Assignment,
    (unlock_at, lock_at, due_at): (Option<NaiveDateTime>, Option<NaiveDateTime>, Option<NaiveDateTime>),
    enable_course_paces: bool,
    zones: &ShowZones,
    rqd: bool,
    sub: Option<&store::StudentSubmissionPageRow>,
) -> tool_page::Overview {
    let (available, duration) = format_available_dates(unlock_at, lock_at, enable_course_paces, zones);
    tool_page::Overview {
        due: due_at.map(|d| (zones.date(d, false), zones.time(d))),
        points: (!rqd).then(|| format_points_display_in(&zones.locale, "assignments.student_assignment_overview.no_points", a_row.points_possible)),
        submitting: readable_submission_types(&zones.locale, a_row.submission_types.as_deref()).unwrap_or_default(),
        attempts: a_row.allowed_attempts.filter(|n| *n > 0).map(|n| (
            i64::from(sub.and_then(|s| s.attempt).unwrap_or(0)),
            i64::from(n) + i64::from(sub.and_then(|s| s.extra_attempts).unwrap_or(0)),
        )),
        available: available.map(|a| (a, duration)),
    }
}

fn format_available_dates(
    unlock_at: Option<NaiveDateTime>,
    lock_at: Option<NaiveDateTime>,
    enable_course_paces: bool,
    zones: &ShowZones,
) -> (Option<String>, Option<String>) {
    if enable_course_paces {
        return (None, None);
    }
    let loc = zones.locale.as_str();
    match (unlock_at, lock_at) {
        (Some(u), Some(l)) => {
            let (start, end) = (zones.datetime(u), zones.datetime(l));
            let main = crate::i18n::t(
                loc,
                "shared.available_dates.quiz_available_through",
                "%{start_time} - %{end_time}",
                &[("start_time", &start), ("end_time", &end)],
            );
            let window = (l - u).num_seconds();
            let dur = if window <= 86400 {
                Some(readable_duration(loc, window))
            } else {
                None
            };
            (Some(main), dur)
        }
        (None, Some(l)) => {
            let end = zones.datetime(l);
            (Some(crate::i18n::t(loc, "shared.available_dates.quiz_available_until", "until %{end_time}", &[("end_time", &end)])), None)
        }
        (Some(u), None) => {
            let start = zones.datetime(u);
            (Some(crate::i18n::t(loc, "shared.available_dates.quiz_available_after", "after %{start_time}", &[("start_time", &start)])), None)
        }
        (None, None) => (None, None),
    }
}

fn format_locked_points(locale: &str, pts: Option<f64>) -> String {
    pts.map_or_else(|| "_".into(), |v| {
        let rounded = (v * 100.0).round() / 100.0;
        super::rubric_views::localize_num(locale, &rounded.to_string())
    })
}

/// `AssignmentsHelper#i18n_grade`: `I18n.n(round_if_whole(number), percentage:)`.
pub(crate) fn format_i18n_grade_in(l: &str, grade: &str, grading_type: Option<&str>) -> String {
    let gt = grading_type.unwrap_or("");
    if gt == "pass_fail" {
        if grade == "complete" {
            return crate::i18n::t_inferred(l, "Complete", &[]);
        } else if grade == "incomplete" {
            return crate::i18n::t_inferred(l, "Incomplete", &[]);
        }
    }
    let trimmed = grade.strip_suffix('%').unwrap_or(grade);
    if let Ok(num) = trimmed.parse::<f64>() {
        let eff_gt = if gt.is_empty() {
            if grade.ends_with('%') { "percent" } else { "points" }
        } else {
            gt
        };
        if eff_gt == "points" || eff_gt == "percent" {
            let s = if (num - num.round()).abs() < 1e-9 {
                format!("{}", num.round() as i64)
            } else {
                format!("{num}")
            };
            if l == "en" {
                return if eff_gt == "percent" { format!("{s}%") } else { s };
            }
            let sep = crate::i18n::t(l, "number.format.separator", ".", &[]);
            return if eff_gt == "percent" {
                // `number_to_percentage` (no delimiter)
                let n = s.replace('.', &sep);
                crate::i18n::lookup(l, "number.percentage.format.format")
                    .unwrap_or_else(|| "%n%".into())
                    .replace("%n", &n)
            } else {
                let (int, frac) = s.split_once('.').map_or((s.as_str(), None), |(i, f)| (i, Some(f)));
                let int = int.parse::<i64>().map_or_else(|_| int.to_string(), |i| crate::i18n::delimited(l, i));
                frac.map_or(int.clone(), |f| format!("{int}{sep}{f}"))
            };
        }
    }
    if gt == "letter_grade" {
        return grade.replace('-', "\u{2212}");
    }
    grade.to_string()
}

/// `@current_user_submission.delay.context_module_action` in `show`: a plain
/// `delay` from the controller (`Sender::Other` in a local env).
// write-safety: a rerun's second job re-evaluates the same module requirements
async fn enqueue_submission_module_action(
    pool: &canvas_db::PgPool,
    test_mode: bool,
    sub_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::ruby::{PerformableMethod, RubyJob, RubyOptions, Sender, enqueue, shard_id_from_default};
    let shard_id = shard_id_from_default(canvas_db::default_shard_id(pool).await?);
    let sender = if test_mode { Sender::Other } else { Sender::Bypass };
    let job = RubyJob::PerformableMethod(PerformableMethod::on_record("Submission", sub_id, "context_module_action").sender(sender));
    let mut conn = pool.acquire().await?;
    // write-safety: see above
    enqueue(&mut conn, &job, &RubyOptions { shard_id, ..RubyOptions::default() }, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}

fn submission_is_graded(sub: &store::StudentSubmissionPageRow) -> bool {
    sub.excused == Some(true) || (sub.score.is_some() && sub.workflow_state == "graded")
}

fn submission_needs_grading(sub: &store::StudentSubmissionPageRow) -> bool {
    sub.submission_type.is_some()
        && (sub.workflow_state == "pending_review"
            || (matches!(sub.workflow_state.as_str(), "submitted" | "graded")
                && (sub.score.is_none() || sub.grade_matches_current_submission != Some(true))))
}

fn submission_is_late(sub: &store::StudentSubmissionPageRow, now: NaiveDateTime) -> bool {
    if sub.excused == Some(true) || sub.custom_grade_status_id.is_some() {
        return false;
    }
    if let Some(ref lps) = sub.late_policy_status {
        if !lps.is_empty() {
            return lps == "late";
        }
    }
    let Some(submitted_at) = sub.submitted_at else {
        return false;
    };
    let Some(due) = sub.cached_due_date else {
        return false;
    };
    let time_of_sub = submitted_at;
    let _ = now;
    time_of_sub > due
}

/// `AbstractAssignment#score_to_grade(score, grade, force_letter_grade: true)`.
pub(crate) fn forced_letter_grade(
    score: Option<f64>,
    given_grade: Option<&str>,
    points_possible: Option<f64>,
    gs: &canvas_db::submissions_grading::GradingStandardData,
) -> Result<String, Fallback> {
    let result = match (points_possible.filter(|&p| p > 0.0), given_grade, score) {
        // `BigDecimal(score) / BigDecimal(points_possible) * 100`, then `.to_f`
        (Some(pp), _, _) => gs.score_to_grade((score.unwrap_or(0.0) / pp * 100.0 * 1e9).round() / 1e9),
        (None, Some(_), Some(s)) if s == 0.0 => "complete".to_string(),
        (None, Some(g), Some(s)) if s < 0.0 => gs.matching_scheme_key(g).unwrap_or_else(|| g.to_string()),
        (None, Some(_), Some(_)) => gs.score_to_grade(100.0),
        (None, Some(_), None) => return Err(Fallback::nil_method("<")),
        (None, None, s) => gs.score_to_grade(s.unwrap_or(0.0)),
    };
    // `round_if_whole(result).to_s`: a String stays as is
    Ok(result)
}

/// `assignments/_submit_assignment`: the form's template locals, its `SUBMIT_ASSIGNMENT`
/// env, and whether `group_submission_reminder` adds its bundle.
struct SubmitForm {
    ctx: minijinja::Value,
    env: Value,
    reminder_bundle: bool,
}

#[allow(clippy::too_many_arguments)]
async fn submit_form(
    req: &Req,
    fenv: &FlagEnv<'_>,
    course_target: &Target,
    root_target: &Target,
    course_env: &penv::CourseEnvRow,
    account_chain: &[penv::AccountSettingRow],
    a_row: &adb::Assignment,
    me: i64,
    hw_tools: &[Value],
    locale: &str,
) -> Result<SubmitForm, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let st_raw = a_row.submission_types.as_deref().unwrap_or("");
    let has_media_recording = st_raw.contains("media_recording");
    // `feature_enabled?(:kaltura)`: the recording form instead of the disabled note
    let kaltura = has_media_recording && fenv.feature_enabled(course_target, "kaltura").await?;
    let media_comment_png = if kaltura {
        assets::get().map_err(Fallback)?.path_to_asset("images/media_comment.png")
    } else {
        String::new()
    };
    let has_online_upload = st_raw.contains("online_upload");
    let has_online_text_entry = st_raw.contains("online_text_entry");
    let has_online_url = st_raw.contains("online_url");
    let allowed_ext_vec = allowed_extensions(a_row)?;
    let group_category_name = match a_row.group_category_id {
        Some(gcid) => store::active_group_category_name(pool, gcid).await?,
        None => None,
    };
    let has_group_category = group_category_name.is_some();
    let group_id_for_user = match a_row.group_category_id {
        Some(gcid) if has_group_category => store::user_group_id_for_category(pool, gcid, me).await?,
        _ => None,
    };
    let env = json!({
        "ALLOWED_EXTENSIONS": if has_online_upload { allowed_ext_vec.clone() } else { vec![] },
        "ID": a_row.id,
        "GROUP_ID_FOR_USER": group_id_for_user,
    });
    let user_has_attachments = has_online_upload && store::user_has_active_attachments(pool, me).await?;
    let limited_access_ff = fenv
        .feature_enabled(root_target, "allow_limited_access_for_students")
        .await?;
    let limited_access_setting = account_chain
        .last()
        .is_some_and(|a| Settings::parse(a.settings.as_deref()).truthy("enable_limited_access_for_students"));
    let limited_for_user = limited_access_ff
        && limited_access_setting
        && store::user_has_active_student_enrollment_in_account(pool, course_env.account_id, me).await?;
    let can_make_group_comment = has_group_category && a_row.workflow_state == "published";
    let ctx = context! {
        show_submit_form => true,
        csrf_input => syllabus_csrf_input(req),
        has_online_upload => has_online_upload,
        has_online_text_entry => has_online_text_entry,
        has_online_url => has_online_url,
        has_media_recording => has_media_recording,
        has_group_category => has_group_category,
        show_group_submission_alert => has_group_category && !a_row.grade_group_students_individually,
        group_category_name => group_category_name.as_deref().unwrap_or(""),
        user_has_attachments => user_has_attachments,
        show_comment_box => !limited_for_user,
        show_group_comment_hidden => can_make_group_comment && !a_row.grade_group_students_individually,
        show_group_comment_radios => can_make_group_comment && a_row.grade_group_students_individually,
        external_tools => hw_tools,
        // `direction('left')`
        dir_left => crate::i18n::direction(locale, "left"),
        kaltura => kaltura,
        media_comment_png => media_comment_png,
        course_id => a_row.context_id,
        assignment_id => a_row.id,
    };
    Ok(SubmitForm {
        ctx,
        env,
        reminder_bundle: has_group_category && (has_online_upload || has_online_text_entry || has_online_url || kaltura),
    })
}

/// `Assignment#allowed_extensions`, a YAML-serialized array.
fn allowed_extensions(a_row: &adb::Assignment) -> Result<Vec<String>, Fallback> {
    if let Some(raw) = a_row.allowed_extensions.as_deref().filter(|s| !s.trim().is_empty()) {
        let _ = crate::api::raised::yaml(raw)?;
    }
    Ok(adb::yaml_string_array(a_row.allowed_extensions.as_deref())
        .unwrap_or_default()
        .unwrap_or_default())
}

#[allow(clippy::too_many_arguments)]
async fn legacy_rubrics(
    pool: &canvas_db::PgPool,
    shell: &Shell,
    fenv: &FlagEnv<'_>,
    root_target: &Target,
    course_id: i64,
    a_row: &adb::Assignment,
    active_rubric: Option<&super::rubric_views::ActiveRubricCtx>,
    can_update: bool,
    rqd: bool,
    is_student_enrolled: bool,
    in_module: bool,
    a2_view: bool,
    show_external_tools_before_results: bool,
) -> Result<String, Fallback> {
    // Rubrics component (rendered for student view even when enhanced_rubrics is enabled)
    let asset_manifest = assets::get().map_err(Fallback)?;
    let find_png = asset_manifest
        .url_for("images/find.png")
        .unwrap_or_else(|| "/images/find.png".into());
    let rubric_comment_png = asset_manifest
        .url_for("images/rubric_comment.png")
        .unwrap_or_else(|| "/images/rubric_comment.png".into());
    let non_scoring_rubrics = fenv
        .feature_enabled(root_target, "non_scoring_rubrics")
        .await?;
    let range_rating_enabled = fenv
        .feature_enabled(root_target, "rubric_criterion_range")
        .await?;
    let show_grading = !matches!(a_row.submission_types.as_deref().unwrap_or(""), "online_quiz" | "not_graded");

    let active_rubric_html = if let Some(ar) = active_rubric.filter(|_| !a2_view) {
        super::rubric_views::render_active_rubric_html(
            pool,
            templates(),
            ar,
            &super::rubric_views::RenderRubricOpts {
                course_id,
                base_url: &shell.base_url,
                locale: &shell.locale,
                find_png: &find_png,
                rubric_comment_png: &rubric_comment_png,
                editable: can_update,
                edit_view: ar.can_update_assoc,
                restrict_quantitative_data: rqd,
                non_scoring_rubrics,
                range_rating_enabled,
                show_grading_checkbox: show_grading,
                viewer_is_student: is_student_enrolled,
            },
        )
        .await?
    } else {
        String::new()
    };

    template("rubrics_component.html")
        .render(context! {
            course_id => course_id,
            assignment_id => a_row.id,
            base_url => &shell.base_url,
            find_png => &find_png,
            rubric_comment_png => &rubric_comment_png,
            has_module_tags => in_module && !a2_view,
            can_update => can_update,
            non_scoring_rubrics => non_scoring_rubrics,
            show_grading => show_grading,
            show_external_tools_div => !show_external_tools_before_results,
            active_rubric_html => &active_rubric_html,
            has_active_rubric => active_rubric.is_some(),
            locale => &shell.locale,
        })
        .map_err(|e| Fallback::template_error("rubrics_component", &e))
}

/// Both the classic assignment and the LTI launch render _submission_sidebar.
#[allow(clippy::too_many_arguments)]
async fn submission_sidebar(
    req: &Req,
    ctx: &CourseShell,
    fenv: &FlagEnv<'_>,
    course_id: i64,
    a_row: &adb::Assignment,
    current_user_sub: Option<&store::StudentSubmissionPageRow>,
    zones: &ShowZones,
    rqd: bool,
) -> Result<(String, bool), Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let l = zones.locale.as_str();
    let now = zones.now;
    let asg_id = a_row.id;
    let me = current_user_sub.map(|s| s.user_id);
    let st_raw = a_row.submission_types.as_deref().unwrap_or("");
    let expects_external = matches!(st_raw, "on_paper" | "external_tool");
    let expects_submission = !st_raw.is_empty()
        && !expects_external
        && !matches!(st_raw, "none" | "not_graded" | "wiki_page");
    let sub_has_submission = current_user_sub.is_some_and(|s| s.submission_type.is_some());
    let sub_late = current_user_sub.is_some_and(|s| submission_is_late(s, now));
    let sidebar_peer_reviews: Vec<Value> = if let (Some(uid), Some(sub)) = (me, current_user_sub) {
        if a_row.peer_reviews && sub.user_id == uid {
            store::student_sidebar_peer_reviews(pool, course_id, sub.id)
                .await?
                .into_iter()
                .map(|pr| {
                    let completed = pr.workflow_state == "completed";
                    let title = if completed {
                        crate::i18n::t(l, "tooltips.finished", "finished", &[])
                    } else {
                        crate::i18n::t(l, "tooltips.incomplete", "incomplete", &[])
                    };
                    let icon_class = if completed { "icon-check" } else { "icon-warning" };
                    let (url, label) = if a_row.anonymous_peer_reviews {
                        let anon = pr.asset_anonymous_id.as_deref().unwrap_or("");
                        (
                            format!("/courses/{course_id}/assignments/{asg_id}/anonymous_submissions/{anon}"),
                            crate::i18n::t(l, "anonymous_user", "Anonymous User", &[]),
                        )
                    } else {
                        (
                            format!("/courses/{course_id}/assignments/{asg_id}/submissions/{}", pr.asset_user_id),
                            pr.asset_user_name.unwrap_or_default(),
                        )
                    };
                    json!({
                        "title": title,
                        "icon_class": icon_class,
                        "url": url,
                        "label": label,
                    })
                })
                .collect()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    let comments_raw = if let Some(sub) = current_user_sub {
        store::submission_visible_comments_page(pool, sub.id).await?
    } else {
        vec![]
    };

    let post_manually = if current_user_sub.is_some() {
        store::assignment_post_manually(pool, course_id, asg_id).await?
    } else {
        false
    };
    let hide_grade = current_user_sub.is_some_and(|sub| {
        if post_manually {
            sub.posted_at.is_none()
        } else {
            let resubmitted = submission_needs_grading(sub) && sub.grade_matches_current_submission == Some(false);
            (submission_is_graded(sub) || resubmitted) && sub.posted_at.is_none()
        }
    });
    // `_submission_sidebar` under restrict_quantitative_data: "Grade: %{grade}" from
    // `score_to_grade(score, grade, force_letter_grade: true)`
    let rqd_grade = match current_user_sub {
        Some(sub) if rqd && sub.grade.is_some() && !hide_grade && sub.excused != Some(true) => {
            let (Some(g_asg), Some(g_course)) = (
                canvas_db::submissions_grading::load_grading_assignment(pool, asg_id).await?,
                canvas_db::submissions_grading::load_grading_course(pool, course_id).await?,
            ) else {
                return Err(Fallback::NOT_FOUND);
            };
            let gs = canvas_db::submissions_grading::resolve_grading_standard_or_default(pool, &g_asg, &g_course, now).await?;
            Some(forced_letter_grade(sub.score, sub.grade.as_deref(), a_row.points_possible, &gs)?.replace('-', "\u{2212}"))
        }
        _ => None,
    };

    // Sidebar (`_assignment_sidebar` + `_submission_sidebar`)
    let mut emit_progress_pill_bundle = false;
    let right_side = if let (Some(me), Some(sub)) = (me, current_user_sub) {
        let proxy_submitter_name = if let Some(pid) = sub.proxy_submitter_id {
            store::user_short_name(pool, pid).await?
        } else {
            None
        };
        let sub_submitted_at = sub
            .submitted_at
            .map(|dt| zones.datetime(dt))
            .unwrap_or_default();
        let sub_url = if sub.submission_type.as_deref() == Some("online_url") {
            sub.url.clone()
        } else {
            None
        };
        let mut sub_attachments_json: Vec<Value> = Vec::new();
        if sub.submission_type.as_deref() == Some("online_upload") {
            let mut att_ids = parse_comma_ids(sub.attachment_ids.as_deref());
            if att_ids.is_empty() {
                if let Some(aid) = sub.attachment_id {
                    att_ids.push(aid);
                }
            }
            if !att_ids.is_empty() {
                let atts = store::submission_attachments_page(pool, &att_ids).await?;
                let by_id: HashMap<i64, &store::SubmissionAttachmentPageRow> =
                    atts.iter().map(|a| (a.id, a)).collect();
                for aid in &att_ids {
                    if let Some(a) = by_id.get(aid) {
                        emit_progress_pill_bundle = true;
                        sub_attachments_json.push(json!({
                            "id": a.id,
                            "display_name": a.display_name.as_deref().unwrap_or(""),
                            "upload_status": if a.has_failed_status { "failed" } else { "success" },
                        }));
                    }
                }
            }
        }
        let show_grade = sub.grade.is_some() && !hide_grade;
        let grade_display = match &rqd_grade {
            Some(g) => g.clone(),
            None => sub
                .grade
                .as_deref()
                .map(|g| format_i18n_grade_in(l, g, a_row.grading_type.as_deref()))
                .unwrap_or_default(),
        };
        let has_rubric_assessment =
            store::submission_has_active_rubric_assessment(pool, sub.id).await?;

        let mut comments_json: Vec<Value> = Vec::new();
        if !hide_grade && !comments_raw.is_empty() {
            let mut all_catt_ids: Vec<i64> = Vec::new();
            for c in &comments_raw {
                all_catt_ids.extend(parse_comma_ids(c.attachment_ids.as_deref()));
            }
            let catt_rows = store::submission_attachments_page(pool, &all_catt_ids).await?;
            let catt_by_id: HashMap<i64, &store::SubmissionAttachmentPageRow> =
                catt_rows.iter().map(|a| (a.id, a)).collect();
            for c in &comments_raw {
                // `SubmissionComment#can_read_author?`
                let is_anon = c.anonymous == Some(true);
                let anonymize_students = a_row.anonymous_grading == Some(true) && a_row.grades_published_at.is_none();
                let mut can_read_author = if c.author_id == Some(me) {
                    true
                } else if c.author_id == Some(sub.user_id) {
                    !anonymize_students
                } else {
                    (!is_anon && !a_row.anonymous_peer_reviews) || ctx.can("view_all_grades")
                };
                if !can_read_author {
                    if let Some(aid) = c.author_id {
                        let kinds = store::user_course_enrollment_types(pool, course_id, aid).await?;
                        if kinds.iter().any(|k| matches!(k.as_str(), "TeacherEnrollment" | "TaEnrollment")) {
                            can_read_author = true;
                        } else if !kinds.is_empty()
                            && kinds.iter().all(|k| matches!(k.as_str(), "StudentEnrollment" | "StudentViewEnrollment" | "ObserverEnrollment"))
                        {
                            can_read_author = false;
                        } else {
                            let scope = GroupScope {
                                users: vec![UserId(aid)],
                                courses: vec![CourseId(course_id)],
                                ..Default::default()
                            };
                            let pfacts = load_groups(pool, &scope).await?;
                            let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
                            can_read_author = pflags
                                .settle(fenv, |features| {
                                    let p = Policy::new(&pfacts, features, now);
                                    pfacts
                                        .courses
                                        .get(&CourseId(course_id))
                                        .is_some_and(|cf| p.grants(cf, Some(UserId(aid)), "view_all_grades"))
                                })
                                .await?;
                        }
                    }
                }
                let author = if can_read_author {
                    c.author_name.clone().unwrap_or_default()
                } else {
                    crate::i18n::t_inferred(l, "Anonymous User", &[])
                };
                let c_atts: Vec<Value> = parse_comma_ids(c.attachment_ids.as_deref())
                    .into_iter()
                    .filter_map(|aid| {
                        catt_by_id.get(&aid).map(|a| {
                            json!({
                                "id": a.id,
                                "display_name": a.display_name.as_deref().unwrap_or(""),
                                "mime_class": canvas_serializers::attachment::mime_class(a.content_type.as_deref()),
                            })
                        })
                    })
                    .collect();
                comments_json.push(json!({
                    "id": c.id,
                    "comment": c.comment.as_deref().unwrap_or(""),
                    "author": author,
                    "created_at": zones.datetime(c.created_at),
                    "attachments": c_atts,
                }));
            }
        }

        template("submission_sidebar.html")
            .render(context! {
                has_submission => true,
                course_id => course_id,
                assignment_id => asg_id,
                user_id => me,
                sub_excused => sub.excused == Some(true),
                expects_submission => expects_submission,
                sub_has_submission => sub_has_submission,
                proxy_submitter_name => proxy_submitter_name,
                sub_late => sub_late,
                sub_submitted_at => sub_submitted_at,
                sub_url => sub_url,
                sub_attachments => sub_attachments_json,
                show_grade => show_grade,
                grade_display => grade_display,
                rqd_grade => rqd_grade.is_some(),
                points_possible_display => format_points_display(l, a_row.points_possible),
                locale => l,
                graded_anonymously => sub.graded_anonymously == Some(true),
                has_rubric_assessment => has_rubric_assessment,
                has_peer_reviews => a_row.peer_reviews && sub.user_id == me,
                peer_reviews => sidebar_peer_reviews,
                hide_grade => hide_grade,
                comments => comments_json,
            })
            .map_err(|e| Fallback::template_error("submission_sidebar", &e))?
    } else {
        template("submission_sidebar.html")
            .render(context! { has_submission => false, locale => l })
            .map_err(|e| Fallback::template_error("submission_sidebar", &e))?
    };

    Ok((right_side, emit_progress_pill_bundle))
}

#[allow(clippy::too_many_arguments)]
async fn show_classic_student_view(
    req: &Req,
    shell: &Shell,
    ctx: CourseShell,
    fenv: &FlagEnv<'_>,
    course_target: &Target,
    root_target: &Target,
    site_admin_target: &Target,
    account_target: &Target,
    headers: &axum::http::HeaderMap,
    course_id: i64,
    asg_id: i64,
    a_row: &adb::Assignment,
    course_env: &penv::CourseEnvRow,
    account_chain: &[penv::AccountSettingRow],
    account_ids: &[i64],
    rows: &AssignmentRows,
    pledge: &similarity::Pledge,
    lock: Option<canvas_serializers::locked_for::LockInfo>,
    eff_dates: (Option<NaiveDateTime>, Option<NaiveDateTime>, Option<NaiveDateTime>),
    can_update: bool,
    can_submit: bool,
    can_read_own_sub: bool,
    pr_alloc: bool,
    a2_student: bool,
    has_pr_sub: bool,
    in_module: bool,
    mark_done: Option<(i64, i64, bool)>,
    borderless: bool,
    has_grading_periods: bool,
    a2_fallthrough_obs: Option<Value>,
    a2_fallthrough_notice: Option<String>,
    a2_delete_cookie: Option<axum::http::HeaderValue>,
    now: NaiveDateTime,
) -> Result<Response, Fallback> {
    let l = shell.locale.as_str();
    let pool = req.ctx.app.db.default_pool();
    let me: Option<i64> = (!shell.anonymous).then_some(shell.user.id);

    // Course paces disables unlock_at / lock_at date locks (`abstract_assignment.rb:2041-2045`).
    let enable_course_paces =
        course_setting_bool(course_env.settings.as_deref(), "enable_course_paces");
    let lock = if enable_course_paces {
        lock.filter(|l| l.context_module.is_some())
    } else {
        lock
    };

    let show_locked_page = lock.as_ref().is_some_and(|l| l.can_view != Some(true));
    let _ = in_module;

    let active_rubric =
        super::rubric_views::load_active_rubric(req, shell, pool, &ctx, course_id, asg_id).await?;

    let desc_raw = a_row.description.as_deref().unwrap_or("");
    let is_ext_tool = a_row.submission_types.as_deref() == Some("external_tool");
    let desc_rewritten = rewrite_assignment_description(
        req,
        shell,
        fenv,
        root_target,
        course_id,
        asg_id,
        desc_raw,
        me,
        !is_ext_tool,
    )
    .await?;

    let is_student_enrolled = match me {
        Some(uid) => store::user_has_active_student_enrollment(pool, course_id, uid).await?,
        None => false,
    };
    let is_observer = match me {
        Some(uid) if !is_student_enrolled => store::user_is_active_observer(pool, course_id, uid).await?,
        _ => false,
    };
    let active_ovs: Vec<&adb::AssignmentOverride> = rows
        .overrides
        .iter()
        .filter(|o| o.assignment_id == Some(asg_id) && o.workflow_state == "active")
        .collect();
    let mut observer_multiple_due_dates = false;
    if let Some(uid) = me {
        if is_observer && !active_ovs.is_empty() {
            let (_, observed) = store::observer_info(pool, course_id, uid).await?;
            if observed.len() > 1 {
                let mut distinct_dues: Vec<Option<NaiveDateTime>> = Vec::new();
                for obs_stu in &observed {
                    let stu_secs = store::user_active_student_section_ids(pool, course_id, *obs_stu).await?;
                    let matching: Vec<&adb::AssignmentOverride> = active_ovs
                        .iter()
                        .copied()
                        .filter(|o| match o.set_type.as_deref() {
                            Some("CourseSection") => o.set_id.is_some_and(|s| stu_secs.contains(&s)),
                            Some("ADHOC") => rows
                                .override_students
                                .get(&o.id)
                                .is_some_and(|us| us.contains(obs_stu)),
                            Some("Course") => true,
                            _ => false,
                        })
                        .collect();
                    let due = if matching.is_empty() {
                        a_row.due_at
                    } else {
                        matching
                            .iter()
                            .filter(|o| o.due_at_overridden)
                            .map(|o| o.due_at)
                            .max()
                            .unwrap_or(a_row.due_at)
                    };
                    if !distinct_dues.contains(&due) {
                        distinct_dues.push(due);
                    }
                }
                if distinct_dues.len() > 1 {
                    observer_multiple_due_dates = true;
                }
            }
        }
    }

    let filter_sg_flag = fenv
        .feature_enabled(root_target, "filter_speed_grader_by_student_group")
        .await?;
    let filter_sg_enabled = filter_sg_flag
        && course_setting_bool(
            course_env.settings.as_deref(),
            "filter_speed_grader_by_student_group",
        )
        && !(a_row.group_category_id.is_some() && !a_row.grade_group_students_individually);
    let student_group_filter = if filter_sg_enabled {
        Some(student_group_filter_env(req, shell, &ctx, course_id, course_env.root_account_id, a_row.group_category_id).await?)
    } else {
        None
    };

    let tool_ctx = ToolContext::Course(course_id);
    let can_right = |r: &str| ctx.try_can(r);
    let hw_tools = if a_row
        .submission_types
        .as_deref()
        .is_some_and(|st| st.contains("online_upload") || st.contains("online_url"))
    {
        external_tools_display_hashes(
            pool,
            &shell.base_url,
            "homework_submission",
            tool_ctx,
            account_ids,
            &[],
            can_right,
        )
        .await?
    } else {
        vec![]
    };
    let (hw_tool_tabs, external_tools_json) =
        tool_page::homework_tools(req, shell, course_env.account_id, course_env.root_account_id, &hw_tools).await?;

    // Load student submission & comments
    let raw_sub = match me {
        Some(uid) => store::find_student_submission_for_page(pool, asg_id, uid).await?,
        None => None,
    };
    let can_read_submissions = can_read_own_sub && ctx.can("read_grades");
    let current_user_sub = if can_read_submissions {
        raw_sub
            .as_ref()
            .filter(|s| submission_is_graded(s) || s.submission_type.is_some())
    } else {
        None
    };
    if let Some(sub) = current_user_sub {
        // write-safety: see enqueue_submission_module_action
        enqueue_submission_module_action(pool, req.ctx.app.test_mode, sub.id, now).await?;
    }

    let (eff_unlock_at, eff_lock_at, eff_due_at) = eff_dates;
    let zones = ShowZones::load(pool, shell, course_id, course_env.root_account_id, now).await?;

    let st_raw = a_row.submission_types.as_deref().unwrap_or("");
    let has_media_recording = st_raw.contains("media_recording");

    let rqd = store::course_restrict_quantitative_data(pool, course_id, course_env.account_id).await?;
    let expects_external = matches!(st_raw, "on_paper" | "external_tool");
    let expects_submission = !st_raw.is_empty()
        && !expects_external
        && !matches!(st_raw, "none" | "not_graded" | "wiki_page");
    let sub_has_submission = current_user_sub.is_some_and(|s| s.submission_type.is_some());
    let sub_late = current_user_sub.is_some_and(|s| submission_is_late(s, now));
    let (right_side, emit_progress_pill_bundle) =
        submission_sidebar(req, &ctx, fenv, course_id, a_row, current_user_sub, &zones, rqd).await?;

    // Build ENV (matching AssignmentsController#show lines 318-577)
    let assign_to_tags =
        account_inherited_bool(account_chain, "allow_assign_to_differentiation_tags", false);
    let can_manage_tags = ctx.can("manage_tags_add")
        || ctx.can("manage_tags_manage")
        || ctx.can("manage_tags_delete");
    let post_grades_flag = fenv.feature_enabled(course_target, "post_grades").await?;
    let post_to_sis = post_grades_flag
        || store::has_post_grades_lti_tool(pool, course_id, account_ids).await?;
    let new_sis_integrations = fenv
        .feature_enabled(account_target, "new_sis_integrations")
        .await?;
    let sis_syncing = account_inherited_bool(account_chain, "sis_syncing", false);
    let sis_due_date_flag =
        account_inherited_bool(account_chain, "sis_require_assignment_due_date", false);
    let due_date_required = sis_syncing && sis_due_date_flag && new_sis_integrations;

    let root_og = root_outcome_group_json_for_course(
        req,
        course_id,
        course_env.name.as_deref(),
        course_env.root_account_id,
        ctx.can("manage_outcomes"),
    )
    .await?;
    let sections = penv::active_course_sections(pool, course_id).await?;

    let mut env = Map::new();
    // `js_env({ ASSIGNMENT_POINTS_POSSIBLE: nil })`, then the points for `external_tool?`
    env.insert(
        "ASSIGNMENT_POINTS_POSSIBLE".into(),
        if is_ext_tool { json!(a_row.points_possible) } else { Value::Null },
    );
    if let Some(uid) = me {
        env.insert(
            "media_comment_asset_string".into(),
            Value::String(format!("user_{uid}")),
        );
        if is_student_enrolled {
            // `Lti::EulaUiService.eula_launch_urls`
            let urls = if fenv.feature_enabled(root_target, "lti_asset_processor").await? {
                crate::routes::lti::eula_launch_urls(pool, &shell.default_host, uid, asg_id).await?
            } else {
                json!([])
            };
            env.insert("ASSET_PROCESSOR_EULA_LAUNCH_URLS".into(), urls);
        }
    }
    if let Some(obs_opts) = a2_fallthrough_obs {
        env.insert("OBSERVER_OPTIONS".into(), obs_opts);
    }
    env.insert("COURSE_ID".into(), json!(course_id));
    env.insert(
        "MODULE_ITEM_ID".into(),
        req.params
            .get("module_item_id")
            .map_or(Value::Null, |s| Value::String(s.to_string())),
    );
    env.insert("ROOT_OUTCOME_GROUP".into(), root_og);
    env.insert("HAS_GRADING_PERIODS".into(), json!(has_grading_periods));
    env.insert("VALID_DATE_RANGE".into(), course_date_range_json(course_env));
    env.insert("POST_TO_SIS".into(), json!(post_to_sis));
    env.insert("DUE_DATE_REQUIRED_FOR_ACCOUNT".into(), json!(due_date_required));
    env.insert(
        "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
        json!(assign_to_tags),
    );
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(can_manage_tags),
    );
    env.insert(
        "PEER_REVIEW_ALLOCATION_AND_GRADING_ENABLED".into(),
        json!(pr_alloc),
    );
    env.insert("HAS_PEER_REVIEW_SUB_ASSIGNMENT".into(), json!(has_pr_sub));
    env.insert(
        "CAN_EDIT_ASSIGNMENTS".into(),
        json!(ctx.can("manage_assignments_edit")),
    );
    env.insert("SECTION_LIST".into(), section_list_json(&sections, true));
    if let Some(ref s) = raw_sub {
        env.insert("SUBMISSION_ID".into(), json!(s.id));
    }
    let a11y_checker = (fenv.feature_enabled(account_target, "a11y_checker").await?
        && fenv.feature_enabled(course_target, "a11y_checker_eap").await?)
        || fenv.feature_enabled(account_target, "a11y_checker_ga1").await?;
    // `!submission&.has_submission? && @assignment.annotated_document?`
    let annotated_document = a_row.submission_types.as_deref().is_some_and(|t| t.contains("student_annotation"));
    let first_annotation_submission =
        annotated_document && !raw_sub.as_ref().is_some_and(|s| s.submission_type.is_some());
    env.insert("FIRST_ANNOTATION_SUBMISSION".into(), json!(first_annotation_submission));
    env.insert(
        "SETTINGS".into(),
        json!({
            "open_registration": false,
            "collapse_global_nav": if shell.anonymous { Value::Null } else { json!(shell.prefs.truthy("collapse_global_nav")) },
            "release_notes_badge_disabled": if shell.anonymous { Value::Null } else { json!(false) },
            "can_add_pronouns": shell.root_settings.truthy("can_add_pronouns"),
            "show_sections_in_course_tray": shell.root_settings.not_false("show_sections_in_course_tray"),
            "enable_content_a11y_checker": a11y_checker,
            "suppress_assignments": shell.root_settings.truthy("suppress_assignments"),
            "filter_speed_grader_by_student_group": filter_sg_enabled,
        }),
    );
    if let Some((cats, selected)) = student_group_filter {
        env.insert("group_categories".into(), cats);
        if let Some(sel) = selected {
            env.insert("selected_student_group_id".into(), sel);
        }
    }

    // `content_tag_redirect` needs `@unlocked`: a locked one renders this page
    if a_row.submission_types.as_deref() == Some("external_tool") && lock.is_none() {
        let is_quiz_lti = tool_page::quiz_lti(req, rows.external_tool_tags.get(&asg_id)).await?;
        let rubrics = tool_page::rubrics(
            req, shell, &ctx, fenv, course_target, root_target, site_admin_target,
            a_row, active_rubric.as_ref(), can_update, a2_student, is_quiz_lti, in_module, rqd,
            current_user_sub, &mut env,
        ).await?;
        let sidebar = (!is_quiz_lti && current_user_sub.is_some()).then_some((right_side, emit_progress_pill_bundle));
        let quiz_return_url = if is_quiz_lti {
            let referer = headers.get(axum::http::header::REFERER).and_then(|v| v.to_str().ok());
            tool_page::quiz_return_url(shell, fenv, root_target, course_id, referer).await?
        } else {
            None
        };
        let overview = ctx
            .can("participate_as_student")
            .then(|| tool_overview(a_row, eff_dates, enable_course_paces, &zones, rqd, current_user_sub));
        let title = a_row.title.clone().unwrap_or_default();
        let page = tool_page::ToolPage {
            course_id,
            assignment_id: asg_id,
            assignment_group_id: a_row.assignment_group_id,
            title: &title,
            points_possible: a_row.points_possible,
            lti_context_id: a_row.lti_context_id.as_deref(),
            submission_types: "external_tool",
            omit_from_final_grade: a_row.omit_from_final_grade,
            description: &desc_rewritten,
            overview,
            can_update,
            can_edit_assignments: ctx.can("manage_assignments_edit"),
            can_view_sg_link: false,
            rubrics,
            sidebar,
            xhr: page::error_pages::is_xhr(&headers),
            quiz_lti: is_quiz_lti,
            quiz_return_url,
            module_tag_id: if in_module { canvas_db::lti13_launch::assignment_first_module_tag_id(pool, asg_id).await? } else { None },
            mark_done,
            borderless,
            env,
        };
        return tool_page::render(req, shell, ctx, page).await;
    }

    let files_tab_enabled = ctx.tab_enabled(page::nav::TAB_FILES);
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &req.host,
            has_user: !shell.anonymous,
            context: RceContext::Course {
                account_id: course_env.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: false,
                files_tab_enabled,
            },
            account_chain: Some(account_chain),
        },
    )
    .await?;
    env.insert("ASSIGNMENT_ID".into(), json!(asg_id));
    // `context_module_sequence_items_by_asset_id` when locked without `can_view`
    let prereqs = if show_locked_page {
        let course_row = canvas_db::modules_rows::find_course(pool, course_id)
            .await?
            .ok_or(Fallback::NOT_FOUND)?;
        crate::routes::modules::sequence_items_by_asset_id(
            &req.ctx,
            &shell.base_url,
            false,
            &course_row,
            me,
            false,
            "Assignment",
            &asg_id.to_string(),
        )
        .await?
    } else {
        json!({})
    };
    env.insert("PREREQS".into(), prereqs);

    let confetti = fenv
        .feature_enabled(root_target, "confetti_for_assignments")
        .await?;
    let emojis = fenv
        .feature_enabled(course_target, "submission_comment_emojis")
        .await?;
    let outcomes_decay = fenv
        .feature_enabled(root_target, "outcomes_new_decaying_average_calculation")
        .await?;
    let can_manage_groups = ctx.can("manage_groups_add")
        || (ctx.can("participate_as_student")
            && store::course_allows_student_organized_groups(pool, course_id).await?);
    let enh_rubrics_site = fenv
        .feature_enabled(site_admin_target, "enhanced_rubrics_assignments")
        .await?;
    let enh_rubrics_course = fenv
        .feature_enabled(course_target, "enhanced_rubrics")
        .await?;
    let enhanced_rubrics = enh_rubrics_site && enh_rubrics_course;

    env.insert("EULA_URL".into(), json!(pledge.eula));
    env.insert("EXTERNAL_TOOLS".into(), external_tools_json);
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "context": {
                "read_as_admin": false,
                "manage_assignments_edit": ctx.can("manage_assignments_edit"),
            },
            "assignment": {
                "update": can_update,
                "submit": can_submit,
            },
            "can_manage_groups": can_manage_groups,
            "manage_rubrics": can_update,
        }),
    );
    env.insert("SIMILARITY_PLEDGE".into(), json!(pledge.text));
    env.insert("CONFETTI_ENABLED".into(), json!(confetti));
    env.insert("EMOJIS_ENABLED".into(), json!(emojis));
    env.insert("EMOJI_DENY_LIST".into(), emoji_deny_list(account_chain));
    env.insert(
        "USER_ASSET_STRING".into(),
        me.map_or(Value::Null, |uid| Value::String(format!("user_{uid}"))),
    );
    env.insert(
        "OUTCOMES_NEW_DECAYING_AVERAGE_CALCULATION".into(),
        json!(outcomes_decay),
    );
    if let Some(due_time) =
        course_inherited_string(course_env.settings.as_deref(), account_chain, "default_due_time")
    {
        if !due_time.is_empty() {
            env.insert("DEFAULT_DUE_TIME".into(), json!(due_time));
        }
    }
    if enhanced_rubrics {
        let rubric_self_assess = enh_rubrics_course
            && a2_student
            && fenv
                .feature_enabled(root_target, "rubric_self_assessment")
                .await?;
        let ai_rubrics = enh_rubrics_course
            && fenv.feature_enabled(root_target, "ai_rubrics").await?;
        super::rubric_views::insert_enhanced_rubrics_env(
            &mut env,
            pool,
            a_row,
            active_rubric.as_ref(),
            now,
            ai_rubrics,
            rubric_self_assess,
        )
        .await?;
    }
    if can_update {
        env.insert(
            "context_rubric_associations_url".into(),
            Value::String(format!("/courses/{course_id}/rubric_associations")),
        );
    }
    env.insert(
        "AI_FEEDBACK_LINK".into(),
        json!("https://inst.bid/ai/feedback"),
    );

    let course_gs = store::course_index_meta(pool, course_id)
        .await?
        .and_then(|m| m.grading_standard_id);
    let _ = insert_show_conditional_release_env(
        &mut env,
        pool,
        course_env,
        account_chain,
        account_ids,
        course_gs,
        a_row,
        asg_id,
        lock.is_none(),
        now,
    )
    .await?;

    // Log asset access just like Rails `log_asset_access(@assignment, "assignments", @assignment.assignment_group)`
    let title = a_row.title.clone().unwrap_or_default();
    if let Some(uid) = me {
        let ag_code = a_row
            .assignment_group_id
            .map(|gid| format!("assignment_group_{gid}"))
            .unwrap_or_else(|| "unknown".into());
        let _ = canvas_db::courses_rows::log_course_asset_access(
            pool,
            uid,
            course_id,
            course_env.root_account_id,
            &format!("assignment_{asg_id}"),
            "assignments",
            &ag_code,
            // `@context_membership`: get_context's enrollment
            canvas_db::assignments_store::context_enrollment_type(pool, course_id, uid).await?.as_deref(),
            Some(&title),
            now,
        )
        .await;
    }

    let lock_explanation = lock.as_ref().map(|info| {
        assignment_lock_explanation(info, &zones, &shell.base_url, course_id)
    });

    // Submission types & allowed extensions
    let expects_submission_or_external = expects_submission || expects_external;

    let has_online_upload = st_raw.contains("online_upload");
    let allowed_ext_vec = allowed_extensions(a_row)?;
    let file_types_display = if has_online_upload && !allowed_ext_vec.is_empty() {
        let refs: Vec<&str> = allowed_ext_vec.iter().map(String::as_str).collect();
        to_sentence(l, &refs, false)
    } else {
        None
    };

    // Allowed attempts & submit button
    let base_allowed_attempts = a_row.allowed_attempts.filter(|&n| n > 0);
    let current_attempts = current_user_sub.and_then(|s| s.attempt).unwrap_or(0);
    let extra_attempts = current_user_sub.and_then(|s| s.extra_attempts).unwrap_or(0);
    let allowed_attempts = base_allowed_attempts.map(|n| n + extra_attempts);
    let attempts_left = base_allowed_attempts.map(|n| (n + extra_attempts - current_attempts).max(0));
    let show_submit_button = !show_locked_page && expects_submission && can_submit && lock.is_none();
    let submit_button_text = if sub_has_submission {
        "New Attempt"
    } else {
        "Start Assignment"
    };
    let submit_late_class = if sub_late { "late" } else { "" };
    let submit_disabled = current_user_sub.is_some() && attempts_left == Some(0);

    // Submit assignment form (`!@locked && can_do(@assignment, @current_user, :submit)`)
    let show_submit_form = lock.is_none() && can_submit;
    let submit = match me {
        Some(uid) if show_submit_form => {
            Some(submit_form(req, fenv, course_target, root_target, course_env, account_chain, a_row, uid, &hw_tool_tabs, &shell.locale).await?)
        }
        _ => None,
    };
    if let Some(f) = &submit {
        env.insert("SUBMIT_ASSIGNMENT".into(), f.env.clone());
    }
    // Overview dates
    let due_date_display = eff_due_at.map(|d| zones.date(d, false));
    let due_time_display = eff_due_at.map(|d| zones.time(d));
    let locked_due_display = eff_due_at.map(|d| zones.datetime(d));
    let locked_due_title = eff_due_at.map(|d| zones.title(d));
    let (available_display, available_duration) =
        format_available_dates(eff_unlock_at, eff_lock_at, enable_course_paces, &zones);

    let due_timestamp = eff_due_at.map_or(0, |d| d.and_utc().timestamp());
    let due_date_string = eff_due_at
        .map(|d| zones.local(d).format("%m/%d/%Y").to_string())
        .unwrap_or_default();
    let due_time_string = eff_due_at
        .map(|d| zones.local(d).format("%I:%M%p").to_string().to_lowercase())
        .unwrap_or_default();

    let description_html = if desc_raw.trim().is_empty() {
        crate::i18n::t_inferred(l, "No additional details were added for this assignment.", &[])
    } else {
        desc_rewritten
    };
    let show_confetti = !show_locked_page && req.params.get("confetti") == Some("true") && confetti;

    let lti_asset_processor = fenv
        .feature_enabled(root_target, "lti_asset_processor")
        .await?;
    let lti_before_results = fenv
        .feature_enabled(root_target, "lti_before_assignment_results")
        .await?;
    let show_external_tools_before_results = sub_has_submission && lti_before_results;

    let legacy_rubrics_html = legacy_rubrics(
        pool, shell, fenv, root_target, course_id, a_row, active_rubric.as_ref(),
        can_update, rqd, is_student_enrolled, in_module, false, show_external_tools_before_results,
    ).await?;

    let multiple_due_dates_html: Option<String> = if observer_multiple_due_dates {
        let cr_on = course_inherited_bool(
            course_env.settings.as_deref(),
            account_chain,
            "conditional_release",
            false,
        );
        let (ov_rows, _) = override_list_rows(
            pool,
            course_id,
            asg_id,
            a_row,
            !active_ovs.is_empty(),
            false,
            cr_on,
            false,
            me.unwrap_or(0),
            &zones,
            l,
        )
        .await?;
        let shown: Vec<&Value> = ov_rows.iter().take(10).collect();
        let hidden = ov_rows.len().saturating_sub(10);
        let mut h = format!(
            "<span id=\"vdd_tooltip_mount\"></span>\n<a title class=\"vdd_tooltip_link\"\n  data-tooltip-selector=\"#vdd_tooltip_content_assignment_{asg_id}\"\n  >{}</a>\n\n<div id=\"vdd_tooltip_content_assignment_{asg_id}\" style=\"display:none\">\n  <dl class=\"vdd_tooltip_content dl-horizontal\">\n",
            crate::redirect::html_escape(&crate::i18n::t(l, "assignments.multiple_due_dates", "Multiple Due Dates", &[])),
        );
        let esc = |s: &str| {
            s.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
                .replace('\'', "&#39;")
        };
        for row in shown {
            let due_for = row.get("due_for").and_then(Value::as_str).unwrap_or("");
            let due_at = row.get("due_at").and_then(Value::as_str).unwrap_or("-");
            h.push_str(&format!(
                "      <div class=\"clearfix\">\n        <dt>{}</dt>\n        <dd>{}</dd>\n      </div>\n",
                esc(due_for),
                esc(due_at),
            ));
        }
        if hidden > 0 {
            h.push_str(&format!(
                "      <div class=\"clearfix\">\n        <dd>{}</dd>\n      </div>\n",
                crate::redirect::html_escape(&crate::i18n::t(l, "tooltips.vdd.more_message", "and %{count} more...", &[("count", &hidden.to_string())])),
            ));
        }
        h.push_str("  </dl>\n</div>");
        Some(h)
    } else {
        None
    };

    let content = template("show_student.html")
        .render(context! {
            locale => l,
            annotated_document => annotated_document,
            first_annotation_submission => first_annotation_submission,
            annotatable_attachment_id => a_row.annotatable_attachment_id,
            mark_done => mark_done.is_some(),
            mark_done_checked => mark_done.is_some_and(|m| m.2),
            mark_done_url => mark_done.map(|(id, module_id, _)| format!("/api/v1/courses/{course_id}/modules/{module_id}/items/{id}/done")).unwrap_or_default(),
            show_locked_page => show_locked_page,
            show_confetti => show_confetti,
            omit_from_final_grade => a_row.omit_from_final_grade,
            title => &title,
            assignment_id => asg_id,
            course_id => course_id,
            show_submit_button => show_submit_button,
            submit_button_text => crate::i18n::t_inferred(&shell.locale, submit_button_text, &[]),
            submit_late_class => submit_late_class,
            submit_disabled => submit_disabled,
            lti_asset_processor => lti_asset_processor,
            multiple_due_dates_html => multiple_due_dates_html,
            due_date_display => due_date_display,
            due_time_display => due_time_display,
            locked_due_display => locked_due_display,
            locked_due_title => locked_due_title,
            locked_points_display => format_locked_points(l, a_row.points_possible),
            restrict_quantitative_data => rqd,
            points_display => format_points_display_in(l, "assignments.student_assignment_overview.no_points", a_row.points_possible),
            expects_submission_or_external => expects_submission_or_external,
            turnitin_active => pledge.turnitin,
            vericite_active => pledge.vericite,
            pledge_text => &pledge.text,
            eula_url => &pledge.eula,
            turnitin_comments => a_row.turnitin_enabled.then_some(pledge.comments.as_deref()).flatten(),
            vericite_comments => a_row.vericite_enabled.then_some(pledge.comments.as_deref()).flatten(),
            submitting_display => readable_submission_types(l, a_row.submission_types.as_deref()).unwrap_or_default(),
            file_types_display => file_types_display,
            current_attempts => current_attempts,
            allowed_attempts => allowed_attempts,
            available_display => available_display,
            available_duration => available_duration,
            lock_explanation => lock_explanation,
            show_external_tools_before_results => show_external_tools_before_results,
            description_html => &description_html,
            due_timestamp => due_timestamp,
            due_date_string => &due_date_string,
            due_time_string => &due_time_string,
            legacy_rubrics_html => &legacy_rubrics_html,
            ..submit.as_ref().map(|f| f.ctx.clone()).unwrap_or_default()
        })
        .map_err(|e| Fallback::template_error("show_student", &e))?;

    let mut js_bundles: Vec<&'static str> = Vec::new();
    let mut css_bundles: Vec<&'static str> = Vec::new();
    if show_locked_page {
        js_bundles.push("module_sequence_footer");
    } else {
        css_bundles.push("assignments");
        js_bundles.push("assignment_show");
    }
    // `lock_explanation` adds `js_bundle :prerequisites_lookup` for a module lock
    // unless the module is unpublished
    if lock
        .as_ref()
        .and_then(|l| l.context_module.as_ref())
        .is_some_and(|cm| cm.workflow_state != "unpublished")
    {
        js_bundles.push("prerequisites_lookup");
    }
    if show_confetti {
        js_bundles.push("confetti");
    }
    if let Some(f) = &submit {
        js_bundles.push("submit_assignment");
        css_bundles.push("tinymce");
        if f.reminder_bundle {
            js_bundles.push("group_submission_reminder");
        }
    }
    if emit_progress_pill_bundle {
        js_bundles.push("progress_pill");
    }
    js_bundles.push("edit_rubric");
    css_bundles.push("learning_outcomes");
    if can_update {
        css_bundles.push("side_tabs_table");
    }

    // `mastery_scales_js_env` (classic page, locked or not)
    let mastery_scales = fenv.feature_enabled(root_target, "account_level_mastery_scales").await?;
    crate::routes::outcomes_rubrics::html::insert_mastery_scales_js_env(
        &mut env,
        req,
        mastery_scales,
        "Course",
        course_id,
        course_env.account_id,
    )
    .await?;
    let mut flash_now = show_flash_now(&req, &shell.locale);
    if let Some(ref notice) = a2_fallthrough_notice {
        flash_now.push(("notice", notice.clone()));
    }
    let page = ctx.page_k5_mode(
        shell,
        Page {
            flash_now,
            title: Some(title.clone()),
            js_bundles,
            css_bundles,
            env,
            crumbs: vec![
                Crumb::link(
                    crate::i18n::t(l, "crumbs.assignments", "Assignments", &[]),
                    format!("/courses/{course_id}/assignments"),
                ),
                Crumb::link(
                    title,
                    format!("{}/courses/{course_id}/assignments/{asg_id}", shell.base_url),
                ),
            ],
            active_tab: Some("assignments".into()),
            context_in_env: true,
            content,
            right_side: Some(right_side),
            ..Page::default()
        },
    );
    let mut res = page::render(req, shell, Page { immersive_reader_page: true, ..page }).await?;
    if let Some(ref notice) = a2_fallthrough_notice {
        let cookie = session_flash_cookie(req, headers, "notice", notice);
        res.headers_mut().append(axum::http::header::SET_COOKIE, cookie);
        res.extensions_mut().insert(page::FlashSwept);
    }
    if let Some(c) = a2_delete_cookie {
        res.headers_mut().append(axum::http::header::SET_COOKIE, c);
    }
    Ok(res)
}

// ---------------------------------------------------------------------------
// 4. `assignments#new` & `assignments#edit`
// ---------------------------------------------------------------------------

/// `AssignmentsController#normalize_title_param` + `#index_edit_params`, encoded as
/// a query string (empty if none of the permitted params are present).
fn index_edit_query(params: &crate::api::Params) -> String {
    let mut ser = form_urlencoded::Serializer::new(String::new());
    if let Some(v) = params.get("assignment_group_id") {
        ser.append_pair("assignment_group_id", v);
    }
    if let Some(v) = params.get("due_at") {
        ser.append_pair("due_at", v);
    }
    if let Some(v) = params.get("points_possible") {
        ser.append_pair("points_possible", v);
    }
    if let Some(v) = params.get("return_to") {
        ser.append_pair("return_to", v);
    }
    if let Some(v) = params.get("title").or_else(|| params.get("name")) {
        ser.append_pair("title", v);
    }
    ser.finish()
}

fn append_index_edit_query(mut loc: String, params: &crate::api::Params) -> String {
    let q = index_edit_query(params);
    if !q.is_empty() {
        loc.push('?');
        loc.push_str(&q);
    }
    loc
}

async fn new_assignment_inner(
    mut req: Req,
    raw_course: String,
    headers: axum::http::HeaderMap,
    facts: crate::rescue::RequestFacts,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    let course_id = parse_id(&raw_course, "course_id")?;
    req.ctx.localized = true;
    let shell = Shell::load_k5(&req).await?;
    let ctx = CourseShell::load_opts(
        &req,
        &shell,
        course_id,
        SHOW_RIGHTS,
        // a course under another root account: #new and #edit read `@context.root_account`
        crate::page::LoadOpts { any_root: true, k5: true, ..Default::default() },
    ).await?;

    if req.params.get("submission_types") == Some("discussion_topic") {
        let loc = append_index_edit_query(
            format!("{}/courses/{course_id}/discussion_topics/new", shell.base_url),
            &req.params,
        );
        return Ok(crate::redirect::found(&loc));
    }
    if req.params.get("submission_types") == Some("wiki_page") {
        let pool = req.ctx.app.db.default_pool();
        if let Some(cenv) = penv::course_env(pool, course_id).await? {
            let achain = penv::account_chain_settings(pool, cenv.account_id).await?;
            if course_inherited_bool(cenv.settings.as_deref(), &achain, "conditional_release", false) {
                let loc = append_index_edit_query(
                    format!("{}/courses/{course_id}/pages/new", shell.base_url),
                    &req.params,
                );
                return Ok(crate::redirect::found(&loc));
            }
        }
    }

    let tab = editor_tab(&req, &shell, &ctx).await?;
    if !ctx.can("manage_assignments_add") {
        // `rce_js_env` ran first
        let env = crate::routes::discussions::pages::rce_env_for_course(&req, &shell, &ctx, course_id).await?;
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                env: env,
                active_tab: Some(tab),
                ..Default::default()
            },
        )
        .await;
    }

    let pool = req.ctx.app.db.default_pool();
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let fenv = flag_env(&req, &shell);
    let root_target = Target::existing(&fenv, ContextRef::Account(course_env.root_account_id))
        .await?;
    let enh_edit = fenv
        .feature_enabled(&root_target, "assignment_edit_enhancements_teacher_view")
        .await?;
    if enh_edit {
        // `edit` runs `rce_js_env` first
        let mut env = crate::routes::discussions::pages::rce_env_for_course(&req, &shell, &ctx, course_id).await?;
        env.insert("ASSIGNMENT_EDIT_ENHANCEMENTS_TEACHER_VIEW".into(), json!(true));
        env.insert("ASSIGNMENT_ID".into(), Value::Null);
        env.insert("COURSE_ID".into(), json!(course_id));
        let crumbs = new_quizzes_crumbs(&req, &shell, &root_target, tab, course_id, true).await?;
        let page = ctx.page_k5_mode(
            &shell,
            Page {
                css_bundles: vec!["assignment_enhancements_teacher_view"],
                crumbs,
                env,
                active_tab: Some(tab.into()),
                context_in_env: true,
                content: String::new(),
                ..Page::default()
            },
        );
        return page::render(&req, &shell, page).await;
    }

    render_classic_edit_or_new(&req, &shell, &facts, ctx, tab, course_id, None).await
}

async fn edit_assignment_inner(
    mut req: Req,
    raw_course: String,
    raw_asg: String,
    headers: axum::http::HeaderMap,
    facts: crate::rescue::RequestFacts,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_asg)?;
    let course_id = parse_id(&raw_course, "course_id")?;
    let asg_id = parse_id(&raw_asg, "assignment_id")?;
    req.ctx.localized = true;
    let shell = Shell::load_k5(&req).await?;
    let ctx = CourseShell::load_opts(
        &req,
        &shell,
        course_id,
        SHOW_RIGHTS,
        // a course under another root account: #new and #edit read `@context.root_account`
        crate::page::LoadOpts { any_root: true, k5: true, ..Default::default() },
    ).await?;

    let pool = req.ctx.app.db.default_pool();
    let Some(asg) = store::find_assignment_for_page(pool, course_id, asg_id).await? else {
        return edit_not_found_page(&req, &shell, ctx, &headers).await;
    };
    if asg.workflow_state == "deleted" {
        return edit_not_found_page(&req, &shell, ctx, &headers).await;
    }

    let tab = editor_tab(&req, &shell, &ctx).await?;
    let can_update = assignment_perm(&req, &shell, course_id, asg.id, "update").await?;
    if !can_update {
        // `rce_js_env` ran first
        let env = crate::routes::discussions::pages::rce_env_for_course(&req, &shell, &ctx, course_id).await?;
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts {
                env: env,
                active_tab: Some(tab),
                ..Default::default()
            },
        )
        .await;
    }

    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let fenv = flag_env(&req, &shell);
    let root_target = Target::existing(&fenv, ContextRef::Account(course_env.root_account_id))
        .await?;
    let enh_edit = fenv
        .feature_enabled(&root_target, "assignment_edit_enhancements_teacher_view")
        .await?;
    if enh_edit {
        // `edit` runs `rce_js_env` first
        let mut env = crate::routes::discussions::pages::rce_env_for_course(&req, &shell, &ctx, course_id).await?;
        env.insert("ASSIGNMENT_EDIT_ENHANCEMENTS_TEACHER_VIEW".into(), json!(true));
        env.insert("ASSIGNMENT_ID".into(), json!(raw_asg));
        env.insert("COURSE_ID".into(), json!(course_id));
        let crumbs = new_quizzes_crumbs(&req, &shell, &root_target, tab, course_id, false).await?;
        let page = ctx.page_k5_mode(
            &shell,
            Page {
                css_bundles: vec!["assignment_enhancements_teacher_view"],
                crumbs,
                env,
                active_tab: Some(tab.into()),
                context_in_env: true,
                content: String::new(),
                ..Page::default()
            },
        );
        return page::render(&req, &shell, page).await;
    }

    // Redirect linked quiz / discussion_topic edit pages
    if asg.submission_types.as_deref() == Some("online_quiz") {
        if let Some(quiz_id) = asg.quiz_id {
            let loc = append_index_edit_query(
                format!("{}/courses/{course_id}/quizzes/{quiz_id}/edit", shell.base_url),
                &req.params,
            );
            return Ok(crate::redirect::found(&loc));
        }
    }
    if asg.submission_types.as_deref() == Some("discussion_topic") {
        if let Some(topic_id) = asg.discussion_topic_id {
            let loc = append_index_edit_query(
                format!(
                    "{}/courses/{course_id}/discussion_topics/{topic_id}/edit",
                    shell.base_url
                ),
                &req.params,
            );
            return Ok(crate::redirect::found(&loc));
        }
    }
    if asg.submission_types.as_deref() == Some("wiki_page") {
        let achain = penv::account_chain_settings(pool, course_env.account_id).await?;
        if course_inherited_bool(course_env.settings.as_deref(), &achain, "conditional_release", false) {
            if let Some((_wp_id, wp_url, _)) = store::find_wiki_page_for_assignment(pool, asg_id).await? {
                let loc = append_index_edit_query(
                    format!("{}/courses/{course_id}/pages/{wp_url}/edit", shell.base_url),
                    &req.params,
                );
                return Ok(crate::redirect::found(&loc));
            }
        }
    }

    render_classic_edit_or_new(&req, &shell, &facts, ctx, tab, course_id, Some(asg_id)).await
}

/// `@assignment.lti_asset_processors.info_for_display`: each active
/// processor with its tool's name, placement label and icon, `compact`ed.
async fn asset_processors_info_for_display(
    pool: &canvas_db::PgPool,
    asg_id: i64,
    discussion: bool,
    locale: &str,
) -> Result<Vec<Value>, Fallback> {
    let aps = store::assignment_active_asset_processors(pool, asg_id).await?;
    if aps.is_empty() {
        return Ok(vec![]);
    }
    let tool_ids: Vec<i64> = aps.iter().filter_map(|a| a.context_external_tool_id).collect();
    let tools: HashMap<i64, canvas_db::lti_rows::ExternalToolRow> = canvas_db::lti_rows::find_external_tools_by_ids(pool, &tool_ids)
        .await?
        .into_iter()
        .map(|t| (t.id, t))
        .collect();
    let placement = if discussion { "ActivityAssetProcessorContribution" } else { "ActivityAssetProcessor" };
    let jsonb = |raw: &Option<String>| -> Value { raw.as_deref().and_then(|r| serde_json::from_str(r).ok()).unwrap_or(Value::Null) };
    let mut out = Vec::with_capacity(aps.len());
    for ap in &aps {
        let Some(tool) = ap.context_external_tool_id.and_then(|id| tools.get(&id)) else {
            return Err(Fallback::raised("NoMethodError", "undefined method 'name' for nil".into()));
        };
        let settings = crate::routes::lti::settings::parse_settings(tool.settings.as_deref())?;
        let icon = jsonb(&ap.icon);
        let icon_url = icon
            .get("url")
            .and_then(Value::as_str)
            .filter(|u| !u.is_empty())
            .map(|u| json!(u))
            .unwrap_or_else(|| crate::routes::lti::settings::extension_setting_prop(tool, &settings, placement, "icon_url"));
        let mut m = Map::new();
        m.insert("id".into(), json!(ap.id));
        m.insert("title".into(), json!(ap.title));
        m.insert("text".into(), json!(ap.text));
        m.insert("tool_id".into(), json!(ap.context_external_tool_id));
        m.insert("tool_name".into(), json!(tool.name));
        m.insert("tool_placement_label".into(), json!(crate::routes::lti::settings::label_for(tool, &settings, Some(placement), locale)));
        m.insert("icon_or_tool_icon_url".into(), icon_url);
        m.insert("iframe".into(), jsonb(&ap.iframe));
        m.insert("window".into(), jsonb(&ap.window));
        m.retain(|_, v| !v.is_null());
        out.push(Value::Object(m));
    }
    Ok(out)
}

async fn render_classic_edit_or_new(
    req: &Req,
    shell: &Shell,
    request_facts: &crate::rescue::RequestFacts,
    ctx: CourseShell,
    tab: &'static str,
    course_id: i64,
    asg_id: Option<i64>,
) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let me = shell.user.id;
    let now = req.ctx.clock.now_naive();

    let quiz_tab = tab == "quizzes";
    if asg_id.is_none() {
        if let Some(st) = req.params.get("submission_types") {
            if st == "discussion_topic" {
                let mut qs: Vec<String> = Vec::new();
                for k in ["title", "due_at", "points_possible", "assignment_group_id", "return_to"] {
                    if let Some(v) = req.params.get(k) {
                        let enc: String =
                            form_urlencoded::byte_serialize(v.as_bytes()).collect();
                        qs.push(format!("{k}={enc}"));
                    }
                }
                let mut loc = format!(
                    "{}/courses/{course_id}/discussion_topics/new",
                    shell.base_url
                );
                if !qs.is_empty() {
                    loc.push('?');
                    loc.push_str(&qs.join("&"));
                }
                return Ok(crate::redirect::found(&loc));
            }
            if st == "wiki_page" {
                if let Some(cenv) = penv::course_env(pool, course_id).await? {
                    let achain = penv::account_chain_settings(pool, cenv.account_id).await?;
                    if course_inherited_bool(cenv.settings.as_deref(), &achain, "conditional_release", false) {
                        let loc = append_index_edit_query(
                            format!("{}/courses/{course_id}/pages/new", shell.base_url),
                            &req.params,
                        );
                        return Ok(crate::redirect::found(&loc));
                    }
                }
            }
        }
    }

    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let index_meta = store::course_index_meta(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let account_chain = penv::account_chain_settings(pool, course_env.account_id).await?;
    let account_ids: Vec<i64> = account_chain.iter().map(|a| a.id).collect();
    let root_settings = account_chain
        .first()
        .map(|a| Settings::parse(a.settings.as_deref()))
        .unwrap_or_else(|| Settings::parse(None));

    let turnitin_rows: std::collections::HashMap<i64, canvas_db::serializer_assignment_rows::AccountTurnitinRow> =
        canvas_db::serializer_assignment_rows::accounts_turnitin_info(pool, &account_ids)
            .await?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
    let course_turnitin_enabled =
        canvas_serializers::assignment::account_chain_turnitin_enabled(&turnitin_rows, course_env.account_id);
    let default_turnitin_orig =
        canvas_serializers::assignment::account_chain_closest_turnitin_originality(&turnitin_rows, course_env.account_id);

    // `GradingPeriod.for(@context)`; `grading_periods?` when there are any
    let (gp_group, gp_rows) =
        canvas_db::gradebook_rows::course_grading_periods(pool, course_id, index_meta.enrollment_term_id.unwrap_or(0)).await?;
    // Narrow fallbacks for rare/complex cases
    // `Course#default_grading_standard`: its own standard, else the nearest account's
    // unless the course is concluded
    let nearest_first: Vec<i64> = account_ids.iter().rev().copied().collect();
    let course_default_gs = match index_meta.grading_standard_id {
        Some(id) => Some(id),
        None => {
            let concluded = canvas_db::submissions_grading::load_grading_course(pool, course_id)
                .await?
                .is_some_and(|c| c.is_concluded(req.ctx.clock.now_naive()));
            if concluded {
                None
            } else {
                store::account_chain_default_grading_standard_id(pool, &nearest_first).await?
            }
        }
    };
    let default_tool = default_tool_env(&root_settings);
    let fenv = flag_env(req, shell);
    let course_target = Target::existing(&fenv, ContextRef::Course(course_id))
        .await?;
    let account_target = Target::existing(&fenv, ContextRef::Account(course_env.account_id))
        .await?;
    let root_target = Target::existing(&fenv, ContextRef::Account(course_env.root_account_id))
        .await?;
    let site_admin_target = Target::existing(&fenv, ContextRef::Account(shell.site_admin))
        .await?;

    let lti_next = fenv.feature_enabled(&root_target, "lti_registrations_next").await?;
    let quiz_tool = if asg_id.is_none() && req.params.has("quiz_lti") {
        let deployments = if lti_next {
            Some(page::context::control_deployments(pool, &account_ids, Some(course_id)).await?)
        } else {
            None
        };
        store::available_quiz_lti_tool(pool, course_id, &nearest_first, deployments.as_deref()).await?
    } else {
        None
    };

    // Load assignment groups; Rails `#new` calls `ensure_assignment_group(save: false)` which calls
    // `context.require_assignment_group` (creating the default `"Assignments"` group if none exist).
    let mut active_group_ids: Vec<i64> = adb::course_active_assignment_group_ids(pool, course_id).await?;
    if active_group_ids.is_empty() && asg_id.is_none() {
        let g = store::ensure_default_assignment_group(
            pool,
            course_id,
            Some(course_env.root_account_id),
            now,
        )
        .await?;
        active_group_ids.push(g.id);
    }

    let need = AssignmentNeed {
        course: Some(course_id),
        assignments: asg_id.into_iter().collect(),
        assignment_groups: active_group_ids.clone(),
        viewer: Some(me),
        include_peer_review: true,
        // `assignment_json` reports `needs_grading_count` to graders
        include_needs_grading: true,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, shell.root.id, now).await?;
    let (mut gscope, cw_scope) = rows.policy_scopes(Some(me), shell.root.id);
    gscope.accounts.push(AccountId(shell.site_admin));

    // Also load participating instructors into policy scope so we can check `select_final_grade`.
    let instructors = store::course_participating_instructors(pool, course_id).await?;
    for &(uid, _) in &instructors {
        if !gscope.users.contains(&UserId(uid)) {
            gscope.users.push(UserId(uid));
        }
    }

    let selected_tool = match asg_id {
        Some(aid) => store::similarity_tool(pool, aid, course_id, &nearest_first).await?,
        None => None,
    };
    let is_quiz_lti = match asg_id {
        Some(aid) => {
            let assignment = rows.assignments.get(&aid).ok_or(Fallback::NOT_FOUND)?;
            assignment.submission_types.as_deref() == Some("external_tool")
                && tool_page::quiz_lti(req, rows.external_tool_tags.get(&aid)).await?
        }
        None => quiz_tool.is_some(),
    };

    let mut facts = load_groups(pool, &gscope).await?;
    load_coursework(pool, &mut facts, &cw_scope).await?;
    let mut pflags = PolicyFlags::new(&req.ctx.app.flags);
    let enc_key = page_encryption_key(req)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    let (
        groups_json,
        existing_asg_json,
        available_moderators,
        can_manage_rubrics,
        mut readable_non_collab_groups,
    ) = pflags
        .settle(&fenv, |features| {
            let p = Policy::new(&facts, features, now);
            let v = View {
                p: &p,
                rows: &rows.base,
                viewer: Some(me),
                domain_root: shell.root.id,
                origin: &shell.base_url,
            };
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let mut gjson = Vec::with_capacity(active_group_ids.len());
            for &gid in &active_group_ids {
                let obj = av.assignment_group_json(&AssignmentGroupArgs {
                    group: gid,
                    stringify_json_ids: true,
                    ..AssignmentGroupArgs::default()
                })?;
                gjson.push(Value::Object(obj));
            }
            let asg_json = if let Some(aid) = asg_id {
                let obj = av.assignment_json(&AssignmentArgs {
                    assignment: aid,
                    include_discussion_topic: false,
                    override_dates: false,
                    include_peer_review: true,
                    ..AssignmentArgs::default()
                })?;
                Some(obj)
            } else {
                None
            };
            let c_fact = &p.facts.courses[&CourseId(course_id)];
            let mods: Vec<Value> = instructors
                .iter()
                .filter(|&&(uid, _)| p.grants(c_fact, Some(UserId(uid)), "select_final_grade"))
                .map(|(uid, name)| json!({ "name": name, "id": uid }))
                .collect();
            if let Some(aid) = asg_id {
                if let Some(fg_id) = rows.assignments.get(&aid).and_then(|a| a.final_grader_id) {
                    if !mods.iter().any(|m| m.get("id").and_then(Value::as_i64) == Some(fg_id)) {
                        return Err(Unported("assignments#edit inactive final_grader"));
                    }
                }
            }
            let can_rubrics = if let Some(aid) = asg_id {
                facts
                    .coursework
                    .assignments
                    .get(&aid)
                    .is_some_and(|a| p.grants(a, Some(UserId(me)), "update"))
            } else {
                // `temp_record.grants_right?(user, :update)` -> course `manage_assignments_edit`
                p.grants(c_fact, Some(UserId(me)), "manage_assignments_edit")
            };
            let mut readable_nc: std::collections::HashSet<i64> = std::collections::HashSet::new();
            for (&gid, g) in &rows.groups {
                if g.non_collaborative {
                    let Some(pg) = p.facts.group_facts.groups.get(&gid) else {
                        return Err(Unported("assignments#edit non_collaborative group not in policy"));
                    };
                    if p.grants(pg, Some(UserId(me)), "read") {
                        readable_nc.insert(gid);
                    }
                }
            }
            Ok::<_, Unported>((gjson, asg_json, mods, can_rubrics, readable_nc))
        })
        .await??;

    // Build `ASSIGNMENT_OVERRIDES` (with `include_names: true`)
    let overrides_json: Vec<Value> = if let Some(aid) = asg_id {
        let mod_ids = store::assignment_context_module_ids(pool, aid).await?;
        let mut active_ovs_owned: Vec<adb::AssignmentOverride> = if !mod_ids.is_empty() {
            store::active_overrides_for_object_with_modules(pool, "assignment_id", aid, &mod_ids)
                .await?
        } else {
            rows.overrides
                .iter()
                .filter(|o| o.assignment_id == Some(aid) && o.workflow_state == "active")
                .cloned()
                .collect()
        };
        if active_ovs_owned.is_empty() {
            vec![]
        } else {
            let limited_vis_students: Option<(Option<Vec<i64>>, HashSet<i64>)> =
                if store::user_has_limited_section_visibility(pool, course_id, me).await? {
                    let vis_rows = canvas_db::gradebook_rows::user_course_visibilities(pool, course_id, me).await?;
                    let vis = canvas_db::gradebook_rows::EnrollmentVisibilityFilter::from_rights(me, &vis_rows, true, true);
                    let stu_set: HashSet<i64> = store::visible_all_student_user_ids(pool, course_id, &vis)
                        .await?
                        .into_iter()
                        .collect();
                    if let Some(ref sec_ids) = vis.section_ids {
                        active_ovs_owned.retain(|o| match o.set_type.as_deref() {
                            Some("CourseSection") => o.set_id.is_some_and(|sid| sec_ids.contains(&sid)),
                            _ => true,
                        });
                    }
                    Some((vis.section_ids, stu_set))
                } else {
                    None
                };
            let ov_mod_ids: Vec<i64> = active_ovs_owned
                .iter()
                .filter_map(|o| o.context_module_id)
                .collect();
            let mod_names: HashMap<i64, String> =
                store::context_module_names_by_ids(pool, &ov_mod_ids)
                    .await?
                    .into_iter()
                    .filter_map(|(id, name)| name.map(|n| (id, n)))
                    .collect();
            let missing_adhoc_ids: Vec<i64> = active_ovs_owned
                .iter()
                .filter(|o| {
                    o.set_type.as_deref() == Some("ADHOC")
                        && !rows.override_students.contains_key(&o.id)
                })
                .map(|o| o.id)
                .collect();
            let mut extra_override_students: HashMap<i64, Vec<i64>> = HashMap::new();
            for (oid, uid) in
                store::override_student_ids_for_overrides(pool, &missing_adhoc_ids).await?
            {
                extra_override_students.entry(oid).or_default().push(uid);
            }
            if let Some((_, ref vis_students)) = limited_vis_students {
                active_ovs_owned.retain(|o| {
                    if o.set_type.as_deref() == Some("ADHOC") {
                        let sids = rows
                            .override_students
                            .get(&o.id)
                            .or_else(|| extra_override_students.get(&o.id));
                        sids.is_some_and(|list| list.iter().any(|u| vis_students.contains(u)))
                    } else {
                        true
                    }
                });
            }
            let missing_group_ids: Vec<i64> = active_ovs_owned
                .iter()
                .filter(|o| o.set_type.as_deref() == Some("Group"))
                .filter_map(|o| o.set_id)
                .filter(|gid| !rows.groups.contains_key(gid))
                .collect();
            let extra_groups: HashMap<i64, store::GroupOverrideRow> =
                store::group_override_rows_by_ids(pool, &missing_group_ids)
                    .await?
                    .into_iter()
                    .map(|g| (g.id, g))
                    .collect();
            if extra_groups.values().any(|g| g.non_collaborative) {
                gscope.groups.extend(extra_groups.keys().copied());
                let module_facts = load_groups(pool, &gscope).await?;
                let readable = pflags.settle(&fenv, |features| {
                    let policy = Policy::new(&module_facts, features, now);
                    extra_groups.keys().copied().filter(|gid|
                        module_facts.group_facts.groups.get(gid).is_some_and(|group|
                            policy.grants(group, Some(UserId(me)), "read"))
                    ).collect::<Vec<_>>()
                }).await?;
                readable_non_collab_groups.extend(readable);
            }

            let pr_alloc_on = fenv
                .feature_enabled(&course_target, "peer_review_allocation_and_grading")
                .await?;
            let asg_peer_reviews = rows
                .assignments
                .get(&aid)
                .is_some_and(|a| a.peer_reviews);
            let pr_child_ovs: Option<HashMap<i64, adb::AssignmentOverride>> =
                if pr_alloc_on && asg_peer_reviews {
                    if let Some(pr_sub) = store::peer_review_sub_for_parent(pool, aid).await? {
                        let children =
                            store::peer_review_child_overrides_for_sub(pool, pr_sub.id).await?;
                        Some(
                            children
                                .into_iter()
                                .filter_map(|c| c.parent_override_id.map(|pid| (pid, c)))
                                .collect(),
                        )
                    } else {
                        None
                    }
                } else {
                    None
                };
            let active_ovs_refs: Vec<&adb::AssignmentOverride> =
                active_ovs_owned.iter().collect();
            build_edit_overrides_json(
                pool,
                &rows,
                &active_ovs_refs,
                &readable_non_collab_groups,
                pr_child_ovs.as_ref(),
                &mod_names,
                &extra_override_students,
                &extra_groups,
            )
            .await?
        }
    } else {
        vec![]
    };

    // Group categories
    let mut group_cats: Vec<Value> = store::course_collaborative_group_categories(pool, course_id)
        .await?
        .into_iter()
        .map(|(id, name)| json!({ "id": id, "name": name }))
        .collect();
    // `group_category_deleted_with_submissions?`: the deleted set stays listed
    if let Some(aid) = asg_id {
        if let Some(gc_id) = rows.assignments.get(&aid).and_then(|a| a.group_category_id) {
            if !group_cats.iter().any(|c| c.get("id").and_then(Value::as_i64) == Some(gc_id)) {
                if let Some((name, true)) = store::group_category_name_deleted(pool, gc_id).await? {
                    if store::assignment_has_student_submissions(pool, aid).await? {
                        group_cats.push(json!({ "id": gc_id, "name": name }));
                    }
                }
            }
        }
    }

    let root_folder = files_store::get_or_create_root_folder(
        pool,
        "Course",
        course_id,
        course_env.root_account_id,
        now,
    )
    .await?;
    let root_og = root_outcome_group_json_for_course(
        req,
        course_id,
        course_env.name.as_deref(),
        course_env.root_account_id,
        ctx.can("manage_outcomes"),
    )
    .await?;

    let post_grades_flag = fenv.feature_enabled(&course_target, "post_grades").await?;
    let post_to_sis = post_grades_flag
        || store::has_post_grades_lti_tool(pool, course_id, &account_ids).await?;
    let post_to_sis_default =
        account_inherited_bool(&account_chain, "sis_default_grade_export", false);
    let new_sis_integrations = fenv
        .feature_enabled(&account_target, "new_sis_integrations")
        .await?;
    let sis_syncing = account_inherited_bool(&account_chain, "sis_syncing", false);
    let sis_name_len_flag =
        account_inherited_bool(&account_chain, "sis_assignment_name_length", false);
    let sis_due_date_flag =
        account_inherited_bool(&account_chain, "sis_require_assignment_due_date", false);
    let max_name_length_required = sis_syncing && sis_name_len_flag && new_sis_integrations;
    let due_date_required = sis_syncing && sis_due_date_flag && new_sis_integrations;
    let max_name_length = account_inherited_i64(&account_chain, "sis_assignment_name_length_input");
    let sis_name = root_settings
        .get("sis_name")
        .and_then(|v| match v {
            Yaml::String(s) if !s.is_empty() => Some(s.as_str()),
            _ => None,
        })
        .unwrap_or("SIS");
    let assign_to_tags =
        account_inherited_bool(&account_chain, "allow_assign_to_differentiation_tags", false);
    let can_manage_tags = ctx.can("manage_tags_add")
        || ctx.can("manage_tags_manage")
        || ctx.can("manage_tags_delete");

    let nq_build_btn = fenv
        .feature_enabled(&site_admin_target, "new_quizzes_assignment_build_button")
        .await?;
    let hide_zero_pt = fenv
        .feature_enabled(&site_admin_target, "hide_zero_point_quizzes_option")
        .await?;
    let gs_updates = fenv
        .feature_enabled(&site_admin_target, "grading_scheme_updates")
        .await?;
    let archived_gs = fenv
        .feature_enabled(&site_admin_target, "archived_grading_schemes")
        .await?;
    // `shared/_grading_standard` for `@assignment.grading_standard_or_default`
    let asg_gs = asg_id.and_then(|aid| rows.assignments.get(&aid)).and_then(|a| a.grading_standard_id);
    let mut gs_form = None;
    for id in [asg_gs, course_default_gs].into_iter().flatten() {
        if let Some(row) = store::edit_grading_standard(pool, id).await? {
            let assessed = store::grading_standard_assessed(pool, id, archived_gs).await?;
            gs_form = Some(GradingStandardForm::from_row(&row, course_id, assessed));
            break;
        }
    }
    let gs_form = gs_form.unwrap_or_else(|| Ok(GradingStandardForm::default_instance()));
    let outcomes_decay = fenv
        .feature_enabled(&root_target, "outcomes_new_decaying_average_calculation")
        .await?;
    let pr_alloc = fenv
        .feature_enabled(&course_target, "peer_review_allocation_and_grading")
        .await?;
    let anon_marking = fenv
        .feature_enabled(&course_target, "anonymous_marking")
        .await?;
    let mod_grading = fenv
        .feature_enabled(&course_target, "moderated_grading")
        .await?;
    let anon_inst_ann = fenv
        .feature_enabled(&course_target, "anonymous_instructor_annotations")
        .await?;
    let nq_anon_grading = fenv
        .feature_enabled(&site_admin_target, "anonymous_grading_with_new_quizzes")
        .await?;
    let add_sg_links = fenv
        .feature_enabled(&site_admin_target, "additional_speedgrader_links")
        .await?;
    let instui_nav = fenv.feature_enabled(&root_target, "instui_nav").await?;

    let instructor_count = instructors.len();
    let max_grader_count = if instructor_count < 2 {
        1
    } else {
        std::cmp::min(10, instructor_count - 1)
    };

    let has_graded_subs = match asg_id {
        Some(aid) => store::assignment_has_graded_submissions(pool, aid).await?,
        None => false,
    };
    let has_submitted_subs = match asg_id {
        Some(aid) => store::assignment_has_submitted_submissions(pool, aid).await?,
        None => false,
    };
    let is_module_item = match asg_id {
        Some(aid) => store::assignment_in_any_context_module(pool, aid).await?,
        None => false,
    };

    let mut asg_val = match existing_asg_json {
        Some(mut m) => {
            m.insert("has_submitted_submissions".into(), json!(has_submitted_subs));
            Value::Object(m)
        }
        None => {
            let first_gid = active_group_ids.first().copied();
            let lti_uuid = random_uuid_v4()?;
            let secure_jwt = sign_secure_params_jwt(&lti_uuid)?;
            let mut m = Map::new();
            m.insert("graders_anonymous_to_graders".into(), json!(false));
            m.insert("grader_comments_visible_to_graders".into(), json!(true));
            m.insert("grader_names_visible_to_final_grader".into(), json!(true));
            m.insert("points_possible".into(), Value::Null);
            m.insert("due_at".into(), Value::Null);
            m.insert("assignment_group_id".into(), json!(first_gid));
            m.insert("post_to_sis".into(), json!(post_to_sis_default));
            m.insert("annotatable_attachment_id".into(), Value::Null);
            m.insert("secure_params".into(), Value::String(secure_jwt));
            m.insert("lti_context_id".into(), Value::Null);
            m.insert("course_id".into(), json!(course_id));
            m.insert("name".into(), Value::Null);
            m.insert("suppress_assignment".into(), json!(false));
            m.insert("submission_types".into(), json!([]));
            m.insert("has_submitted_submissions".into(), json!(false));
            m.insert("due_date_required".into(), json!(due_date_required));
            m.insert(
                "max_name_length".into(),
                json!(if max_name_length_required && max_name_length > 0 {
                    max_name_length
                } else {
                    255
                }),
            );
            m.insert("allowed_attempts".into(), json!(-1));
            m.insert("in_closed_grading_period".into(), json!(false));
            m.insert("graded_submissions_exist".into(), json!(false));
            m.insert("omit_from_final_grade".into(), json!(false));
            m.insert("hide_in_gradebook".into(), json!(false));
            if course_turnitin_enabled {
                m.insert("turnitin_enabled".into(), json!(false));
                let ts = canvas_serializers::assignment::build_turnitin_settings_json(
                    None,
                    &default_turnitin_orig,
                )?;
                m.insert("turnitin_settings".into(), Value::Object(ts));
            }
            if rows.active_plugins.contains("vericite") {
                m.insert("vericite_enabled".into(), json!(false));
                m.insert("vericite_settings".into(), canvas_serializers::assignment::vericite_settings_json(None, rows.vericite.as_deref())?);
            }
            m.insert("is_quiz_assignment".into(), json!(false));
            m.insert("can_duplicate".into(), json!(true));
            m.insert("original_course_id".into(), Value::Null);
            m.insert("original_assignment_id".into(), Value::Null);
            m.insert("original_lti_resource_link_id".into(), Value::Null);
            m.insert("original_assignment_name".into(), Value::Null);
            m.insert("original_quiz_id".into(), Value::Null);
            m.insert("workflow_state".into(), json!("unpublished"));
            m.insert("important_dates".into(), json!(false));
            Value::Object(m)
        }
    };
    if let (Some(tool), Value::Object(m)) = (&quiz_tool, &mut asg_val) {
        // `assignment_json` for a `quiz_lti?` assignment with its unsaved tool tag
        m.insert("submission_types".into(), json!(["external_tool"]));
        m.insert("is_quiz_lti_assignment".into(), json!(true));
        let mut frozen = m.get("frozen_attributes").and_then(Value::as_array).cloned().unwrap_or_default();
        frozen.push(json!("submission_types"));
        m.insert("frozen_attributes".into(), Value::Array(frozen));
        m.insert("settings".into(), Value::Null);
        m.insert("external_tool_tag_attributes".into(), json!({ "url": tool.url }));
    }
    if let Value::Object(ref mut m) = asg_val {
        if let Some(t) = req.params.get("title").or_else(|| req.params.get("name")) {
            m.insert("name".into(), Value::String(t.to_string()));
        }
        if let Some(raw_due) = req.params.get("due_at") {
            if raw_due.trim().is_empty() {
                m.insert("due_at".into(), Value::Null);
            } else {
                let tz = crate::routes::calendar::tz::CalTz::resolve(shell.user.time_zone.as_deref())
                    .unwrap_or_else(|_| crate::routes::calendar::tz::CalTz::resolve(None).unwrap());
                let dt = parse_prefill_datetime(raw_due)
                    .or_else(|| crate::time_parse::ar_cast(&tz, raw_due, now));
                match dt {
                    Some(dt) => {
                        m.insert(
                            "due_at".into(),
                            Value::String(dt.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
                        );
                    }
                    None => {
                        m.insert("due_at".into(), Value::Null);
                    }
                }
            }
        }
        if let Some(raw_pts) = req.params.get("points_possible") {
            if raw_pts.trim().is_empty() {
                m.insert("points_possible".into(), Value::Null);
            } else {
                let pts = super::peer_review_crud::ruby_to_f64(&crate::api::Param::Str(
                    raw_pts.to_string(),
                ));
                m.insert("points_possible".into(), json!(pts));
            }
        }
        if let Some(raw_st) = req.params.get("submission_types") {
            if let Some(aid) = asg_id {
                if let Some(asg_page) = store::find_assignment_for_page(pool, course_id, aid).await? {
                    if raw_st == "online_quiz" {
                        if let Some(qid) = asg_page.quiz_id {
                            let loc = append_index_edit_query(
                                format!("{}/courses/{course_id}/quizzes/{qid}/edit", shell.base_url),
                                &req.params,
                            );
                            return Ok(crate::redirect::found(&loc));
                        }
                    } else if raw_st == "discussion_topic" {
                        if let Some(tid) = asg_page.discussion_topic_id {
                            let loc = append_index_edit_query(
                                format!("{}/courses/{course_id}/discussion_topics/{tid}/edit", shell.base_url),
                                &req.params,
                            );
                            return Ok(crate::redirect::found(&loc));
                        }
                    } else if raw_st == "wiki_page"
                        && course_inherited_bool(course_env.settings.as_deref(), &account_chain, "conditional_release", false)
                    {
                        if let Some((_, wp_url, _)) = store::find_wiki_page_for_assignment(pool, aid).await? {
                            let loc = append_index_edit_query(
                                format!("{}/courses/{course_id}/pages/{wp_url}/edit", shell.base_url),
                                &req.params,
                            );
                            return Ok(crate::redirect::found(&loc));
                        }
                    }
                }
            }
            let list: Vec<Value> = raw_st
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| Value::String(s.to_string()))
                .collect();
            m.insert("submission_types".into(), Value::Array(list));
        }
        if let Some(raw_ag) = req.params.get("assignment_group_id") {
            if !raw_ag.trim().is_empty() {
                let gid = crate::api::paginate::ruby_to_i128(raw_ag) as i64;
                if gid > 0 {
                    m.insert("assignment_group_id".into(), json!(gid));
                }
            }
        }
        if root_settings.truthy("suppress_assignments") && req.params.has("suppress_assignment") {
            let b = req.params.boolean("suppress_assignment");
            m.insert("suppress_assignment".into(), json!(b));
        }
        if req.params.has("post_to_sis") {
            let b = req.params.boolean("post_to_sis");
            m.insert("post_to_sis".into(), json!(b));
        }
    }

    let cancel_to = match asg_id {
        _ if is_quiz_lti && fenv.feature_enabled(&root_target, "newquizzes_on_quiz_page").await? => {
            format!("{}/courses/{course_id}/quizzes", shell.base_url)
        }
        Some(aid) => format!("{}/courses/{course_id}/assignments/{aid}", shell.base_url),
        None => format!("{}/courses/{course_id}/assignments", shell.base_url),
    };
    let large_roster_default =
        account_inherited_bool(&account_chain, "large_course_rosters", false);
    let large_roster = course_inherited_bool(
        course_env.settings.as_deref(),
        &account_chain,
        "large_roster",
        large_roster_default,
    );
    let show_sg_link = add_sg_links
        && asg_id.is_some_and(|aid| {
            rows.assignments
                .get(&aid)
                .is_some_and(|a| a.workflow_state == "published" && a.grading_type.as_deref() != Some("not_graded"))
        })
        && !large_roster
        && (ctx.can("manage_grades") || ctx.can("view_all_grades"));

    let tool_ctx = ToolContext::Course(course_id);
    let can_right = |r: &str| ctx.try_can(r);
    let sub_type_tools = crate::page::rce::external_tools_display_hashes_lti_next(
        pool,
        &shell.base_url,
        "submission_type_selection",
        tool_ctx,
        &account_ids,
        &["base_title", "external_url", "selection_width", "selection_height"],
        can_right,
        lti_next,
    )
    .await?;

    let mut env = Map::new();
    let files_tab_enabled = ctx.tab_enabled(page::nav::TAB_FILES);
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &req.host,
            has_user: true,
            context: RceContext::Course {
                account_id: course_env.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled,
            },
            account_chain: Some(&account_chain),
        },
    )
    .await?;

    let can_manage_groups = ctx.can("manage_groups_add") || ctx.can("manage_groups_manage");
    let usage_rights_required = inherited_usage_rights_required(
        course_env.settings.as_deref(),
        account_chain.iter().map(|a| a.settings.as_deref()),
    );
    let rqd = store::course_restrict_quantitative_data(pool, course_id, course_env.account_id)
        .await?
        && !ctx.can("read_as_admin");

    let mut quiz_rubric = None;
    let mut enhanced = false;
    let mut has_rubric = false;
    if let Some(aid) = asg_id.filter(|_| is_quiz_lti) {
        let a = &rows.assignments[&aid];
        let active = super::rubric_views::load_active_rubric(req, shell, pool, &ctx, course_id, aid).await?;
        has_rubric = active.is_some();
        enhanced = fenv.feature_enabled(&site_admin_target, "enhanced_rubrics_assignments").await?
            && fenv.feature_enabled(&course_target, "enhanced_rubrics").await?;
        if enhanced {
            let ai = fenv.feature_enabled(&root_target, "ai_rubrics").await?;
            let assess = fenv.feature_enabled(&course_target, "assignments_2_student").await?
                && fenv.feature_enabled(&root_target, "rubric_self_assessment").await?;
            env.insert("ASSIGNMENT_ID".into(), json!(aid));
            super::rubric_views::insert_enhanced_rubrics_env(&mut env, pool, a, active.as_ref(), now, ai, assess).await?;
            let mastery = fenv.feature_enabled(&root_target, "account_level_mastery_scales").await?;
            env.insert("ACCOUNT_LEVEL_MASTERY_SCALES".into(), json!(mastery));
            let at = env.keys().position(|k| k == "ai_rubrics_enabled").unwrap_or(env.len());
            env.shift_insert(at, "COURSE_ID".into(), json!(course_id));
            env.insert("ROOT_OUTCOME_GROUP".into(), root_og.clone());
        } else {
            quiz_rubric = Some(legacy_rubrics(
                pool, shell, &fenv, &root_target, course_id, a, active.as_ref(), can_manage_rubrics,
                rqd, false, is_module_item, false, false,
            ).await?);
        }
    }

    env.insert("ROOT_FOLDER_ID".into(), json!(root_folder.id));
    env.insert("ROOT_OUTCOME_GROUP".into(), root_og);
    env.insert(
        "ALLOW_ASSIGN_TO_DIFFERENTIATION_TAGS".into(),
        json!(assign_to_tags),
    );
    env.insert(
        "CAN_MANAGE_DIFFERENTIATION_TAGS".into(),
        json!(can_manage_tags),
    );
    env.insert("ASSIGNMENT_GROUPS".into(), Value::Array(groups_json));
    env.insert(
        "ASSIGNMENT_INDEX_URL".into(),
        Value::String(format!("{}/courses/{course_id}/assignments", shell.base_url)),
    );
    env.insert("ASSIGNMENT_OVERRIDES".into(), Value::Array(overrides_json));
    env.insert(
        "AVAILABLE_MODERATORS".into(),
        Value::Array(available_moderators),
    );
    env.insert("COURSE_ID".into(), json!(course_id));
    env.insert("GROUP_CATEGORIES".into(), Value::Array(group_cats));
    env.insert("HAS_GRADED_SUBMISSIONS".into(), json!(has_graded_subs));
    env.insert("KALTURA_ENABLED".into(), json!(false));
    env.insert("HAS_GRADING_PERIODS".into(), json!(!gp_rows.is_empty()));
    env.insert(
        "MODERATED_GRADING_MAX_GRADER_COUNT".into(),
        json!(max_grader_count),
    );
    env.insert(
        "PERMISSIONS".into(),
        json!({
            "can_manage_groups": can_manage_groups,
            "can_edit_grades": ctx.can("manage_grades"),
            "manage_grading_schemes": ctx.can("manage_grading_schemes"),
            "set_grading_scheme": ctx.can("set_grading_scheme"),
            "manage_rubrics": can_manage_rubrics,
        }),
    );
    let migrated = fenv.feature_enabled(&root_target, "lti_asset_processor_tii_migration").await?;
    let platform = similarity::available(pool, course_id, &nearest_first, migrated).await?;
    env.insert("PLAGIARISM_DETECTION_PLATFORM".into(), json!(platform));
    env.insert("POST_TO_SIS".into(), json!(post_to_sis));
    env.insert("SIS_NAME".into(), json!(sis_name));
    env.insert("VALID_DATE_RANGE".into(), course_date_range_json(&course_env));
    env.insert(
        "NEW_QUIZZES_ASSIGNMENT_BUILD_BUTTON_ENABLED".into(),
        json!(nq_build_btn),
    );
    env.insert(
        "HIDE_ZERO_POINT_QUIZZES_OPTION_ENABLED".into(),
        json!(hide_zero_pt),
    );
    env.insert("GRADING_SCHEME_UPDATES_ENABLED".into(), json!(gs_updates));
    env.insert(
        "ARCHIVED_GRADING_SCHEMES_ENABLED".into(),
        json!(archived_gs),
    );
    env.insert(
        "OUTCOMES_NEW_DECAYING_AVERAGE_CALCULATION".into(),
        json!(outcomes_decay),
    );
    env.insert(
        "PEER_REVIEW_ALLOCATION_AND_GRADING_ENABLED".into(),
        json!(pr_alloc),
    );
    if post_to_sis && asg_id.is_none() {
        env.insert("POST_TO_SIS_DEFAULT".into(), json!(post_to_sis_default));
    }
    env.insert("ASSIGNMENT".into(), asg_val);
    env.insert(
        "URL_ROOT".into(),
        Value::String(format!(
            "{}/api/v1/courses/{course_id}/assignments",
            shell.base_url
        )),
    );
    env.insert("CANCEL_TO".into(), Value::String(cancel_to.clone()));
    // `generate_cancel_to_urls`
    if is_quiz_lti {
        let base = format!("{}/courses/{course_id}", shell.base_url);
        env.insert(
            "CAN_CANCEL_TO".into(),
            json!([format!("{base}/quizzes"), format!("{base}/assignments"), format!("{base}/modules"), format!("{base}/gradebook")]),
        );
    } else {
        env.insert("CAN_CANCEL_TO".into(), json!([cancel_to]));
    }
    env.insert("CONTEXT_ID".into(), json!(course_id));
    env.insert("CONTEXT_ACTION_SOURCE".into(), json!("assignments"));
    env.insert("MODERATED_GRADING_GRADER_LIMIT".into(), json!(10));
    env.insert(
        "DUE_DATE_REQUIRED_FOR_ACCOUNT".into(),
        json!(due_date_required),
    );
    env.insert(
        "MAX_NAME_LENGTH_REQUIRED_FOR_ACCOUNT".into(),
        json!(max_name_length_required),
    );
    env.insert("MAX_NAME_LENGTH".into(), json!(max_name_length));
    env.insert("IS_MODULE_ITEM".into(), json!(is_module_item));
    let new_quizzes_by_default = fenv
        .feature_enabled(&course_target, "quizzes_next")
        .await?
        && fenv
            .feature_enabled(&course_target, "new_quizzes_by_default")
            .await?;
    let report_vis = env
        .get("ASSIGNMENT")
        .and_then(|v| v.get("turnitin_settings"))
        .and_then(|v| v.get("originality_report_visibility"))
        .and_then(|v| v.as_str())
        .unwrap_or(&default_turnitin_orig)
        .to_string();
    env.insert("SELECTED_CONFIG_TOOL_ID".into(), json!(selected_tool.as_ref().map(|t| t.0)));
    env.insert("SELECTED_CONFIG_TOOL_TYPE".into(), json!(selected_tool.as_ref().map(|t| &t.1)));
    env.insert("REPORT_VISIBILITY_SETTING".into(), Value::String(report_vis));
    env.insert("SHOW_SPEED_GRADER_LINK".into(), json!(show_sg_link));
    // `GradingPeriod.json_for(@context, @current_user)`
    if !gp_rows.is_empty() {
        let (periods, _) = crate::routes::gradebook::build_grading_periods_json(
            pool,
            &fenv,
            &shell,
            &ctx,
            gp_group.as_ref(),
            &gp_rows,
            req.ctx.clock.now_naive(),
        )
        .await?;
        env.insert("active_grading_periods".into(), Value::Array(periods));
    }
    if let Some(due_time) =
        course_inherited_string(course_env.settings.as_deref(), &account_chain, "default_due_time")
    {
        if !due_time.is_empty() {
            env.insert("DEFAULT_DUE_TIME".into(), json!(due_time));
        }
    }
    env.insert("ANONYMOUS_GRADING_ENABLED".into(), json!(anon_marking));
    env.insert("MODERATED_GRADING_ENABLED".into(), json!(mod_grading));
    env.insert(
        "ANONYMOUS_INSTRUCTOR_ANNOTATIONS_ENABLED".into(),
        json!(anon_inst_ann),
    );
    env.insert(
        "NEW_QUIZZES_ANONYMOUS_GRADING_ENABLED".into(),
        json!(nq_anon_grading),
    );
    let asset_processors = match asg_id {
        Some(aid) => {
            let discussion = rows.assignments.get(&aid).and_then(|a| a.submission_types.as_deref()) == Some("discussion_topic");
            asset_processors_info_for_display(pool, aid, discussion, &shell.locale).await?
        }
        None => vec![],
    };
    env.insert("ASSET_PROCESSORS".into(), Value::Array(asset_processors));
    env.insert(
        "SUBMISSION_TYPE_SELECTION_TOOLS".into(),
        Value::Array(sub_type_tools),
    );
    env.insert("allow_self_signup".into(), json!(true));
    env.insert("group_user_type".into(), json!("student"));
    if gs_updates {
        env.insert("COURSE_DEFAULT_GRADING_SCHEME_ID".into(), json!(course_default_gs));
    }
    // `hash[:ANNOTATED_DOCUMENT]` for an assignment with an annotatable attachment
    if let Some(att_id) = asg_id.and_then(|aid| rows.assignments.get(&aid)).and_then(|a| a.annotatable_attachment_id) {
        if let Some((display_name, context_type, context_id)) = store::attachment_display_context(pool, att_id).await? {
            env.insert(
                "ANNOTATED_DOCUMENT".into(),
                json!({ "display_name": display_name, "context_type": context_type, "context_id": context_id, "id": att_id }),
            );
        }
    }
    for (k, v) in default_tool.clone() {
        env.insert(k.into(), v);
    }
    env.insert("USAGE_RIGHTS_REQUIRED".into(), json!(usage_rights_required));
    env.insert("restrict_quantitative_data".into(), json!(rqd));

    insert_conditional_release_js_env(
        &mut env,
        pool,
        &course_env,
        &account_chain,
        true,
        &ConditionalReleaseOpts {
            active_rules_at: None,
            can_read_or_manage_assignments: true,
        },
    )
    .await?;
    // `ConditionalRelease::Service.assignment_attributes` (the editor can update, so unlocked)
    // the row is there: `rows.assignments.get(&aid)` was checked above
    let cr_row = asg_id.and_then(|aid| rows.assignments.get(&aid).map(|a| (aid, a)));
    if let (Some((aid, a)), Some(Value::Object(cyoe))) = (cr_row, env.get("CONDITIONAL_RELEASE_ENV")) {
        let acct_ids: Vec<i64> = account_chain.iter().map(|ac| ac.id).collect();
        let scheme = assignment_grading_scheme_map(
            pool,
            course_id,
            index_meta.grading_standard_id,
            a.grading_standard_id,
            &acct_ids,
            now,
        )
        .await?;
        let mut m = Map::new();
        m.insert("assignment".into(), cr_assignment_attributes(aid, a, scheme));
        m.extend(cyoe.clone());
        env.insert("CONDITIONAL_RELEASE_ENV".into(), Value::Object(m));
    }
    if let Some(aid) = asg_id {
        if let Some(mc) = super::blueprint::master_course_data(pool, course_id, aid, ctx.can("read_as_admin")).await? {
            env.insert("MASTER_COURSE_DATA".into(), mc);
        }
    }
    let sections = penv::active_course_sections(pool, course_id).await?;
    env.insert("SECTION_LIST".into(), section_list_json(&sections, true));
    env.insert("assignment_attempts_enabled".into(), json!(!is_quiz_lti));
    // `shared/_select_content_dialog`'s `js_env`, from the view
    env.insert("NEW_QUIZZES_BY_DEFAULT".into(), json!(new_quizzes_by_default));

    let omit_from_final = asg_id
        .and_then(|aid| rows.assignments.get(&aid))
        .is_some_and(|a| a.omit_from_final_grade);
    let module_links_new_tab = fenv
        .feature_enabled(&root_target, "module_links_default_new_tab")
        .await
        .unwrap_or(false);
    let asset_manifest = assets::get().map_err(Fallback)?;
    let find_png = asset_manifest
        .url_for("images/find.png")
        .unwrap_or_else(|| "/images/find.png".into());

    // `js_env` writes these values' `Time`s in `Time.zone`
    let zone = shell.zone()?;
    for k in [
        "ASSIGNMENT",
        "ASSIGNMENT_GROUPS",
        "ASSIGNMENT_OVERRIDES",
        "CONDITIONAL_RELEASE_ENV",
        "GROUP_CATEGORIES",
        "MASTER_COURSE_DATA",
        "SECTION_LIST",
        "VALID_DATE_RANGE",
    ] {
        if let Some(v) = env.get_mut(k) {
            crate::page::env_helpers::localize_all_times(v, &zone);
        }
    }
    // The grading standard partial renders after the editor has registered
    // its bundles and JS environment, before the side tabs are rendered.
    let mut editor = Page {
        js_bundles: vec!["select_content_dialog"],
        css_bundles: vec![
            "assignments",
            "assignments_edit",
            "conditional_release_editor",
            "tinymce",
            "select_content_dialog",
            "react_files",
        ],
        env,
        active_tab: Some(tab.into()),
        context_in_env: true,
        ..Page::default()
    };
    let gs_form = match gs_form {
        Ok(form) => form,
        Err(message) => {
            let mut page = ctx.page_k5_mode(shell, editor);
            page.crumbs.clear();
            page.crumb_ids.clear();
            page.context_crumbs = 0;
            let course_param = course_id.to_string();
            let mut params = vec![("course_id", course_param.as_str())];
            let id = asg_id.map(|aid| aid.to_string());
            if let Some(id) = &id {
                params.push(("id", id.as_str()));
            }
            let action = crate::rescue::Action {
                controller: "assignments",
                action: if asg_id.is_some() { "edit" } else { "new" },
                path_params: &params,
                format_json: false,
                context: Some(("Course", course_id)),
            };
            let raised = crate::rescue::Raised {
                class: "ActionView::Template::Error",
                message: &message,
            };
            return crate::rescue::server_error(req, shell, request_facts, &action, &raised, page).await;
        }
    };
    let l = shell.locale.as_str();
    // `I18n.n`: the locale's decimal separator (the bounds stay under 1,000)
    let sep = crate::i18n::lookup(l, "number.format.separator").unwrap_or_else(|| ".".into());
    let localized_rows: Vec<serde_json::Value> = gs_form
        .rows
        .iter()
        .map(|r| {
            let mut r = r.clone();
            for k in ["upper", "lower", "lower_raw"] {
                if let Some(v) = r.get(k).and_then(serde_json::Value::as_str).map(|v| v.replace('.', &sep)) {
                    r[k] = json!(v);
                }
            }
            r
        })
        .collect();
    // `ot :add_to_module, "Add %{item} to *module*"` around the type select
    let add = crate::i18n::t_wrapped(
        l,
        "shared.select_content_dialog.add_to_module",
        "Add %{item} to *module*",
        &[("item", "\u{1}")],
        &[r#"<span class="holder_name">\1</span>"#],
    );
    let (add_before, add_after) = add.split_once('\u{1}').unwrap_or((&add, ""));
    let (add_before, add_after) = (add_before.to_string(), add_after.to_string());
    let to_range = crate::i18n::t(
        l,
        "shared.grading_standard.range_of_numbers",
        "%{lower_number} to %{higher_number}",
        &[("lower_number", ""), ("higher_number", "")],
    );
    editor.css_bundles.push("side_tabs_table");
    if quiz_rubric.is_some() {
        editor.js_bundles.push("edit_rubric");
        editor.css_bundles.push("learning_outcomes");
        if can_manage_rubrics {
            editor.env.insert("context_rubric_associations_url".into(), json!(format!("/courses/{course_id}/rubric_associations")));
        }
    }
    let content = template("edit.html")
        .render(context! {
            omit_from_final_grade => omit_from_final,
            is_quiz_lti => is_quiz_lti,
            persisted_quiz => is_quiz_lti && asg_id.is_some(),
            can_update => can_manage_rubrics,
            enhanced => enhanced,
            has_rubric => has_rubric,
            quiz_rubric => &quiz_rubric,
            in_module => is_module_item,
            assignment_id => asg_id,
            course_id => course_id,
            module_links_default_new_tab => module_links_new_tab,
            gs_id => gs_form.id.map_or_else(|| "blank".to_string(), |id| id.to_string()),
            gs_update_url => &gs_form.update_url,
            gs_title => &gs_form.title,
            gs_read_only => gs_form.read_only,
            gs_first_name => &gs_form.first_name,
            gs_rows => &localized_rows,
            gs_default => gs_form.id.is_none(),
            find_png => &find_png,
            locale => &shell.locale,
            add_before => minijinja::Value::from_safe_string(add_before.clone()),
            add_after => minijinja::Value::from_safe_string(add_after.clone()),
            to_range => &to_range,
        })
        .map_err(|e| Fallback::template_error("edit.html", &e))?;

    let create_title = crate::i18n::t_inferred(l, "Create Assignment", &[]);
    let page_title = match asg_id {
        None => create_title,
        Some(aid) => {
            if rows.assignments.get(&aid).and_then(|a| a.title.as_deref()).is_none() {
                create_title
            } else {
                crate::i18n::t_inferred(l, "Edit Assignment", &[])
            }
        }
    };
    let mut crumbs = vec![Crumb::link(
        if quiz_tab {
            crate::i18n::t(l, "crumbs.quizzes", "Quizzes", &[])
        } else {
            crate::i18n::t(l, "crumbs.assignments", "Assignments", &[])
        },
        format!("/courses/{course_id}/{tab}"),
    )];
    match asg_id {
        None => {
            crumbs.push(Crumb::text(crate::i18n::t_inferred(
                l,
                if !instui_nav {
                    "Create new"
                } else if quiz_tab {
                    "Create Quiz"
                } else {
                    "Create New Assignment"
                },
                &[],
            )));
        }
        Some(aid) => {
            if instui_nav {
                crumbs.push(Crumb::text(crate::i18n::t_inferred(
                    l,
                    if quiz_tab { "Edit Quiz" } else { "Edit Assignment" },
                    &[],
                )));
            } else {
                let t = rows
                    .assignments
                    .get(&aid)
                    .and_then(|a| a.title.clone())
                    .unwrap_or_default();
                crumbs.push(Crumb::link(
                    t,
                    format!("{}/courses/{course_id}/assignments/{aid}", shell.base_url),
                ));
            }
        }
    }

    editor.title = Some(page_title);
    editor.crumbs = crumbs;
    editor.content = content;
    let page = ctx.page_k5_mode(shell, editor);
    page::render(req, shell, page).await
}

async fn build_edit_overrides_json(
    pool: &canvas_db::PgPool,
    rows: &AssignmentRows,
    overrides: &[&adb::AssignmentOverride],
    readable_non_collab_groups: &std::collections::HashSet<i64>,
    pr_child_ovs: Option<&HashMap<i64, adb::AssignmentOverride>>,
    mod_names: &HashMap<i64, String>,
    extra_override_students: &HashMap<i64, Vec<i64>>,
    extra_groups: &HashMap<i64, store::GroupOverrideRow>,
) -> Result<Vec<Value>, Fallback> {
    let fmt_time = |dt: Option<NaiveDateTime>| -> Value {
        match dt {
            Some(t) => Value::String(t.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
            None => Value::Null,
        }
    };
    let mut all_sids: Vec<i64> = Vec::new();
    for o in overrides {
        if o.set_type.as_deref() == Some("ADHOC") {
            if let Some(sids) = rows
                .override_students
                .get(&o.id)
                .or_else(|| extra_override_students.get(&o.id))
            {
                all_sids.extend(sids.iter().copied());
            }
        }
    }
    all_sids.sort();
    all_sids.dedup();
    let user_names: HashMap<i64, Option<String>> = store::user_names_by_ids(pool, &all_sids)
        .await?
        .into_iter()
        .collect();

    let mut out = Vec::with_capacity(overrides.len());
    for o in overrides {
        let mut m = Map::new();
        // `api_json(only: fields)` keeps the order of `fields`
        m.insert("id".into(), json!(o.id));
        m.insert("title".into(), json!(o.title));
        m.insert("unassign_item".into(), json!(o.unassign_item));
        if let Some(aid) = o.assignment_id {
            m.insert("assignment_id".into(), json!(aid));
        }
        if let Some(cmid) = o.context_module_id {
            m.insert("context_module_id".into(), json!(cmid));
        }
        if o.due_at_overridden {
            m.insert("due_at".into(), fmt_time(o.due_at));
            m.insert("all_day".into(), o.all_day.map_or(Value::Null, Value::Bool));
            m.insert(
                "all_day_date".into(),
                o.all_day_date
                    .map_or(Value::Null, |d| Value::String(d.format("%Y-%m-%d").to_string())),
            );
        }
        if o.unlock_at_overridden {
            m.insert("unlock_at".into(), fmt_time(o.unlock_at));
        }
        if o.lock_at_overridden {
            m.insert("lock_at".into(), fmt_time(o.lock_at));
        }
        if let Some(cmid) = o.context_module_id {
            if let Some(cname) = mod_names.get(&cmid) {
                m.insert("context_module_name".into(), Value::String(cname.clone()));
            }
        }
        match o.set_type.as_deref() {
            Some("ADHOC") => {
                let sids = rows
                    .override_students
                    .get(&o.id)
                    .or_else(|| extra_override_students.get(&o.id))
                    .cloned()
                    .unwrap_or_default();
                let students: Vec<Value> = sids
                    .iter()
                    .map(|uid| {
                        json!({
                            "id": uid,
                            "name": user_names.get(uid).and_then(|n| n.as_deref()),
                        })
                    })
                    .collect();
                m.insert("student_ids".into(), json!(sids));
                m.insert("students".into(), Value::Array(students));
            }
            Some("CourseSection") => {
                m.insert("course_section_id".into(), o.set_id.into());
                if let Some(sec) = o.set_id.and_then(|sid| rows.base.sections.get(&sid)) {
                    m.insert("title".into(), Value::String(sec.name.clone()));
                }
            }
            Some("Group") => {
                let Some(gid) = o.set_id else {
                    return Err(Fallback::nil_method("non_collaborative?"));
                };
                if let Some(g) = rows.groups.get(&gid) {
                    m.insert("group_id".into(), json!(gid));
                    m.insert("non_collaborative".into(), json!(g.non_collaborative));
                    m.insert("group_category_id".into(), json!(g.group_category_id));
                    if let Some(ref name) = g.name {
                        m.insert("title".into(), Value::String(name.clone()));
                    }
                } else if let Some(g) = extra_groups.get(&gid) {
                    m.insert("group_id".into(), json!(gid));
                    m.insert("non_collaborative".into(), json!(g.non_collaborative));
                    m.insert("group_category_id".into(), json!(g.group_category_id));
                    if let Some(ref name) = g.name {
                        m.insert("title".into(), Value::String(name.clone()));
                    }
                } else {
                    return Err(Fallback::nil_method("non_collaborative?"));
                }
                if m.get("non_collaborative") == Some(&Value::Bool(true)) && !readable_non_collab_groups.contains(&gid) {
                    m.remove("title");
                }
            }
            Some("Course") => {
                m.insert("course_id".into(), o.set_id.into());
            }
            Some("Noop") => {
                m.insert("noop_id".into(), o.set_id.into());
            }
            _ => {}
        }
        if let Some(pr_map) = pr_child_ovs {
            let pr_val = match pr_map.get(&o.id) {
                Some(child) => json!({
                    "id": child.id,
                    "due_at": fmt_time(child.due_at),
                    "unlock_at": fmt_time(child.unlock_at),
                    "lock_at": fmt_time(child.lock_at),
                }),
                None => Value::Null,
            };
            m.insert("peer_review_dates".into(), pr_val);
        }
        out.push(Value::Object(m));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 5. `assignments#syllabus` & `assignments#rubric`
// ---------------------------------------------------------------------------

async fn syllabus_inner(
    req: Req,
    raw_course: String,
    headers: axum::http::HeaderMap,
    facts: crate::rescue::RequestFacts,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    let course_id = parse_id(&raw_course, "course_id")?;
    // the page's only server-side time is the mini calendar's `Time.zone.today`
    let shell = if req.ctx.login.is_some() {
        Shell::load_k5(&req).await?
    } else if crate::routes::auth::login_redirect::anon_can_read_course(&req, course_id).await?
        // `public_syllabus` grants a nil user `read_syllabus` without `read`
        || crate::routes::auth::login_redirect::anon_course_grants(&req, course_id, "read_syllabus").await?
    {
        Shell::load_anonymous(&req).await?
    } else {
        // `authorized_action(@context, nil, [:read, :read_syllabus])`
        let cookie = headers.get(axum::http::header::COOKIE).and_then(|v| v.to_str().ok());
        return crate::routes::auth::login_redirect::unauthorized_to_login(&req, cookie)
            .map(crate::routes::auth::login_redirect::no_cache);
    };
    let opts = LoadOpts { k5: true, horizon: true, ..LoadOpts::default() };
    let ctx = CourseShell::load_opts(&req, &shell, course_id, SYLLABUS_RIGHTS, opts).await?;
    if !ctx.can("read") && !ctx.can("read_syllabus") {
        // `rce_js_env` ran first
        let env = crate::routes::discussions::pages::rce_env_for_course(&req, &shell, &ctx, course_id).await?;
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts { env: env, active_tab: Some("assignments"), ..Default::default() },
        )
        .await;
    }
    if !ctx.tab_enabled(page::nav::TAB_SYLLABUS) {
        return crate::routes::discussions::pages::redirect_course_tab_disabled(
            &req,
            &headers,
            &shell.base_url,
            course_id,
        );
    }
    let pool = req.ctx.app.db.default_pool();
    let course = store::syllabus_course(pool, course_id).await?;
    if ctx.elementary_homeroom() && !ctx.can("read_announcements") {
        // The sidebar partial calls a helper exposed only by CoursesController.
        // AssignmentsController has already set the RCE and tutorial env, but
        // the view has not reached the syllabus bundles or its summary data.
        let mut env = crate::routes::discussions::pages::rce_env_for_course(&req, &shell, &ctx, course_id).await?;
        insert_context_action_source(&mut env, ContextActionSource::Syllabus);
        insert_tutorial_js_env(&mut env, pool, &flag_env(&req, &shell), &shell, true, ctx.can("manage")).await?;
        let mut page = ctx.page_k5_mode(&shell, Page {
            active_tab: Some("assignments".into()),
            js_bundles: vec!["course_show_secondary"],
            css_bundles: vec!["course_show_secondary"],
            context_in_env: true,
            env,
            ..Page::default()
        });
        page.crumbs.clear();
        page.crumb_ids.clear();
        page.context_crumbs = 0;
        let action = crate::rescue::Action {
            controller: "assignments",
            action: "syllabus",
            path_params: &[("course_id", raw_course.as_str())],
            format_json: false,
            context: Some(("Course", course_id)),
        };
        let cause = "undefined local variable or method 'visible_self_enrollment_option' for an instance of #<Class:0x0000000000000000>";
        let raised = crate::rescue::Raised {
            class: "ActionView::Template::Error",
            message: &format!("{cause} caused by {cause}"),
        };
        return crate::rescue::server_error_for_team(
            &req, &shell, &facts, &action, &raised, page, "learning-experience",
        ).await;
    }
    let SyllabusView { env, content, right_side, show_summary } =
        syllabus_view(&req, &shell, &ctx, course_id, &course, None).await?;
    let k5 = ctx.elementary_enabled();
    let horizon = ctx.horizon_course();
    let name = ctx.course.name.clone().unwrap_or_default();
    let mut css_bundles = vec!["tinymce"];
    if show_summary {
        css_bundles.push("syllabus");
    }
    // `show_student_view_button?`: `assignments#syllabus` => TAB_SYLLABUS
    let student_view_button = (ctx.can("use_student_view") && !ctx.tab_hidden(crate::page::nav::TAB_SYLLABUS))
        .then(|| format!("/courses/{course_id}/student_view/1"));
    let page = ctx.page_k5_mode(
        &shell,
        Page {
            // the `provide :page_title` block keeps its newlines
            title: Some(if k5 {
                format!("\n  Important Info for {name}\n")
            } else if horizon {
                format!("\n  Overview for {name}\n")
            } else {
                format!("\n  Syllabus for {name}\n")
            }),
            css_bundles,
            env,
            // `add_crumb(t("#crumbs.syllabus", "Syllabus"))`: no url
            crumbs: vec![Crumb::text(if k5 {
                "Important Info"
            } else if horizon {
                "Overview"
            } else {
                "Syllabus"
            })],
            active_tab: Some("syllabus".into()),
            context_in_env: true,
            content,
            right_side,
            // `deferred_js_bundle :syllabus`
            deferred_js_bundles: vec!["syllabus"],
            student_view_button,
            ..Page::default()
        },
    );
    let resp = page::render(&req, &shell, Page { immersive_reader_page: true, ..page }).await?;
    // `log_asset_access(["syllabus", @context], "syllabus", "other")`
    // `log_asset_access` needs a user; logged once no Fallback can follow
    let me = shell.user.id;
    if !shell.anonymous {
        let membership_type = canvas_db::courses_rows::first_course_enrollment_type(pool, course_id, me).await?;
        let _ = canvas_db::courses_rows::log_course_asset_access(
            pool,
            me,
            course_id,
            course.root_account_id,
            &format!("syllabus:course_{course_id}"),
            "syllabus",
            "other",
            membership_type.as_deref(),
            course.name.as_deref(),
            req.ctx.clock.now_naive(),
        )
        .await;
    }
    Ok(resp)
}

pub(crate) struct SyllabusView {
    pub env: Map<String, Value>,
    pub content: String,
    pub right_side: Option<String>,
    pub show_summary: bool,
}

/// Shared syllabus partials. On the course home page the course name is
/// the heading and CoursesController already provided the tutorial data.
pub(crate) async fn syllabus_view(
    req: &Req,
    shell: &Shell,
    ctx: &CourseShell,
    course_id: i64,
    course: &store::SyllabusCourse,
    home_header: Option<&str>,
) -> Result<SyllabusView, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let zone = shell.zone()?;
    let can_read = ctx.can("read");
    let body = course.syllabus_body.as_deref();
    let summary = Settings::parse(course.settings.as_deref())
        .get("syllabus_course_summary")
        .map_or(true, |v| !matches!(v, Yaml::Boolean(false)) && !matches!(v, Yaml::String(s) if s == "false" || s == "0"));
    let weighted = course.group_weighting_scheme.as_deref() == Some("percent");
    // `weighted_grading_periods?` swaps the group weights for the periods'
    let weighted_periods = if summary {
        store::weighted_term_grading_periods(pool, course_id, course.enrollment_term_id).await?
    } else {
        None
    };
    let groups = if summary && weighted_periods.is_none() {
        let mut g = store::syllabus_assignment_groups(pool, course_id).await?;
        if weighted && g.windows(2).any(|w| w[0].0 == w[1].0) {
            // Rails orders ties by an ICU collation key on `name`.
            g.sort_by(|a, b| {
                a.0.cmp(&b.0).then_with(|| {
                    let ka = canvas_core::icu_collation::collation_key(a.1.as_deref().unwrap_or(""));
                    let kb = canvas_core::icu_collation::collation_key(b.1.as_deref().unwrap_or(""));
                    ka.cmp(&kb).then_with(|| a.1.cmp(&b.1))
                })
            });
        }
        g
    } else {
        vec![]
    };
    let fenv = flag_env(req, shell);
    let acct_target = Target::existing(&fenv, ContextRef::Account(course.account_id))
        .await?;
    let versioning = fenv.feature_enabled(&acct_target, "syllabus_versioning").await?;
    // `syllabus_user_content`: `user_content(body, user:, is_public:, location:)`
    let rendered_body: Option<String> = match body {
        Some(b) if !syllabus_body_is_plain(b) => {
            let root = Target::account(&fenv, course.root_account_id).await?;
            let location = format!("course_syllabus_{course_id}");
            let tagged = fenv.feature_enabled(&root, "disable_file_verifiers_in_public_syllabus").await?;
            let c = crate::user_content::Content {
                ctx_type: "Course",
                ctx_id: course_id,
                media_ctx: None,
                location: tagged.then_some(location.as_str()),
                viewer: (can_read && !shell.anonymous).then_some(shell.user.id),
                is_public: !can_read,
            };
            let ureq = crate::user_content::Req { ctx: &req.ctx, origin: &shell.base_url, no_verifiers: false };
            Some(crate::user_content::rewrite_html(&ureq, b, &c).await?)
        }
        other => other.map(str::to_string),
    };
    let can_edit = ctx.can("manage_course_content_edit");
    let can_manage_content = ctx.can("manage_course_content_add")
        || ctx.can("manage_course_content_edit")
        || ctx.can("manage_course_content_delete");

    // `rce_js_env` runs first in the action.
    let mut env = Map::new();
    let files_tab_enabled = ctx.tab_enabled(page::nav::TAB_FILES);
    insert_rce_js_env(
        &mut env,
        &RceInputs {
            pool,
            test_mode: req.ctx.app.test_mode,
            domain: &req.host,
            has_user: !shell.anonymous,
            context: RceContext::Course {
                account_id: course.account_id,
                can_upload_files: ctx.can("manage_files_add"),
                can_edit_files: ctx.can("manage_files_edit"),
                read_as_admin: ctx.can("read_as_admin"),
                files_tab_enabled,
            },
            account_chain: None,
        },
    )
    .await?;
    if home_header.is_none() {
        insert_context_action_source(&mut env, ContextActionSource::Syllabus);
        insert_tutorial_js_env(&mut env, pool, &fenv, shell, true, ctx.can("manage")).await?;
        if summary {
            env.insert("SYLLABUS_PER_PAGE".into(), json!(100));
        }
    }
    env.insert("CAN_READ".into(), json!(can_read));
    env.insert("SYLLABUS_BODY".into(), json!(rendered_body.as_deref().unwrap_or("")));

    let today = zone.today(req.ctx.clock.now_naive());
    let locale = shell.locale.as_str();
    let offset = crate::i18n::lookup(locale, "dow_offset").and_then(|s| s.parse().ok()).unwrap_or(0);
    let weeks = mini_calendar_weeks(today, offset);
    let month_name = crate::i18n::lookup_seq(locale, "date.month_names")
        .and_then(|months| months.get(today.month() as usize).cloned().flatten())
        .unwrap_or_else(|| MONTH_NAMES[today.month0() as usize].into());
    let day_names = crate::i18n::lookup_seq(locale, "date.day_names")
        .unwrap_or_else(|| DAY_NAMES.iter().map(|s| Some(s.to_string())).collect());
    let year = today.year();
    let mut tally = 0.0;
    let groups_ctx: Vec<Value> = groups
        .iter()
        .map(|(_, name, w)| {
            tally += w.unwrap_or(0.0);
            json!({
                "name": name.clone().unwrap_or_else(|| "Group".into()),
                "weight_display": w.map_or_else(|| "none".to_string(), percentage),
            })
        })
        .collect();
    let k5 = ctx.elementary_enabled();
    let horizon = ctx.horizon_course();
    let show_summary = summary && !k5 && !horizon;
    let help_text_html = if horizon {
        String::new()
    } else if k5 {
        crate::redirect::html_escape(&crate::i18n::t_inferred(
            locale, "You can add important information here that you want to display under the Resources tab.", &[],
        ))
    } else {
        let help = crate::i18n::t(locale, "assignments.syllabus_content.instructions.syllabus",
            "The syllabus page shows a table-oriented view of the course schedule, and the basics of\ncourse grading.  You can add any other comments, notes, or thoughts you have about the course\nstructure, course policies or anything else.\n\nTo add some comments, click the \"Edit\" link at the top.", &[]);
        redcarpet::render_html(&crate::redirect::html_escape(&help), "")
    };
    let tpl = templates();
    let content = tpl
        .get_template("syllabus.html")
        .and_then(|t| {
            t.render(context! {
                locale,
                header_content => home_header.unwrap_or(if k5 { "Important Info" } else if horizon { "Overview" } else { "Course Syllabus" }),
                show_summary,
                can_edit,
                syllabus_versioning => versioning,
                course_id,
                syllabus_body_html => rendered_body.as_deref().unwrap_or(""),
                show_help_text => can_manage_content && body.is_none_or(|b| b.trim().is_empty()),
                help_text_html,
                csrf_input => syllabus_csrf_input(req),
                k5, horizon,
                show_summary_checkbox => !k5 && !horizon,
                syllabus_course_summary => summary,
            })
        })
        .map_err(|e| Fallback::template_error("syllabus", &e))?;
    let right_side = if k5 {
        None
    } else {
        Some(
            tpl.get_template("syllabus_right_side.html")
                .and_then(|t| {
                    t.render(context! {
                        syllabus_course_summary => summary,
                        locale,
                        mini_calendar => !horizon,
                        month_name,
                        year_number => year,
                        month_number => today.month(),
                        day_names,
                        weeks,
                        weighted,
                        weighted_periods => weighted_periods.as_ref().map(|ps| ps
                            .iter()
                            .map(|(title, w)| json!({
                                "title": title.clone().unwrap_or_else(|| "Grading Period".into()),
                                "weight_display": w.map_or_else(|| "none".to_string(), percentage),
                            }))
                            .collect::<Vec<_>>()),
                        groups => groups_ctx,
                        total_weight_display => percentage(tally),
                    })
                })
                .map_err(|e| Fallback::template_error("syllabus right side", &e))?,
        )
    };

    Ok(SyllabusView { env, content, right_side, show_summary })
}

const MONTH_NAMES: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
    "November", "December",
];
const DAY_NAMES: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// `user_content` reparses the body with Nokogiri; only bodies it leaves byte-identical are served.
fn syllabus_body_is_plain(b: &str) -> bool {
    let mut rest = b;
    if b.contains('&') {
        return false;
    }
    while let Some(i) = rest.find('<') {
        let Some(j) = rest[i..].find('>') else { return false };
        let tag = &rest[i + 1..i + j];
        if !matches!(tag, "p" | "/p" | "strong" | "/strong" | "em" | "/em" | "br") {
            return false;
        }
        rest = &rest[i + j + 1..];
    }
    !rest.contains('>')
}

/// `I18n.n(x, percentage: true)`: precision 5, insignificant zeros stripped.
fn percentage(x: f64) -> String {
    let s = format!("{x:.5}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{s}%")
}

fn syllabus_csrf_input(req: &Req) -> String {
    if !req.ctx.csrf.protect {
        return String::new();
    }
    let mut pad = [0u8; canvas_core::csrf::TOKEN_LEN];
    getrandom::fill(&mut pad).expect("OS randomness");
    let tok = canvas_core::csrf::mask(&req.ctx.csrf.token, pad);
    format!(
        "<input type=\"hidden\" name=\"authenticity_token\" value=\"{}\" autocomplete=\"off\" />",
        crate::redirect::html_escape(&tok)
    )
}

/// `calendars/_mini_calendar.html.erb`'s six weeks, offset from the Sunday on or before the
/// last day of the previous month.
fn mini_calendar_weeks(today: chrono::NaiveDate, offset: i64) -> Vec<Vec<Value>> {
    let first = today.with_day(1).expect("day 1");
    let last_prev = first.pred_opt().expect("prev day");
    let mut day = last_prev - chrono::Duration::days(i64::from(last_prev.weekday().num_days_from_sunday()) - offset);
    let cur = first.month();
    let mut weeks = vec![];
    for _ in 0..6 {
        let mut week = vec![];
        for _ in 0..7 {
            let month_class = if day.month() == cur {
                "current_month".to_string()
            } else if day.month() == (cur + 1) % 12 {
                "other_month next_month".to_string()
            } else {
                "other_month previous_month".to_string()
            };
            let today_class = if day == today { " today" } else { "" };
            week.push(json!({
                "id": day.format("mini_day_%Y_%m_%d").to_string(),
                "class_attr": format!("mini_calendar_day day {month_class}{today_class} {}", day.format("date_%m_%d_%Y")),
                "sr_date": day.format("%e %B %Y").to_string(),
                "day": day.day(),
            }));
            day = day.succ_opt().expect("next day");
        }
        weeks.push(week);
    }
    weeks
}

fn yaml_list_has_item_type(raw: &str, item_id: i64, req_type: &str) -> bool {
    let Ok(doc) = canvas_core::yaml::decode(raw) else {
        return false;
    };
    let canvas_core::yaml::Value::Array(items) = doc else {
        return false;
    };
    for item in items {
        let entries = match item {
            canvas_core::yaml::Value::Hash(e)
            | canvas_core::yaml::Value::HashWithIndifferentAccess(e) => e,
            _ => continue,
        };
        let mut id_match = false;
        let mut type_match = false;
        for (k, v) in entries {
            let ks = match k {
                canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) => s,
                _ => continue,
            };
            if ks == "id" {
                if matches!(v, canvas_core::yaml::Value::Int(n) if n == item_id) {
                    id_match = true;
                }
            } else if ks == "type" {
                if matches!(v, canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) if s == req_type) {
                    type_match = true;
                }
            }
        }
        if id_match && type_match {
            return true;
        }
    }
    false
}

fn parse_prefill_datetime(raw: &str) -> Option<NaiveDateTime> {
    let s = raw.trim();
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(dt.naive_utc());
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M:%S UTC",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(dt);
        }
    }
    if let Ok(d) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return d.and_hms_opt(0, 0, 0);
    }
    None
}

async fn rubric_inner(
    req: Req,
    raw_course: String,
    raw_asg: String,
    headers: axum::http::HeaderMap,
) -> Result<Response, Fallback> {
    crate::api::format::segment(&raw_course)?;
    crate::api::format::segment(&raw_asg)?;
    let course_id = parse_id(&raw_course, "course_id")?;
    let asg_id = parse_id(&raw_asg, "assignment_id")?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, SHOW_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    let Some(asg_page) = store::find_assignment_for_page(pool, course_id, asg_id).await? else {
        return Err(Fallback::not_found_at(ErrorAt::new("Course", course_id, Some("assignments"))));
    };
    if asg_page.workflow_state == "deleted" {
        return Err(Fallback::not_found_at(ErrorAt::new("Course", course_id, Some("assignments"))));
    }
    let can_read = assignment_perm(&req, &shell, course_id, asg_id, "read").await?;
    if !can_read {
        return crate::routes::discussions::pages::render_course_unauthorized(
            &req,
            &shell,
            ctx,
            &headers,
            crate::routes::discussions::pages::CourseUnauthOpts { env: Map::new(), active_tab: Some("assignments"), ..Default::default() },
        )
        .await;
    }
    let can_update = assignment_perm(&req, &shell, course_id, asg_id, "update").await?;

    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let fenv = flag_env(&req, &shell);
    let root_target = Target::existing(&fenv, ContextRef::Account(course_env.root_account_id))
        .await?;
    let non_scoring_rubrics = fenv
        .feature_enabled(&root_target, "non_scoring_rubrics")
        .await?;
    let range_rating_enabled = fenv
        .feature_enabled(&root_target, "rubric_criterion_range")
        .await?;
    let rqd = store::course_restrict_quantitative_data(pool, course_id, course_env.account_id)
        .await?;

    let active_rubric =
        super::rubric_views::load_active_rubric(&req, &shell, pool, &ctx, course_id, asg_id).await?;
    let has_active_rubric = active_rubric.is_some();

    let asset_manifest = assets::get().map_err(Fallback)?;
    let find_png = asset_manifest
        .url_for("images/find.png")
        .unwrap_or_else(|| "/images/find.png".into());
    let rubric_comment_png = asset_manifest
        .url_for("images/rubric_comment.png")
        .unwrap_or_else(|| "/images/rubric_comment.png".into());
    let rubric_png = asset_manifest
        .url_for("images/rubric.png")
        .unwrap_or_else(|| "/images/rubric.png".into());

    let show_grading = !matches!(
        asg_page.submission_types.as_deref(),
        Some("online_quiz" | "not_graded")
    );
    let active_rubric_html = if let Some(ref ar) = active_rubric {
        super::rubric_views::render_active_rubric_html(
            pool,
            templates(),
            ar,
            &super::rubric_views::RenderRubricOpts {
                course_id,
                base_url: &shell.base_url,
                locale: &shell.locale,
                find_png: &find_png,
                rubric_comment_png: &rubric_comment_png,
                editable: can_update,
                edit_view: true,
                restrict_quantitative_data: rqd,
                non_scoring_rubrics,
                range_rating_enabled,
                show_grading_checkbox: show_grading,
                viewer_is_student: store::user_has_active_student_enrollment(pool, course_id, shell.user.id).await?,
            },
        )
        .await?
    } else {
        String::new()
    };

    let root_og = root_outcome_group_json_for_course(
        &req,
        course_id,
        course_env.name.as_deref(),
        course_env.root_account_id,
        ctx.can("manage_outcomes"),
    )
    .await?;

    let asg_points_possible = adb::assignments(pool, &[asg_id])
        .await?
        .into_iter()
        .next()
        .and_then(|a| a.points_possible);

    super::rubric_views::render_rubric_dialog_response(
        templates(),
        super::rubric_views::PartialDialogParams {
            course_id,
            assignment_id: asg_id,
            base_url: &shell.base_url,
            find_png: &find_png,
            rubric_comment_png: &rubric_comment_png,
            rubric_png: &rubric_png,
            points_possible: asg_points_possible,
            can_update,
            non_scoring_rubrics,
            show_grading,
            active_rubric_html,
            has_active_rubric,
            root_outcome_group_json: root_og.to_string(),
        },
    )
}

/// `MarkDonePresenter`: the module item (`module_item_id`, else the one item of
/// this assignment in `module_items_visible_to`), and when it `has_requirement?`
/// (a `must_mark_done` requirement for a `participate_as_student` user),
/// `(item id, module id, checked?)`.
async fn mark_done_state(
    req: &Req,
    pool: &canvas_db::PgPool,
    course_id: i64,
    asg_id: i64,
    me: i64,
    participate_as_student: bool,
) -> Result<Option<(i64, i64, bool)>, Fallback> {
    // `item_id.present? && item_id.respond_to?(:to_i)`, then `to_i != 0`
    let item_id = match req.params.get("module_item_id").filter(|s| !s.is_empty()) {
        Some(raw) => i64::try_from(crate::api::paginate::ruby_to_i128(raw)).ok().filter(|&n| n != 0),
        None => {
            let ids = store::assignment_visible_module_item_ids(pool, asg_id).await?;
            if ids.len() > 1 {
                // `module_items_visible_to` filters an assignment's tags all together (by
                // assignment visibility), so more than one active tag never infers an item.
                return Ok(None);
            }
            ids.first().copied()
        }
    };
    let Some(item_id) = item_id else {
        return Ok(None);
    };
    let Some((module_id, cr_yaml)) = store::module_item_completion_info(pool, course_id, item_id).await? else {
        // `ContentTag.find` raises outside the course too
        return Err(Fallback::NOT_FOUND);
    };
    if !participate_as_student {
        return Ok(None);
    }
    let required = cr_yaml
        .as_deref()
        .is_some_and(|raw| yaml_list_has_item_type(raw, item_id, "must_mark_done"));
    if !required {
        return Ok(None);
    }
    let checked = store::module_progression_requirements_met(pool, module_id, me)
        .await?
        .as_deref()
        .is_some_and(|raw| yaml_list_has_item_type(raw, item_id, "must_mark_done"));
    Ok(Some((item_id, module_id, checked)))
}

/// `external_tools_menu_items(tools, link_class: "menu_tool_link", settings_key:
/// :assignment_menu, in_list: true, url_params: {assignments: [id]})`: the
/// display hash's URL takes the params through `parse_nested_query.merge.to_query`
/// (keys sorted), and the icon partial renders before the escaped title.
fn assignment_menu_items(tools: &[Value], asg_id: i64) -> String {
    use crate::page::nav::esc;
    let mut out = String::new();
    for t in tools {
        // rce::display_hashes_inner supplies a numeric id and a launch URL.
        let id = &t["id"];
        let base = t["base_url"].as_str().unwrap_or_default();
        let (path, query) = base.split_once('?').unwrap_or((base, ""));
        let params = crate::api::Params::from_query(&format!("{query}&assignments[]={asg_id}"));
        let href = format!("{path}?{}", params.to_query(&[]));
        let attr = |v: &Value| match v {
            Value::String(s) => esc(s),
            Value::Null => String::new(),
            _ => esc(&v.to_string()),
        };
        let launch_method = attr(&t["launch_method"]);
        let present = |v: &&Value| !matches!(v, Value::Null | Value::Bool(false));
        let icon = if let Some(class) = t.get("canvas_icon_class").filter(present) {
            format!("\n\n\n  <i class=\"{}\"></i>\n", attr(class))
        } else if let Some(url) = t.get("icon_url").filter(present) {
            format!(
                "\n\n\n  <img class=\"icon lti_tool_icon\" alt=\"\" src=\"{}\" />\n",
                attr(url)
            )
        } else {
            "\n\n\n".to_string()
        };
        out.push_str(&format!(
            "<li role=\"presentation\" class=\"assignment_menu\"><a href=\"{}\" data-tool-id=\"{id}\" data-tool-launch-type=\"assignment_menu\" data-tool-launch-method=\"{launch_method}\" class=\"menu_tool_link\">{icon}{}</a></li>",
            esc(&href),
            attr(&t["title"]),
        ));
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out
}
