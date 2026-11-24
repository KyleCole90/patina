//! HTML page handlers for route group `assignments`:
//! - `GET /courses/:course_id/assignments/:assignment_id/moderate` (`assignments#show_moderate`)
//! - `GET /courses/:course_id/assignments/:assignment_id/peer_reviews` (`assignments#peer_reviews`)
//! - `GET /courses/:course_id/assignments/:id` (`assignments#show`)
//! - `GET /courses/:course_id/assignments/new` (`assignments#new`)
//! - `GET /courses/:course_id/assignments/:id/edit` (`assignments#edit`)
//! - `GET /courses/:course_id/assignments/syllabus` (`assignments#syllabus`)
//! - `GET /courses/:course_id/assignments/:assignment_id/rubric` (`assignments#rubric`)

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_db::assignments_store as store;
use canvas_db::feature_flags::ContextRef;
use canvas_db::page_env_store as penv;
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value, json};
use yaml_rust2::Yaml;

use super::parse_id;
use crate::AppState;
use crate::api::Fallback;
use crate::page::{self, CourseShell, Crumb, Page, Req, Shell};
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
    "manage_tags_edit",
    "manage_tags_delete",
];

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

pub async fn show_moderate(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| show_moderate_inner(req, course, assignment)).await
}

pub async fn peer_reviews(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| peer_reviews_inner(req, course, assignment)).await
}

pub async fn show_assignment(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| show_assignment_inner(req, course, id)).await
}

pub async fn new_assignment(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| new_assignment_inner(req, course)).await
}

pub async fn edit_assignment(
    State(app): State<AppState>,
    Path((course, id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| edit_assignment_inner(req, course, id)).await
}

pub async fn syllabus(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| syllabus_inner(req, course)).await
}

pub async fn rubric(
    State(app): State<AppState>,
    Path((course, assignment)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| rubric_inner(req, course, assignment)).await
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

async fn account_allows_right(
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
) -> Result<Response, Fallback> {
    if raw_asg.contains('.') {
        return Err(Fallback("assignments#show_moderate format suffix"));
    }
    let course_id = parse_id(&raw_course, "course_id")?;
    let asg_id = parse_id(&raw_asg, "assignment_id")?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, SHOW_RIGHTS).await?;

    let pool = req.ctx.app.db.default_pool();
    let Some(asg) = store::find_assignment_for_page(pool, course_id, asg_id).await? else {
        return Err(Fallback("assignments HTML 404 error page"));
    };
    if !asg.moderated_grading || asg.workflow_state != "published" {
        return Err(Fallback("assignments HTML 404 error page"));
    }

    let me = shell.user.id;
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback("show_moderate course row"))?;
    let acct_select_final =
        account_allows_right(&req, &shell, course_env.account_id, "select_final_grade").await?;
    let permits_moderation = asg.final_grader_id == Some(me) || acct_select_final;
    if !permits_moderation {
        return Err(Fallback("assignments#show_moderate unauthorized HTML"));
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

    let page = ctx.page(Page {
        title: Some(title.clone()),
        js_bundles: vec!["assignment_grade_summary"],
        css_bundles: vec!["assignment_grade_summary"],
        env,
        crumbs: vec![
            Crumb::link(
                "Assignments",
                format!("{}/courses/{course_id}/assignments", shell.base_url),
            ),
            Crumb::link(
                title,
                format!("{}/courses/{course_id}/assignments/{}", shell.base_url, asg.id),
            ),
            Crumb::text("Moderate"),
        ],
        active_tab: Some("assignments"),
        context_in_env: true,
        content: String::new(),
        ..Page::default()
    });
    page::render(&req, &shell, page).await
}

// ---------------------------------------------------------------------------
// 2. `assignments#peer_reviews` (`GET /courses/:id/assignments/:asg_id/peer_reviews`)
// ---------------------------------------------------------------------------

async fn peer_reviews_inner(
    req: Req,
    raw_course: String,
    raw_asg: String,
) -> Result<Response, Fallback> {
    if raw_asg.contains('.') {
        return Err(Fallback("assignments#peer_reviews format suffix"));
    }
    let course_id = parse_id(&raw_course, "course_id")?;
    let asg_id = parse_id(&raw_asg, "assignment_id")?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, SHOW_RIGHTS).await?;

    let pool = req.ctx.app.db.default_pool();
    let Some(asg) = store::find_assignment_for_page(pool, course_id, asg_id).await? else {
        return Err(Fallback("assignments HTML 404 error page"));
    };
    if asg.workflow_state == "deleted" {
        return Err(Fallback("assignments HTML 404 error page"));
    }

    if !asg.peer_reviews {
        let loc = format!("{}/courses/{course_id}/assignments/{}", shell.base_url, asg.id);
        return Ok(crate::redirect::found(&loc));
    }

    let fenv = flag_env(&req, &shell);
    let course_target = Target::load(&fenv, ContextRef::Course(course_id))
        .await?
        .ok_or(Fallback("peer_reviews course flag target"))?;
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
        let is_observer = store::user_is_active_observer(pool, course_id, me).await?;
        if is_observer {
            return Err(Fallback("assignments#peer_reviews observer a2 view"));
        }
        let emojis_enabled = fenv
            .feature_enabled(&course_target, "submission_comment_emojis")
            .await?;
        let course_env = penv::course_env(pool, course_id)
            .await?
            .ok_or(Fallback("peer_reviews course row"))?;
        let root_target = Target::load(&fenv, ContextRef::Account(course_env.root_account_id))
            .await?
            .ok_or(Fallback("peer_reviews root flag target"))?;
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
            format!("{}/courses/{course_id}/assignments", shell.base_url),
        )];
        if instui_nav {
            crumbs.push(Crumb::link(
                title.clone(),
                format!("{}/courses/{course_id}/assignments/{}", shell.base_url, asg.id),
            ));
            crumbs.push(Crumb::text("Peer Reviews"));
        }

        let page = ctx.page(Page {
            title: Some(format!("{title} Peer Review")),
            js_bundles: vec!["assignments_peer_reviews_student"],
            css_bundles: vec!["assignments_2_student"],
            env,
            body_classes: vec!["full-width"],
            crumbs,
            active_tab: Some("assignments"),
            context_in_env: true,
            content: String::new(),
            ..Page::default()
        });
        return page::render(&req, &shell, page).await;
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
        return Err(Fallback("assignments#peer_reviews pr_alloc unauthorized"));
    }

    Err(Fallback("assignments#peer_reviews classic html"))
}

// ---------------------------------------------------------------------------
// 3. `assignments#show` (`GET /courses/:id/assignments/:id`)
// ---------------------------------------------------------------------------

async fn show_assignment_inner(
    req: Req,
    raw_course: String,
    raw_asg: String,
) -> Result<Response, Fallback> {
    if raw_asg.contains('.') {
        return Err(Fallback("assignments#show format suffix"));
    }
    let course_id = parse_id(&raw_course, "course_id")?;
    let asg_id = parse_id(&raw_asg, "assignment_id")?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, SHOW_RIGHTS).await?;

    let pool = req.ctx.app.db.default_pool();
    let Some(asg) = store::find_assignment_for_page(pool, course_id, asg_id).await? else {
        return Err(Fallback("assignments HTML 404 error page"));
    };
    if asg.workflow_state == "deleted" {
        return Err(Fallback("assignments#show deleted flash redirect"));
    }

    let can_read = assignment_perm(&req, &shell, course_id, asg.id, "read").await?;
    if !can_read {
        return Err(Fallback("assignments#show unauthorized HTML"));
    }

    // Redirect linked quiz / discussion_topic (avoiding classic HTML rendering!)
    if let Some(quiz_id) = asg.quiz_id {
        let loc = format!("{}/courses/{course_id}/quizzes/{quiz_id}", shell.base_url);
        return Ok(crate::redirect::found(&loc));
    }
    if let Some(topic_id) = asg.discussion_topic_id {
        let loc = format!(
            "{}/courses/{course_id}/discussion_topics/{topic_id}",
            shell.base_url
        );
        return Ok(crate::redirect::found(&loc));
    }

    let fenv = flag_env(&req, &shell);
    let course_target = Target::load(&fenv, ContextRef::Course(course_id))
        .await?
        .ok_or(Fallback("assignments#show course flag target"))?;
    let a2_teacher = fenv
        .feature_enabled(&course_target, "assignments_2_teacher")
        .await?;
    let a2_enh_teacher = fenv
        .feature_enabled(&course_target, "assignment_enhancements_teacher_view")
        .await?;
    let a2_student = fenv
        .feature_enabled(&course_target, "assignments_2_student")
        .await?;

    // If neither A2 teacher nor A2 student shell applies (or query overrides it), hand classic ERB to Rails.
    let _ = (a2_teacher, a2_enh_teacher, a2_student, ctx);
    Err(Fallback("assignments#show html view"))
}

// ---------------------------------------------------------------------------
// 4. `assignments#new` & `assignments#edit`
// ---------------------------------------------------------------------------

async fn new_assignment_inner(req: Req, raw_course: String) -> Result<Response, Fallback> {
    if raw_course.contains('.') {
        return Err(Fallback("assignments#new format suffix"));
    }
    let course_id = parse_id(&raw_course, "course_id")?;
    let shell = Shell::load(&req).await?;
    let _ctx = CourseShell::load(&req, &shell, course_id, SHOW_RIGHTS).await?;

    if req.params.get("submission_types") == Some("discussion_topic") {
        let loc = format!(
            "{}/courses/{course_id}/discussion_topics/new",
            shell.base_url
        );
        return Ok(crate::redirect::found(&loc));
    }

    let pool = req.ctx.app.db.default_pool();
    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback("assignments#new course row"))?;
    let fenv = flag_env(&req, &shell);
    let root_target = Target::load(&fenv, ContextRef::Account(course_env.root_account_id))
        .await?
        .ok_or(Fallback("assignments#new root flag target"))?;
    let enh_edit = fenv
        .feature_enabled(&root_target, "assignment_edit_enhancements_teacher_view")
        .await?;
    if enh_edit && _ctx.can("manage_assignments_add") {
        let mut env = Map::new();
        env.insert("ASSIGNMENT_EDIT_ENHANCEMENTS_TEACHER_VIEW".into(), json!(true));
        env.insert("ASSIGNMENT_ID".into(), Value::Null);
        env.insert("COURSE_ID".into(), json!(course_id));
        let page = _ctx.page(Page {
            title: Some("Assignments".into()),
            css_bundles: vec!["assignment_enhancements_teacher_view"],
            env,
            active_tab: Some("assignments"),
            context_in_env: true,
            content: String::new(),
            ..Page::default()
        });
        return page::render(&req, &shell, page).await;
    }

    Err(Fallback("assignments#new classic edit form"))
}

async fn edit_assignment_inner(
    req: Req,
    raw_course: String,
    raw_asg: String,
) -> Result<Response, Fallback> {
    if raw_asg.contains('.') {
        return Err(Fallback("assignments#edit format suffix"));
    }
    let course_id = parse_id(&raw_course, "course_id")?;
    let asg_id = parse_id(&raw_asg, "assignment_id")?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, SHOW_RIGHTS).await?;

    let pool = req.ctx.app.db.default_pool();
    let Some(asg) = store::find_assignment_for_page(pool, course_id, asg_id).await? else {
        return Err(Fallback("assignments HTML 404 error page"));
    };
    if asg.workflow_state == "deleted" {
        return Err(Fallback("assignments HTML 404 error page"));
    }

    let can_update = assignment_perm(&req, &shell, course_id, asg.id, "update").await?;
    if !can_update {
        return Err(Fallback("assignments#edit unauthorized HTML"));
    }

    let course_env = penv::course_env(pool, course_id)
        .await?
        .ok_or(Fallback("assignments#edit course row"))?;
    let fenv = flag_env(&req, &shell);
    let root_target = Target::load(&fenv, ContextRef::Account(course_env.root_account_id))
        .await?
        .ok_or(Fallback("assignments#edit root flag target"))?;
    let enh_edit = fenv
        .feature_enabled(&root_target, "assignment_edit_enhancements_teacher_view")
        .await?;
    if enh_edit {
        let mut env = Map::new();
        env.insert("ASSIGNMENT_EDIT_ENHANCEMENTS_TEACHER_VIEW".into(), json!(true));
        env.insert("ASSIGNMENT_ID".into(), json!(raw_asg));
        env.insert("COURSE_ID".into(), json!(course_id));
        let page = ctx.page(Page {
            title: asg.title.clone(),
            css_bundles: vec!["assignment_enhancements_teacher_view"],
            env,
            active_tab: Some("assignments"),
            context_in_env: true,
            content: String::new(),
            ..Page::default()
        });
        return page::render(&req, &shell, page).await;
    }

    // Redirect linked quiz / discussion_topic edit pages
    if asg.submission_types.as_deref() == Some("online_quiz") {
        if let Some(quiz_id) = asg.quiz_id {
            let loc = format!("{}/courses/{course_id}/quizzes/{quiz_id}/edit", shell.base_url);
            return Ok(crate::redirect::found(&loc));
        }
    }
    if asg.submission_types.as_deref() == Some("discussion_topic") {
        if let Some(topic_id) = asg.discussion_topic_id {
            let loc = format!(
                "{}/courses/{course_id}/discussion_topics/{topic_id}/edit",
                shell.base_url
            );
            return Ok(crate::redirect::found(&loc));
        }
    }

    let _ = emoji_deny_list;
    Err(Fallback("assignments#edit classic edit form"))
}

// ---------------------------------------------------------------------------
// 5. `assignments#syllabus` & `assignments#rubric`
// ---------------------------------------------------------------------------

async fn syllabus_inner(req: Req, raw_course: String) -> Result<Response, Fallback> {
    if raw_course.contains('.') {
        return Err(Fallback("assignments#syllabus format suffix"));
    }
    let course_id = parse_id(&raw_course, "course_id")?;
    let shell = Shell::load(&req).await?;
    let ctx = CourseShell::load(&req, &shell, course_id, SHOW_RIGHTS).await?;
    if !ctx.can("read") && !ctx.can("read_syllabus") {
        return Err(Fallback("assignments#syllabus unauthorized HTML"));
    }
    Err(Fallback("assignments#syllabus html view"))
}

async fn rubric_inner(
    req: Req,
    raw_course: String,
    raw_asg: String,
) -> Result<Response, Fallback> {
    if raw_asg.contains('.') {
        return Err(Fallback("assignments#rubric format suffix"));
    }
    let course_id = parse_id(&raw_course, "course_id")?;
    let asg_id = parse_id(&raw_asg, "assignment_id")?;
    let shell = Shell::load(&req).await?;
    let _ctx = CourseShell::load(&req, &shell, course_id, SHOW_RIGHTS).await?;
    let pool = req.ctx.app.db.default_pool();
    if store::find_active_assignment_id(pool, course_id, asg_id)
        .await?
        .is_none()
    {
        return Err(Fallback("assignments HTML 404 error page"));
    }
    let can_read = assignment_perm(&req, &shell, course_id, asg_id, "read").await?;
    if !can_read {
        return Err(Fallback("assignments#rubric unauthorized HTML"));
    }
    Err(Fallback("assignments#rubric html partial"))
}
