//! Unregistered `assignments` and `assignments_api` routes (Wave 16 `assignments-tail2`):
//! - `GET  /api/v1/users/{user_id}/courses/{course_id}/assignments` (`assignments_api#user_index`)
//! - `GET  /api/v1/courses/{course_id}/assignments/{assignment_id}/users/{user_id}/group_members` (`assignments_api#student_group_members`)
//! - `POST /api/v1/courses/{course_id}/assignments/{assignment_id}/duplicate` (`assignments_api#duplicate`)
//! - `POST /api/v1/courses/{course_id}/assignments/{assignment_id}/retry_alignment_clone` (`assignments_api#retry_alignment_clone`)
//! - `PUT  /api/v1/courses/{course_id}/assignments/bulk_update` (`assignments_api#bulk_update`)
//! - `POST /api/v1/courses/{course_id}/assignments/{assignment_id}/accessibility/scan` (`assignments_api#accessibility_scan`)
//! - `POST /api/v1/courses/{course_id}/assignments/{assignment_id}/accessibility/queue_scan` (`assignments_api#accessibility_queue_scan`)
//! - `GET  /assignments` (`assignments#index`, no-context)
//! - `GET  /assignments/{id}` (`assignments#show`, no-context)
//! - `GET  /courses/{course_id}/assignments/{assignment_id}/rubric_data` (`assignments#rubric_data`)
//! - `POST /courses/{course_id}/assignments/{assignment_id}/peer_reviews/users/{reviewer_id}` (`assignments#assign_peer_review`)
//! - `GET  /courses/{course_id}/assignments/{assignment_id}/tool_launch` (`assignments#tool_launch`)
//! - `POST /courses/{course_id}/assignments/publish/quiz` (`assignments#publish_quizzes`)
//! - `POST /courses/{course_id}/assignments/unpublish/quiz` (`assignments#unpublish_quizzes`)

pub use canvas_web_core::routes::assignments::unregistered::*;
use std::collections::HashSet;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::Value as Y;
use canvas_db::assignment_versions as av;
use canvas_db::assignments_store as store;
use canvas_db::discussions_store as ddb;
use canvas_db::feature_flags::ContextRef;
use canvas_flags::{Lookup, Target};
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::assignment::{AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentView};
use chrono::{Duration, NaiveDateTime, TimeZone, Utc};
use serde_json::{Map, Value, json};

use super::super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, ruby_array, unauthorized, view,
};
use super::{CwPerm, encryption_key, jwt_encryption_key, parse_id, strip_json};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Param};

const MAX_A11Y_HTML_SIZE: usize = 125 * 1024;

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

pub async fn user_index(
    State(app): State<AppState>,
    Path((raw_user, raw_course)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| user_index_action(call, raw_user, raw_course, lang)).await
}

pub async fn student_group_members(
    State(app): State<AppState>,
    Path((raw_course, raw_asg, raw_user)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        student_group_members_action(call, raw_course, raw_asg, raw_user, lang)
    })
    .await
}

pub async fn duplicate(
    State(app): State<AppState>,
    Path((raw_course, raw_asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| duplicate_action(call, raw_course, raw_asg, lang)).await
}

pub async fn retry_alignment_clone(
    State(app): State<AppState>,
    Path((raw_course, raw_asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        retry_alignment_clone_action(call, raw_course, raw_asg, lang)
    })
    .await
}

pub async fn bulk_update(
    State(app): State<AppState>,
    Path(raw_course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| bulk_update_action(call, raw_course, lang)).await
}

pub async fn accessibility_scan(
    State(app): State<AppState>,
    Path((raw_course, raw_asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        accessibility_scan_action(call, raw_course, raw_asg, false, lang)
    })
    .await
}

pub async fn accessibility_queue_scan(
    State(app): State<AppState>,
    Path((raw_course, raw_asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve_json(app, req, move |call| {
        accessibility_scan_action(call, raw_course, raw_asg, true, lang)
    })
    .await
}

pub async fn no_context_index(State(app): State<AppState>, req: Request) -> Response {
    let xhr = req.headers().get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest"));
    crate::page::serve(app, req, move |req| async move {
        if req.ctx.login.is_none() {
            return login_redirect_store_location(&req);
        }
        // @context == @current_user
        let shell = crate::page::Shell::load_k5(&req).await?;
        let res = crate::redirect::found(&shell.dashboard_url()?);
        Ok(crate::routes::auth::login_redirect::cache_buster(xhr, res))
    }).await
}

pub async fn no_context_show(
    State(app): State<AppState>,
    Path(raw_id): Path<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let facts = crate::rescue::RequestFacts::new(&parts);
    let headers = parts.headers.clone();
    let req = Request::from_parts(parts, body);
    let wants_html = request_wants_html(&req);
    crate::page::serve(app, req, move |preq| async move {
        let (id, suffix) = api::format::split(&raw_id)?;
        let Some(login) = &preq.ctx.login else {
            return login_redirect_store_location(&preq);
        };
        // The suffix decides the format before Accept.
        let fmt = match suffix {
            api::format::Format::Other(ext) => Some(api::format::mime_symbol(ext)),
            api::format::Format::Html => None,
            _ if !wants_html => Some(accept_mime_symbol(&headers)),
            _ => None,
        };
        if let Some(fmt) = fmt {
            let xhr = headers.get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest"));
            return Ok(unsupported_format(fmt, xhr));
        }
        let act = crate::rescue::Action {
            controller: "assignments",
            action: "show",
            path_params: &[("id", id)],
            format_json: false,
            context: Some(("User", login.user.id)),
        };
        let raised = crate::rescue::Raised {
            class: "NoMethodError",
            message: "undefined method 'assignments' for an instance of User",
        };
        let shell = crate::page::Shell::load_k5(&preq).await?;
        crate::rescue::server_error(&preq, &shell, &facts, &act, &raised, crate::page::Page::default()).await
    }).await
}

pub async fn rubric_data(
    State(app): State<AppState>,
    Path((raw_course, raw_asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let xhr = req
        .headers()
        .get("x-requested-with")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest"));
    let mut res = api::serve_json(app, req, move |call| {
        rubric_data_action(call, raw_course, raw_asg, lang)
    })
    .await;
    if res.status().is_success() && !xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut()
            .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    res
}

pub async fn assign_peer_review(
    State(app): State<AppState>,
    Path((raw_course, raw_asg, raw_reviewer)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let wants_json = super::web_actions::wants_json_request(&req);
    let xhr = crate::page::error_pages::is_xhr(req.headers());
    let result = api::serve_json(app, req, move |call| {
        assign_peer_review_action(call, raw_course, raw_asg, raw_reviewer, wants_json, lang)
    })
    .await;
    crate::routes::auth::login_redirect::cache_buster_after_action(xhr, result)
}

pub async fn tool_launch(
    State(app): State<AppState>,
    Path((raw_course, raw_asg)): Path<(String, String)>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    crate::routes::auth::login_redirect::serve_user(app, req, move |preq| {
        tool_launch_action(preq, raw_course, raw_asg, headers)
    })
    .await
}

pub async fn publish_quizzes(
    State(app): State<AppState>,
    Path(raw_course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let wants_json = super::web_actions::wants_json_request(&req);
    api::serve_json(app, req, move |call| {
        publish_or_unpublish_quizzes_action(call, raw_course, true, wants_json, headers, lang)
    })
    .await
}

pub async fn unpublish_quizzes(
    State(app): State<AppState>,
    Path(raw_course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    let headers = req.headers().clone();
    let wants_json = super::web_actions::wants_json_request(&req);
    api::serve_json(app, req, move |call| {
        publish_or_unpublish_quizzes_action(call, raw_course, false, wants_json, headers, lang)
    })
    .await
}

// ---------------------------------------------------------------------------
// 1. `assignments_api#user_index`
// ---------------------------------------------------------------------------

async fn user_index_action(
    call: Call,
    raw_user: String,
    raw_course: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let target_id = if raw_user == "self" {
        me
    } else {
        let uid = parse_id(&raw_user, "user_id")?;
        if canvas_db::users::profile(pool, uid).await?.is_none() {
            return Ok(call.error(ApiError::NotFound));
        }
        uid
    };

    // `require_user_visibility`:
    // 1. `@context.grants_right?(@current_user, :view_all_grades) && @context.students_visible_to(@current_user).include?(@user)`
    // 2. `authorized_action(@user, @current_user, %i[read_as_parent read])`
    let gscope = GroupScope {
        users: if target_id == me { vec![UserId(me)] } else { vec![UserId(me), UserId(target_id)] },
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &gscope, &CourseworkScope::default()).await?;
    let (can_view_all_grades, can_read_user) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let vag = p.grants(c, Some(UserId(me)), "view_all_grades");
            let u = &p.facts.users[&UserId(target_id)];
            let ru = p.grants(u, Some(UserId(me)), "read_as_parent")
                || p.grants(u, Some(UserId(me)), "read");
            (vag, ru)
        })
        .await?;
    let mut visible = can_read_user;
    if !visible && can_view_all_grades {
        let allowed = if store::user_has_limited_section_visibility(pool, course.id, me).await? {
            store::user_shares_active_section_with(pool, course.id, me, target_id).await?
                && store::find_active_course_student(pool, course.id, target_id).await?.is_some()
        } else {
            store::find_active_course_student(pool, course.id, target_id).await?.is_some()
        };
        if allowed {
            visible = true;
        }
    }
    if !visible {
        return Ok(unauthorized(&call));
    }

    super::assignments_action_for_user(call, raw_course, None, Some(target_id), lang).await
}

// ---------------------------------------------------------------------------
// 2. `assignments_api#student_group_members`
// ---------------------------------------------------------------------------

async fn student_group_members_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    raw_user: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let asg_id = parse_id(&raw_asg, "assignment_id")?;
    let user_id = parse_id(strip_json(&raw_user), "user_id")?;
    let pool = call.ctx.app.db.default_pool();
    let Some(meta) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let can_read = perm
        .ask(|p| {
            let a = p.facts.coursework.assignments.get(&asg_id);
            a.is_some_and(|a| p.grants(a, me.map(UserId), "read"))
        })
        .await?;
    if !can_read {
        return Ok(unauthorized(&call));
    }

    let Some(student) = store::find_course_student_basic(pool, course.id, user_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let members = if let Some(gc_id) = meta.group_category_id {
        store::assignment_group_members_basic(pool, course.id, gc_id, student.id)
            .await?
            .unwrap_or_else(|| vec![student])
    } else {
        vec![student]
    };
    let out: Vec<Value> = members
        .into_iter()
        .map(|u| json!({ "id": u.id.to_string(), "name": u.name }))
        .collect();
    Ok(call.json(Value::Array(out)))
}

// ---------------------------------------------------------------------------
// 3. `assignments_api#duplicate`
// ---------------------------------------------------------------------------

/// `target_course_for_duplicate` and `target_assignment_for_duplicate`.
/// An omitted target assignment means the original, even on a course copy.
async fn duplicate_target(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    source: Option<&store::AssignmentWriteMeta>,
) -> Result<(canvas_db::serializer_rows::Course, Option<store::AssignmentWriteMeta>), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let destination = match call.params.get("target_course_id").filter(|s| !s.trim().is_empty()) {
        None => course.clone(),
        Some(raw) => {
            let id = api::find::find_id(raw)?.unwrap_or_default();
            canvas_db::serializer_rows::courses(pool, &[id])
                .await?
                .pop()
                .ok_or_else(|| {
                    Fallback::raised("NoMethodError", "undefined method 'active_assignments' for nil".into())
                })?
        }
    };
    let target = match call.params.get("target_assignment_id").filter(|s| !s.trim().is_empty()) {
        None => source.cloned(),
        Some(raw) => match api::find::find_id(raw)? {
            Some(id) => store::find_active_assignment_meta(pool, destination.id, id).await?,
            None => None,
        },
    };
    Ok((destination, target))
}

async fn duplicate_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let asg_id = api::find::find_id(strip_json(&raw_asg))?.unwrap_or_default();
    let pool = call.ctx.app.db.default_pool();
    let Some(old) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "error": "assignment does not exist" }),
        ));
    };
    if store::assignment_has_quiz(pool, asg_id).await? {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "error": "quiz duplication not implemented" }),
        ));
    }

    let (destination, target) = duplicate_target(&call, &course, Some(&old)).await?;
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (mut gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    gscope.accounts.push(AccountId(course.root_account_id));
    gscope.courses.push(CourseId(destination.id));
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let (can_create, can_add, use_quiz_json) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(destination.id)];
            let a = p.facts.coursework.assignments.get(&asg_id);
            let cc = a.is_some_and(|a| p.grants(a, me.map(UserId), "create"));
            let ca = p.grants(c, me.map(UserId), "manage_assignments_add");
            let nq = call.params.get("result_type") == Some("Quiz")
                && p.feature_enabled(AccountId(course.root_account_id), "newquizzes_on_quiz_page");
            (cc, ca, nq)
        })
        .await?;
    if !can_create || !can_add {
        return Ok(unauthorized(&call));
    }
    let target = target.ok_or_else(|| Fallback::raised("NoMethodError", "undefined method 'title' for nil".into()))?;
    // Verify serializer keys before any write so rendering cannot fall back.
    let _ = encryption_key(&call)?;
    let _ = jwt_encryption_key()?;

    if !canvas_db::modules_rows::assignment_can_duplicate(pool, asg_id).await? {
        return Err(Fallback::raised("RuntimeError", "This assignment can't be duplicated".into()));
    }
    let position = target.position.ok_or_else(|| Fallback::nil_method("+"))? + 1;
    let blueprint = target.migration_id.as_deref().filter(|m|
        m.starts_with("mastercourse_") && target.workflow_state == "failed_to_duplicate"
    );
    let is_horizon = super::api_crud::course_feature_enabled(&call, destination.id, "horizon_course").await?;
    let processors = store::assignment_has_active_asset_processors(pool, asg_id).await?
        && super::api_crud::context_feature_enabled(&call, ContextRef::Account(course.root_account_id), "lti_asset_processor").await?;
    let peer = store::find_peer_review_sub_full(pool, asg_id).await?.is_some()
        && super::api_crud::course_feature_enabled(&call, course.id, "peer_review_allocation_and_grading").await?;
    let quiz_tool = store::assignment_quiz_tool(pool, asg_id).await?;
    let topic = if let Some(id) = canvas_db::assignments_submittable::topic_for_assignment(pool, asg_id).await? {
        ddb::find_topic(pool, "Course", course.id, id, false).await?
    } else {
        None
    };
    let page = if let Some((id, _, _)) = store::find_wiki_page_for_assignment(pool, asg_id).await?
        && let Some(ctx) = canvas_db::pages_store::find_course(pool, course.id).await?
        && let Some(wiki_id) = ctx.wiki_id
        && let Some(wiki) = canvas_db::pages_store::find_wiki(pool, wiki_id).await?
        && let Some(page) = canvas_db::pages_store::find_page_by_id(pool, wiki_id, id, false).await?
    {
        Some((crate::routes::pages::PageContext::Course(ctx), wiki, page))
    } else {
        None
    };
    let has_students = store::course_has_student_enrollments(pool, destination.id).await?;
    let deprioritize = if has_students && call.ctx.app.test_mode {
        let gscope2 = GroupScope {
            courses: vec![CourseId(destination.id)],
            ..Default::default()
        };
        let mut perm2 = CwPerm::load(&call, &gscope2, &CourseworkScope::default()).await?;
        perm2
            .ask(|p| {
                p.feature_enabled(
                    p.site_admin(),
                    "deprioritize_section_overrides_for_nonactive_enrollments",
                )
            })
            .await?
    } else {
        false
    };

    // the copy's save runs `update_attachment_associations` for its
    // description, as `saving_user` (`duplicate(user: @current_user)`)
    let description = match av::load_attrs(pool, asg_id).await?.get("description") {
        Some(canvas_core::yaml::Value::Str(d)) => Some(d.clone()),
        _ => None,
    };
    let associations = super::api_crud::plan_description_associations(
        &call,
        description.as_deref(),
        None,
        destination.id,
        destination.root_account_id,
    )
    .await?;

    let copy_title = match target.title.filter(|_| target.id != old.id) {
        Some(title) => title,
        None => assignment_copy_title(pool, course.id, old.title.as_deref().unwrap_or("")).await?,
    };
    let target_pos = Some(position);
    let group_id = if destination.id == course.id {
        old.assignment_group_id
    } else {
        target.assignment_group_id
    };
    let mut restored_module = false;
    let new_id = if processors || peer {
        super::duplicate::copy_at(&call, &destination, asg_id, &copy_title, position, group_id, is_horizon, now).await?
    } else {
        let linked = topic.is_some() || quiz_tool.is_some() || page.is_some();
        let topic_copy = if let Some(topic) = &topic {
            let initial = if topic.pinned { Some(ddb::max_any_topic_position(pool, "Course", course.id).await? + 1) } else { None };
            Some(crate::routes::discussions::duplicate_topic_rows(
                pool, &crate::routes::discussions::ResolvedContext::Course(course.clone()), topic, me.expect("authenticated"),
                "unpublished", initial, None, topic.group_category_id.is_some(), Some(copy_title.clone()), now,
            ).await?)
        } else {
            None
        };
        // `insert_at` returns early when the clone's default position (after
        // the group's last assignment) is the target: `save!` is the only save.
        let single_save = !linked
            && blueprint.is_none()
            && match group_id {
                Some(gid) => store::next_assignment_position(pool, gid).await? == position,
                None => false,
            };
        if let Some(gid) = group_id {
            store::shift_group_positions_for_insert(pool, gid, position).await?;
        }
        let new_id = store::insert_duplicate_assignment_at(pool, asg_id, &copy_title, target_pos, destination.id, group_id, now).await?;
        if linked {
            store::set_assignment_lti_context_id_uuid(pool, new_id, now).await?;
        }
        if let Some((ctx, wiki, page)) = page {
            crate::routes::pages::api_handlers::duplicate_page_with_assignment(
                &call, &ctx, &wiki, &page, Some(copy_title.clone()), Some(new_id), now,
            ).await.map_err(Fallback::after_write)?;
        }
        if let Some(topic_id) = topic_copy {
            canvas_db::modules_rows::link_topic_assignment(pool, topic_id, new_id).await?;
            let message = topic.as_ref().and_then(|t| t.message.as_deref());
            canvas_db::graphql_w12_writes::sync_removed_topic_assignment(pool, new_id, &copy_title, message, now).await?;
        }
        if let Some((tool, ref version)) = quiz_tool {
            let context = store::duplicate_quiz_tag(pool, asg_id, new_id, now).await?;
            if version.as_deref() == Some("1.3") {
                super::api_crud::create_primary_link(pool, new_id, destination.root_account_id, tool, &context, None, now)
                    .await.map_err(Fallback::after_write)?;
            }
            if has_students {
                super::duplicate::sync_quiz_tag(&call, destination.id, destination.root_account_id, new_id, deprioritize, now)
                    .await.map_err(Fallback::after_write)?;
            }
        }
        canvas_db::outcomes_rubrics_writes::duplicate_assignment_rubric(pool, asg_id, new_id, now).await?;
        store::copy_assignment_integrations(pool, asg_id, new_id, false, now).await?;
        associations
            .apply(&crate::user_content::Req::from(&call), new_id)
            .await
            .map_err(|_| crate::api::Fallback::AFTER_WRITE)?;
        if is_horizon {
            canvas_db::modules_rows::copy_estimated_duration(
                pool,
                "assignment_id",
                asg_id,
                new_id,
                destination.root_account_id,
                now,
            )
            .await?;
        }
        if old.moderated_grading || old.anonymous_grading {
            // `updating_user` is set: `create_assignment_created_audit_event!`, then
            // `ensure_manual_posting_if_anonymous` / `_if_moderated`
            super::moderation::apply_audit_and_policy(pool, destination.id, new_id, me, None, now)
                .await
                .map_err(Fallback::after_write)?;
        } else {
            store::create_default_post_policy(pool, destination.id, new_id, destination.root_account_id, now).await?;
        }
        // insert_at saves the clone before the controller's second save
        // initializes lti_context_id. Each save gets its own version.
        if single_save {
            store::set_assignment_lti_context_id_uuid(pool, new_id, now).await?;
        }
        let mut attrs1 = av::load_attrs(pool, new_id)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        // The tool tag already needs the context UUID, but insert_at
        // saved the original attributes before the controller assigned it.
        if quiz_tool.is_some() {
            attrs1.set("lti_context_id", Y::Nil);
        }
        let first = if topic.is_some() { attrs1.version_yaml(&[]) } else { attrs1.new_record_version_yaml() };
        av::insert_version_now(pool, new_id, &first, now).await?;
        if !linked && !single_save {
            store::set_assignment_lti_context_id_uuid(pool, new_id, now).await?;
        }
        if (!linked && !single_save) || quiz_tool.is_some() || blueprint.is_some() {
            if let Some(migration) = blueprint {
                restored_module = canvas_db::assignments_submittable::retry_blueprint_copy(pool, target.id, new_id, migration, now).await?;
            }
            let attrs = av::load_attrs(pool, new_id).await.map_err(Fallback::after_write)?;
            av::insert_version_now(pool, new_id, &attrs.version_yaml(&[]), now).await?;
        }
        store::touch_assignment_group_of(pool, new_id, now).await?;
        if topic.is_none() && has_students && call.ctx.app.test_mode {
            // `update_cached_due_dates` on the new record
            super::slm::recompute(
                pool,
                &super::slm::SlmRun {
                    course_id: destination.id,
                    root_account_id: destination.root_account_id,
                    assignment_ids: &[new_id],
                    update_grades: true,
                    deprioritize_nonactive: deprioritize,
                    checkpoints: false,
                    executing_user: None,
                    late_policy: true,
                },
                now,
            )
            .await?;
        } else if topic.is_none() && has_students {
            super::enqueue_slm_recompute(
                pool,
                destination.id,
                vec![new_id],
                false,
                me,
                "rust:assignments_api#duplicate",
                now,
            )
            .await?;
        }
        if topic.is_none() && quiz_tool.is_none() {
            super::refresh_participation_counts(pool, destination.id, 1, now).await?;
        }
        new_id
    };
    if let Some(migration) = blueprint {
        if processors || peer {
            restored_module = canvas_db::assignments_submittable::retry_blueprint_copy(pool, target.id, new_id, migration, now).await?;
            let saved = av::load_attrs(pool, new_id).await.map_err(Fallback::after_write)?;
            av::insert_version_now(pool, new_id, &saved.version_yaml(&[]), now).await?;
        }
        let lead = ["context_id", "migration_id", "workflow_state", "final_grader_id", "grader_count",
            "grader_names_visible_to_final_grader", "grader_comments_visible_to_graders", "graders_anonymous_to_graders",
            "group_category_id", "turnitin_enabled", "vericite_enabled", "anonymous_grading", "moderated_grading",
            "lti_context_id", "title", "peer_review_count", "peer_reviews", "context_type", "points_possible"];
        let failed = av::load_attrs(pool, target.id).await.map_err(Fallback::after_write)?;
        av::insert_version_now(pool, target.id, &failed.version_yaml(&lead), now).await?;
        if restored_module {
            // restore_module_content_tags_to runs after both assignments save.
            canvas_db::modules_rows::mark_could_be_locked(pool, "assignments", &[new_id]).await?;
        }
    }

    let mut positions = Map::new();
    if let Some(gid) = target.assignment_group_id {
        for (aid, pos) in store::active_group_positions(pool, gid).await? {
            positions.insert(aid.to_string(), json!(pos));
        }
    }

    let mut result = render_single_assignment_or_quiz(&call, &destination, new_id, use_quiz_json, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    if let Some(obj) = result.as_object_mut() {
        if course.id != destination.id && !use_quiz_json && obj.contains_key("external_tool_tag_attributes") {
            obj.insert("url".into(), Value::String(canvas_serializers::assignment::assessment_launch_url(&call.origin, course.id, new_id)));
        }
        obj.insert("new_positions".into(), Value::Object(positions));
    }
    Ok(call.json(result))
}

// ---------------------------------------------------------------------------
// 4. `assignments_api#retry_alignment_clone`
// ---------------------------------------------------------------------------

async fn retry_alignment_clone_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let source_id = api::find::find_id(strip_json(&raw_asg))?.unwrap_or_default();
    let source = store::find_active_assignment_meta(pool, course.id, source_id).await?;
    let (destination, target) = duplicate_target(&call, &course, source.as_ref()).await?;
    let target =
        target.ok_or_else(|| Fallback::raised("NoMethodError", "undefined method 'workflow_state' for nil".into()))?;
    let asg_id = target.id;
    if target.workflow_state != "failed_to_clone_outcome_alignment" {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "error": "invalid status" }),
        ));
    }
    let now = call.ctx.clock.now_naive();
    let gscope = GroupScope {
        accounts: vec![AccountId(course.root_account_id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &gscope, &CourseworkScope::default()).await?;
    let use_quiz_json = perm
        .ask(|p| {
            call.params.get("result_type") == Some("Quiz")
                && p.feature_enabled(AccountId(course.root_account_id), "newquizzes_on_quiz_page")
        })
        .await?;

    store::set_assignment_outcome_alignment_cloning(pool, asg_id, now).await?;
    let attrs = av::load_attrs(pool, asg_id)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let mut tx = canvas_db::shards::begin_translated(pool, asg_id).await?;
    let lead = [
        "context_id",
        "workflow_state",
        "duplication_started_at",
        "final_grader_id",
        "grader_count",
        "grader_names_visible_to_final_grader",
        "grader_comments_visible_to_graders",
        "graders_anonymous_to_graders",
    ];
    av::insert_version(&mut tx, asg_id, &attrs.version_yaml(&lead), now)
        .await?;
    tx.commit().await?;
    store::touch_assignment_group_of(pool, asg_id, now).await?;

    // update_grades_if_details_changed runs after each workflow change commits.
    super::recompute_student_scores(call.ctx.app.test_mode, pool, target.context_id, super::RecomputeFrom::Controller, now)
        .await.map_err(Fallback::after_write)?;

    // Evaluating old_assignment.id raises inside the service rescue clause.
    let cloned = match source {
        Some(ref old) => crate::routes::outcomes_rubrics::outcomes_service::batch_clone(
            &call, destination.root_account_id, old.id, asg_id, destination.id, old.context_id,
        ).await.map_err(Fallback::after_write)?,
        None => false,
    };
    if !cloned {
        store::set_assignment_workflow_state(pool, asg_id, "failed_to_clone_outcome_alignment", now).await?;
        let attrs = av::load_attrs(pool, asg_id).await.map_err(Fallback::after_write)?;
        let mut tx = canvas_db::shards::begin_translated(pool, asg_id).await?;
        av::insert_version(&mut tx, asg_id, &attrs.version_yaml(&lead), now).await?;
        tx.commit().await?;
        super::recompute_student_scores(call.ctx.app.test_mode, pool, target.context_id, super::RecomputeFrom::Controller, now)
            .await.map_err(Fallback::after_write)?;
    }
    let mut result = render_single_assignment_or_quiz(&call, &destination, asg_id, use_quiz_json, now)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let mut positions = Map::new();
    positions.insert(asg_id.to_string(), json!(target.position));
    if let Some(obj) = result.as_object_mut() {
        obj.insert("new_positions".into(), Value::Object(positions));
    }
    Ok(call.json(result))
}

// ---------------------------------------------------------------------------
// 5. `assignments_api#bulk_update`
// ---------------------------------------------------------------------------

async fn bulk_update_action(call: Call, raw_course: String, lang: Option<String>) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let can_edit = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "manage_assignments_edit"))
        .await?;
    if !can_edit {
        return Ok(unauthorized(&call));
    }

    let Some(Param::List(items)) = call.params.value("_json") else {
        return Ok(call.enc.render(
            StatusCode::BAD_REQUEST,
            json!({ "message": "expected array" }),
        ));
    };

    let mut asg_ids = Vec::with_capacity(items.len());
    let mut ruby_data = Vec::with_capacity(items.len());
    for item in items {
        let Param::Hash(h) = item else {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "message": "missing assignment id" }),
            ));
        };
        let Some(id_param) = h.get("id") else {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "message": "missing assignment id" }),
            ));
        };
        let Some(id_str) = id_param.text() else {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "message": "missing assignment id" }),
            ));
        };
        let aid = parse_id(id_str, "assignment_id")?;
        asg_ids.push(aid);

        let mut entry_pairs = Vec::new();
        if let Some(rv) = param_to_ruby_value(id_param) {
            entry_pairs.push((canvas_jobs::ruby::RubyValue::Str("id".into()), rv));
        }
        if let Some(Param::List(dates)) = h.get("all_dates") {
            let mut ruby_dates = Vec::with_capacity(dates.len());
            for d in dates {
                let Param::Hash(dh) = d else {
                    continue;
                };
                let mut dpairs = Vec::new();
                for k in ["id", "base", "due_at", "unlock_at", "lock_at"] {
                    if let Some(rv) = dh.get(k).and_then(param_to_ruby_value) {
                        dpairs.push((canvas_jobs::ruby::RubyValue::Str(k.into()), rv));
                    }
                }
                ruby_dates.push(canvas_jobs::ruby::RubyValue::HashWithIndifferentAccess(dpairs));
            }
            entry_pairs.push((
                canvas_jobs::ruby::RubyValue::Str("all_dates".into()),
                canvas_jobs::ruby::RubyValue::Array(ruby_dates),
            ));
        }
        ruby_data.push(canvas_jobs::ruby::RubyValue::HashWithIndifferentAccess(entry_pairs));
    }

    let mut unique_ids = asg_ids.clone();
    unique_ids.sort();
    unique_ids.dedup();
    if unique_ids.len() != asg_ids.len() {
        return Ok(call.error(ApiError::NotFound));
    }
    let found = store::find_active_assignments_by_ids(pool, course.id, &unique_ids).await?;
    if found.len() != unique_ids.len() {
        return Ok(call.error(ApiError::NotFound));
    }

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: unique_ids.clone(),
        viewer: Some(me),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut aperm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let all_updatable = aperm
        .ask(|p| {
            unique_ids.iter().all(|aid| {
                p.facts
                    .coursework
                    .assignments
                    .get(aid)
                    .is_some_and(|a| p.grants(a, Some(UserId(me)), "update"))
            })
        })
        .await?;
    if !all_updatable {
        return Ok(unauthorized(&call));
    }

    let default_shard = canvas_db::default_shard_id(pool).await?;
    let gid = canvas_db::shards::global_id(default_shard, course.id);
    let mut conn = canvas_db::shards::begin_write(pool).await?;
    let progress = canvas_jobs::progress::create(
        &mut conn,
        "assignment_bulk_update",
        "Course",
        course.id,
        None,
        now,
    )
    .await
    .map_err(crate::api::Fallback::after_write)?;
    let mut opts = canvas_jobs::ruby::progress_job_options(
        canvas_jobs::ruby::shard_id_from_default(default_shard),
    );
    opts.strand = canvas_jobs::queue::Strand::One(format!("assignment_bulk_update:{gid}"));
    canvas_jobs::ruby::progress_process_job(
        &mut conn,
        &progress,
        canvas_jobs::ruby::Target::Object {
            class: "Assignment::BulkUpdate".into(),
            ivars: vec![
                (
                    canvas_jobs::ruby::RubyValue::Str("context".into()),
                    canvas_jobs::ruby::RubyValue::ActiveRecord {
                        class: "Course".into(),
                        id: course.id,
                    },
                ),
                (
                    canvas_jobs::ruby::RubyValue::Str("current_user".into()),
                    canvas_jobs::ruby::RubyValue::ActiveRecord {
                        class: "User".into(),
                        id: me,
                    },
                ),
            ],
        },
        "run",
        vec![canvas_jobs::ruby::RubyValue::Array(ruby_data)],
        vec![],
        opts,
        false,
        now,
    )
    .await
    .map_err(Fallback::after_write)?;

    conn.commit().await?;
    let t = |dt: NaiveDateTime| crate::api::json::time(dt.and_utc());
    Ok(call.json(json!({
        "id": progress.id,
        "context_id": progress.context_id,
        "context_type": progress.context_type,
        "user_id": progress.user_id,
        "tag": progress.tag,
        "completion": progress.completion,
        "workflow_state": progress.workflow_state,
        "created_at": t(progress.created_at),
        "updated_at": t(progress.updated_at),
        "message": progress.message,
        "url": format!("{}/api/v1/progress/{}", call.origin, progress.id),
    })))
}

fn param_to_ruby_value(p: &Param) -> Option<canvas_jobs::ruby::RubyValue> {
    use canvas_jobs::ruby::RubyValue;
    match p {
        Param::Null => Some(RubyValue::Nil),
        Param::Bool(b) => Some(RubyValue::Bool(*b)),
        Param::Str(s) => Some(RubyValue::Str(s.clone())),
        Param::Num(s) => {
            if let Ok(i) = s.parse::<i64>() {
                Some(RubyValue::Int(i))
            } else {
                Some(RubyValue::Str(s.clone()))
            }
        }
        _ => None,
    }
}

async fn accessibility_scan_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    queued: bool,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let pool = call.ctx.app.db.default_pool();
    let gscope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &gscope, &CourseworkScope::default()).await?;
    let can_manage = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |r: &str| p.grants(c, Some(UserId(me)), r);
            can("manage_course_content_add")
                || can("manage_course_content_edit")
                || can("manage_course_content_delete")
        })
        .await?;
    if !can_manage {
        return Ok(unauthorized(&call));
    }

    let env = &perm.env;
    let course_target = Target::existing(env, ContextRef::Course(course.id)).await?;
    let account_target = Target::existing(env, ContextRef::Account(course.account_id)).await?;
    let acct_a11y = env.feature_enabled(&account_target, "a11y_checker").await?;
    let enabled = (acct_a11y
        && env
            .lookup(&course_target, "a11y_checker_eap", Lookup::default())
            .await?
            .is_some()
        && env
            .feature_enabled(&course_target, "a11y_checker_eap")
            .await?)
        || env
            .feature_enabled(&account_target, "a11y_checker_ga1")
            .await?;
    if !enabled {
        return Ok(unauthorized(&call));
    }

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let Some(asg) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let now = call.ctx.clock.now_naive();
    if queued {
        let scan = queue_assignment_scan(
            pool, &asg, course.account_id, course.root_account_id, now, call.ctx.app.test_mode,
        ).await?;
        return Ok(call.json(
            a11y_assignment_scan_json(&scan, asg.id, &[])
                .map_err(crate::api::Fallback::after_write)?,
        ));
    }

    let default_shard = canvas_db::default_shard_id(pool).await?;
    let shard_opt = canvas_jobs::ruby::shard_id_from_default(default_shard);
    let to_gid = |id: i64| canvas_db::shards::global_id(default_shard, id);
    let published = asg.workflow_state == "published";
    let asg_updated_at = store::assignment_updated_at(pool, asg.id).await?;

    let site_admin_id = env
        .site_admin_id
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let site_admin_target = Target::load(env, ContextRef::Account(site_admin_id))
        .await?
        .ok_or(crate::api::Fallback::AFTER_WRITE)?;
    let ga2 = env
        .feature_enabled(&site_admin_target, "a11y_checker_ga2_features")
        .await?;
    let acct_stats = env
        .feature_enabled(&site_admin_target, "a11y_checker_account_statistics")
        .await?
        && (acct_a11y || ga2);

    let body_html = asg.description.as_deref().unwrap_or("");
    let checked = if body_html.len() <= MAX_A11Y_HTML_SIZE {
        Some(canvas_a11y::check_content(body_html))
    } else {
        None
    };

    let mut tx = canvas_db::shards::begin_translated(pool, asg.id).await.map_err(crate::api::Fallback::after_write)?;
    let scan = store::upsert_assignment_a11y_scan(
        &mut tx,
        course.id,
        course.root_account_id,
        asg.id,
        asg.title.as_deref(),
        published,
        asg_updated_at,
        "in_progress",
        now,
    )
    .await?;

    let checked = match checked.transpose() {
        Ok(c) => c,
        Err(u) => {
            tx.commit().await.map_err(crate::api::Fallback::after_write)?;
            return Err(crate::routes::accessibility::check_raised(u));
        }
    };
    let (final_scan, issues) = match checked {
        None => {
            let msg = "This content is too large to check. HTML body must not be greater than 125 KB.";
            let s = store::finish_assignment_a11y_scan(&mut tx, scan.id, "failed", 0, Some(msg), now).await?;
            (s, vec![])
        }
        Some(checked) => {
            ddb::delete_rescannable_a11y_issues(&mut tx, scan.id).await?;
            if ga2 && !checked.is_empty() {
                let limit: i64 = canvas_db::settings::get(pool, "a11y_checker_course_issue_limit")
                    .await?
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(2500);
                let active = ddb::count_active_course_a11y_issues(&mut tx, course.id).await?;
                if active + (checked.len() as i64) > limit {
                    let s = store::finish_assignment_a11y_scan(
                        &mut tx,
                        scan.id,
                        "failed",
                        0,
                        Some("issue_limit_reached"),
                        now,
                    )
                    .await?;
                    tx.commit().await?;
                    return Ok(call.json(
                        a11y_assignment_scan_json(&s, asg.id, &[])
                            .map_err(crate::api::Fallback::after_write)?,
                    ));
                }
            }
            if let Some(report) = crate::routes::accessibility::path_error(pool, course.id, scan.id, &checked, now).await? {
                let s = store::finish_assignment_a11y_scan(
                    &mut tx,
                    scan.id,
                    "failed",
                    0,
                    Some(&report),
                    now,
                )
                .await?;
                tx.commit().await?;
                return Ok(call.json(
                    a11y_assignment_scan_json(&s, asg.id, &[])
                        .map_err(crate::api::Fallback::after_write)?,
                ));
            }
            for iss in &checked {
                let meta = json!({ "element": iss.element, "form": iss.form }).to_string();
                store::insert_assignment_a11y_issue(
                    &mut tx,
                    scan.id,
                    course.id,
                    course.root_account_id,
                    asg.id,
                    iss.rule_id,
                    &iss.path,
                    &meta,
                    now,
                )
                .await?;
            }
            let s = store::finish_assignment_a11y_scan(
                &mut tx,
                scan.id,
                "completed",
                checked.len() as i32,
                None,
                now,
            )
            .await?;
            if acct_stats {
                if let Some(stat_id) = ddb::upsert_and_queue_a11y_course_statistic(
                    &mut tx,
                    course.id,
                    course.root_account_id,
                    now,
                )
                .await?
                {
                    let delay_secs: i64 = canvas_db::settings::get(
                        pool,
                        "accessibility_course_statistics_calculation_delay",
                    )
                    .await?
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(300);
                    let job = canvas_jobs::ruby::RubyJob::PerformableMethod(
                        canvas_jobs::ruby::PerformableMethod::on_class(
                            "Accessibility::CourseStatisticCalculatorService",
                            "perform_calculation",
                        )
                        .arg(canvas_jobs::ruby::RubyValue::Int(stat_id)),
                    );
                    let opts = canvas_jobs::ruby::RubyOptions {
                        strand: canvas_jobs::queue::Strand::N(
                            "accessibility_course_statistics".into(),
                            Some(to_gid(course.account_id).to_string()),
                        ),
                        singleton: Some(format!(
                            "accessibility_course_statistics_{}",
                            to_gid(course.id)
                        )),
                        run_at: Some(now + Duration::seconds(delay_secs)),
                        shard_id: shard_opt,
                        ..canvas_jobs::ruby::RubyOptions::default()
                    };
                    canvas_jobs::ruby::enqueue(&mut tx, &job, &opts, now)
                        .await
                        .map_err(Fallback::after_write)?;
                }
            }
            let active_issues = ddb::list_active_a11y_scan_issues(&mut tx, scan.id).await?;
            (s, active_issues)
        }
    };

    tx.commit().await?;
    Ok(call.json(
        a11y_assignment_scan_json(&final_scan, asg.id, &issues)
            .map_err(crate::api::Fallback::after_write)?,
    ))
}

fn a11y_assignment_scan_json(
    scan: &store::AssignmentA11yScanRow,
    assignment_id: i64,
    issues: &[ddb::A11yIssueRow],
) -> Result<Value, Fallback> {
    use super::a11y_rules;
    let completed = scan.workflow_state == "completed";
    let mut issue_vals = Vec::new();
    if completed {
        for iss in issues {
            // a `jsonb` column's text, which always parses
            let meta: Value = serde_json::from_str(&iss.metadata).unwrap_or(Value::Null);
            let rule = a11y_rules::RULES.iter().find(|r| r.id == iss.rule_type);
            let why = match rule.and_then(|r| r.why.as_ref()) {
                None => Value::Null,
                Some(a11y_rules::Text::One(s)) => json!(s),
                Some(a11y_rules::Text::Many(v)) => json!(v),
            };
            issue_vals.push(json!({
                "id": iss.id,
                "rule_id": iss.rule_type,
                "element": meta.get("element").cloned().unwrap_or(Value::Null),
                "display_name": rule.and_then(|r| r.display_name),
                "message": rule.and_then(|r| r.message),
                "why": why,
                "path": iss.node_path,
                "issue_url": rule.and_then(|r| r.link),
                "form": meta.get("form").cloned().unwrap_or(Value::Null),
            }));
        }
    }
    let mut h = Map::new();
    h.insert("id".into(), json!(scan.id));
    h.insert("resource_id".into(), json!(assignment_id));
    h.insert("resource_type".into(), json!("Assignment"));
    h.insert("resource_name".into(), json!(scan.resource_name));
    h.insert(
        "resource_workflow_state".into(),
        json!(scan.resource_workflow_state),
    );
    h.insert(
        "resource_updated_at".into(),
        json!(
            scan.resource_updated_at
                .map(|t| api::json::time(Utc.from_utc_datetime(&t)))
                .unwrap_or_default()
        ),
    );
    h.insert(
        "resource_url".into(),
        json!(format!("/courses/{}/assignments/{assignment_id}", scan.course_id)),
    );
    h.insert("resource_scan_path".into(), Value::Null);
    h.insert("workflow_state".into(), json!(scan.workflow_state));
    h.insert(
        "error_message".into(),
        json!(scan.error_message.as_deref().unwrap_or("")),
    );
    h.insert(
        "issue_count".into(),
        json!(if completed { scan.issue_count } else { 0 }),
    );
    h.insert("issues".into(), Value::Array(issue_vals));
    Ok(Value::Object(h))
}

// ---------------------------------------------------------------------------
// 8 & 9. `GET /assignments` & `GET /assignments/:id` (no-context)
// ---------------------------------------------------------------------------

/// Map a non-HTML `Accept` header's first media type to Rails' `Mime::Type#symbol`.
fn accept_mime_symbol(headers: &HeaderMap) -> &'static str {
    let Some(accept) = api::format::negotiated_accept(headers) else {
        return "";
    };
    let first = accept
        .split(',')
        .next()
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match first.as_str() {
        "application/json" | "text/x-json" | "application/jsonrequest" => "json",
        "application/xml" | "text/xml" | "application/x-xml" => "xml",
        "text/plain" => "text",
        "text/csv" => "csv",
        "application/atom+xml" => "atom",
        "application/rss+xml" => "rss",
        "text/javascript" | "application/javascript" | "application/x-javascript" => "js",
        "text/css" => "css",
        "text/calendar" => "ics",
        "text/yaml" | "application/x-yaml" | "application/yaml" => "yaml",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "image/png" => "png",
        "image/jpeg" => "jpeg",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        _ => "",
    }
}

/// `assignments#show`'s `render body: "endpoint does not support #{request.format.symbol}", status: :bad_request`.
/// `cache_buster` set `no-store` before it, except on an XHR.
pub(super) fn unsupported_format(symbol: &str, xhr: bool) -> Response {
    let mut res = (StatusCode::BAD_REQUEST, format!("endpoint does not support {symbol}")).into_response();
    res.headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    if !xhr {
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        res.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    }
    res
}

fn request_wants_html(req: &Request) -> bool {
    if req.uri().path().ends_with(".json") {
        return false;
    }
    let accept = req
        .headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if accept.is_empty() || accept.contains("text/html") || accept.contains("*/*") {
        return true;
    }
    false
}

fn login_redirect_store_location(req: &crate::page::Req) -> Outcome {
    use super::super::auth::session_cookie::{SessionHash, clean_return_to, fresh_csrf_cookie};
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_ctx(&req.ctx);
    let origin = req.base_url();
    // require_context stores the location and keeps the incoming flash
    // without adding require_user's warning or forwarding login options.
    if let Some(clean) = clean_return_to(&req.fullpath, &origin) {
        sess.set_str("return_to", &clean);
    } else {
        sess.delete("return_to");
    }
    sess.flash_keep();
    let mut res = crate::redirect::found(&format!("{origin}/login"));
    let (_, csrf_cookie) = fresh_csrf_cookie();
    let h = res.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.append(header::SET_COOKIE, csrf_cookie);
    h.append(header::SET_COOKIE, sess.to_set_cookie(key, now));
    res.extensions_mut().insert(crate::page::FlashSwept);
    Ok(res)
}

// ---------------------------------------------------------------------------
// 10. `assignments#rubric_data`
// ---------------------------------------------------------------------------

async fn rubric_data_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let pool = call.ctx.app.db.default_pool();
    if store::find_assignment_for_page(pool, course.id, asg_id).await?.is_none() {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course.id, Some("assignments"))));
    }

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let (can_update, can_manage_rubrics, can_manage_edit) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let a = p.facts.coursework.assignments.get(&asg_id);
            (
                a.is_some_and(|a| p.grants(a, me.map(UserId), "update")),
                p.grants(c, me.map(UserId), "manage_rubrics"),
                p.grants(c, me.map(UserId), "manage_assignments_edit"),
            )
        })
        .await?;
    if !can_update {
        return Ok(unauthorized(&call));
    }

    let (assigned_rubric, rubric_association) = match canvas_db::speedgrader_rows::active_rubric_association_for_assignment(pool, asg_id).await? {
        Some(assoc) => match canvas_db::speedgrader_rows::find_rubric(pool, assoc.rubric_id).await? {
            Some(rubric) if rubric.workflow_state != "deleted" => {
                let can_update_rubric = super::rubric_views::can_update_rubric(
                    &call.ctx,
                    &rubric,
                    me.expect("require_user"),
                    course.id,
                    can_manage_edit || can_manage_rubrics,
                )
                .await?;
                let unassessed = store::rubric_is_unassessed(pool, rubric.id).await?;
                let assoc_count = store::rubric_active_association_count(pool, rubric.id).await?;
                let data_json = super::rubric_views::decode_rubric_data_pub(rubric.data.as_deref())?;

                let mut rm = Map::new();
                rm.insert("id".into(), json!(rubric.id));
                rm.insert("title".into(), rubric.title.as_deref().map_or(Value::Null, |s| json!(s)));
                rm.insert("context_id".into(), rubric.context_id.map_or(Value::Null, |v| json!(v)));
                rm.insert("context_type".into(), rubric.context_type.as_deref().map_or(Value::Null, |s| json!(s)));
                rm.insert("points_possible".into(), rubric.points_possible.map(|f| json!(f)).unwrap_or(Value::Null));
                rm.insert("reusable".into(), rubric.reusable.map_or(Value::Null, |b| json!(b)));
                rm.insert("public".into(), rubric.public.map_or(Value::Null, |b| json!(b)));
                rm.insert("read_only".into(), rubric.read_only.map_or(Value::Null, |b| json!(b)));
                rm.insert("free_form_criterion_comments".into(), rubric.free_form_criterion_comments.map_or(Value::Null, |b| json!(b)));
                rm.insert("hide_score_total".into(), rubric.hide_score_total.map_or(Value::Null, |b| json!(b)));
                rm.insert("data".into(), data_json.clone());
                rm.insert("rating_order".into(), rubric.rating_order.as_deref().map_or(Value::Null, |s| json!(s)));
                rm.insert("button_display".into(), rubric.button_display.as_deref().map_or(Value::Null, |s| json!(s)));
                rm.insert("criteria".into(), data_json);
                rm.insert("unassessed".into(), json!(unassessed));
                rm.insert("can_update".into(), json!(can_update_rubric));
                rm.insert("association_count".into(), json!(assoc_count));

                let mut am = Map::new();
                am.insert("id".into(), json!(assoc.id));
                am.insert("rubric_id".into(), json!(assoc.rubric_id));
                am.insert("association_type".into(), json!(assoc.association_type));
                am.insert("association_id".into(), json!(assoc.association_id));
                am.insert("use_for_grading".into(), assoc.use_for_grading.map_or(Value::Null, |b| json!(b)));
                am.insert("summary_data".into(), assoc.summary_data.as_deref().map_or(Value::Null, |s| json!(s)));
                am.insert("purpose".into(), assoc.purpose.as_deref().map_or(Value::Null, |s| json!(s)));
                am.insert("hide_score_total".into(), assoc.hide_score_total.map_or(Value::Null, |b| json!(b)));
                am.insert("hide_points".into(), assoc.hide_points.map_or(Value::Null, |b| json!(b)));
                am.insert("hide_outcome_results".into(), assoc.hide_outcome_results.map_or(Value::Null, |b| json!(b)));
                am.insert("can_update".into(), json!(can_manage_rubrics));
                am.insert("can_delete".into(), json!(can_manage_rubrics));

                (Value::Object(rm), Value::Object(am))
            }
            _ => (Value::Null, Value::Null),
        },
        None => (Value::Null, Value::Null),
    };

    Ok(call.json(json!({
        "assigned_rubric": assigned_rubric,
        "rubric_association": rubric_association,
    })))
}

// ---------------------------------------------------------------------------
// 11. `assignments#assign_peer_review`
// ---------------------------------------------------------------------------

async fn assign_peer_review_action(
    call: Call,
    raw_course: String,
    raw_asg: String,
    raw_reviewer: String,
    wants_json: bool,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    if call.ctx.login.is_none() {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let asg_id = parse_id(&raw_asg, "assignment_id")?;
    let reviewer_id = parse_id(strip_json(&raw_reviewer), "reviewer_id")?;
    let Some(raw_reviewee) = call.params.get("reviewee_id").filter(|s| !s.is_empty()) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let reviewee_id = parse_id(raw_reviewee, "reviewee_id")?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().unwrap().user.id;
    let now = call.ctx.clock.now_naive();

    let Some(a) = store::find_active_assignment_meta(pool, course.id, asg_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: Some(me),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(me), call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(&call, &gscope, &cw_scope).await?;
    let (can_grade, admin) = perm
        .ask(|p| {
            let grade = p.facts.coursework.assignments.get(&asg_id)
                .is_some_and(|af| p.grants(af, Some(UserId(me)), "grade"));
            (grade, p.grants(p.account(AccountId(course.account_id)), Some(UserId(me)), "read_as_admin"))
        }).await?;
    let enrollments = canvas_db::submissions_rows::course_enrollments(pool, course.id).await?;
    use crate::routes::submissions::{visible_student_enrollments, StudentScopeKind};
    let visible = visible_student_enrollments(&enrollments, me, admin, None, StudentScopeKind::Current);
    let missing = || Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course.id, Some("assignments")));
    if !admin && !enrollments.iter().any(|e| e.user_id == me && !matches!(e.workflow_state.as_str(), "rejected" | "inactive")) {
        return Err(missing());
    }
    if [reviewer_id, reviewee_id].iter().any(|id| !visible.iter().any(|e| e.user_id == *id)) {
        return Err(missing());
    }
    let reviewee = store::find_active_course_student(pool, course.id, reviewee_id).await?.ok_or_else(missing)?;
    if !can_grade {
        if !wants_json {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course.id, Some("assignments"))));
        }
        return Ok(unauthorized(&call));
    }

    let review = super::peer_assign::Review::prepare(&call, &a, reviewer_id).await?;
    let reviewer_sub = super::peer_assign::submission(&call, &course, asg_id, reviewer_id, now).await?;
    let reviewee_sub = super::peer_assign::submission(&call, &course, asg_id, reviewee_id, now).await.map_err(Fallback::after_write)?;
    let request_id = review.save(&call, reviewer_sub, reviewee_sub, reviewee_id, now)
        .await.map_err(Fallback::after_write)?;

    if wants_json {
        let raw = store::assessment_request_row_json(pool, request_id)
            .await?
            .ok_or(crate::api::Fallback::AFTER_WRITE)?;
        let mut row = super::web_actions::ar_row_as_json(&raw).map_err(Fallback::after_write)?;
        row.remove("uuid");
        row.insert("asset_user_name".into(), json!(reviewee.name));
        return Ok(call.enc.render(StatusCode::OK, json!({ "assessment_request": row })));
    }
    let loc = format!("{}/courses/{}/assignments/{}/peer_reviews", call.origin, course.id, asg_id);
    Ok(crate::redirect::found(&loc))
}

// ---------------------------------------------------------------------------
// 12. `assignments#tool_launch`
// ---------------------------------------------------------------------------

async fn tool_launch_action(
    preq: crate::page::Req,
    raw_course: String,
    raw_asg: String,
    headers: HeaderMap,
) -> Result<Response, Fallback> {
    let course_id = parse_id(&raw_course, "course_id")?;
    let asg_id = parse_id(strip_json(&raw_asg), "assignment_id")?;
    let pool = preq.ctx.app.db.default_pool();
    let Some(asg) = store::find_assignment_for_page(pool, course_id, asg_id).await? else {
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new(
            "Course",
            course_id,
            Some("assignments"),
        )));
    };
    let has_tool_tag = asg.submission_types.as_deref() == Some("external_tool")
        && canvas_db::lti_rows::find_assignment_external_tool_tag(pool, asg_id)
            .await?
            .is_some();
    if !has_tool_tag {
        let loc = format!("{}/courses/{course_id}/assignments", preq.base_url());
        return redirect_with_flash_page(
            &preq,
            &headers,
            &loc,
            "error",
            "The assignment you requested is not associated with an LTI tool.",
        );
    }
    super::pages::show_assignment_borderless(preq, raw_course, raw_asg, headers).await
}

fn redirect_with_flash_page(
    req: &crate::page::Req,
    headers: &HeaderMap,
    loc: &str,
    flash_key: &str,
    msg: &str,
) -> Result<Response, Fallback> {
    use super::super::auth::session_cookie::SessionHash;
    let key = &req.ctx.app.cookie_key;
    let now = req.ctx.clock.now().timestamp();
    let mut sess = SessionHash::from_headers(key, headers, now);
    sess.flash_keep_set(flash_key, msg);
    let cookie = sess.to_set_cookie(key, now);
    let mut res = crate::redirect::found(loc);
    res.headers_mut().append(header::SET_COOKIE, cookie);
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res.extensions_mut().insert(crate::page::FlashSwept);
    Ok(res)
}

// ---------------------------------------------------------------------------
// 13 & 14. `assignments#publish_quizzes` & `#unpublish_quizzes`
// ---------------------------------------------------------------------------

async fn publish_or_unpublish_quizzes_action(
    call: Call,
    raw_course: String,
    publish: bool,
    wants_json: bool,
    headers: HeaderMap,
    lang: Option<String>,
) -> Outcome {
    english(&call, lang.as_deref()).await?;
    // `require_user` runs before `require_context`; its HTML login
    // redirect (warning flash, stored location) is Rails'
    if call.ctx.login.is_none() && !wants_json {
        return Err(Fallback::LOGIN_REQUIRED);
    }
    if let Some(res) = crate::routes::courses::require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw_course).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let me = call.ctx.login.as_ref().unwrap().user.id;
    let now = call.ctx.clock.now_naive();
    let pool = call.ctx.app.db.default_pool();

    let scope = GroupScope {
        users: vec![UserId(me)],
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let can_edit = perm
        .ask(|p| p.grants(&p.facts.courses[&CourseId(course.id)], Some(UserId(me)), "manage_assignments_edit"))
        .await?;
    if !can_edit {
        if !wants_json {
            return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course.id, Some("assignments"))));
        }
        return Ok(unauthorized(&call));
    }

    let raw_ids = ruby_array(&call.params, "quizzes").unwrap_or_default();
    let mut ids = Vec::with_capacity(raw_ids.len());
    for raw in &raw_ids {
        if !raw.is_empty() {
            ids.push(parse_id(raw, "quiz assignment id")?);
        }
    }
    ids.sort();
    ids.dedup();

    let mut matched = store::find_active_assignments_by_ids(pool, course.id, &ids).await?;
    if !publish {
        matched.retain(|a| a.workflow_state == "published");
    }

    // Rails calls publish! separately on each record. A bad transition
    // stops the loop without rolling back earlier assignments.
    let (zone, _) = super::assignment_zone(&call).await?;
    let mut plans = Vec::new();
    let mut transition_error = None;
    for a in &matched {
        if publish && a.workflow_state != "unpublished" {
            transition_error = Some(Fallback::raised(
                "Workflow::NoTransitionAllowed",
                format!("There is no event publish defined for the {} state", a.workflow_state),
            ));
            break;
        }
        // The workflow event persists the transition even when the
        // validation in Assignment#unpublish rejects the ordinary save.
        let linked = super::submittable::Linked::find(pool, a.id, a.submission_types.as_deref().unwrap_or("")).await?;
        let plan = match &linked {
            Some(item) => Some(super::submittable::plan(
                &call, item, &super::submittable::Saved {
                    course_id: course.id,
                    title: a.title.as_deref().unwrap_or(""),
                    description: a.description.as_deref(),
                    due_at: a.due_at,
                    unlock_at: a.unlock_at,
                    lock_at: a.lock_at,
                    points_possible: a.points_possible,
                    assignment_group_id: a.assignment_group_id,
                    published: publish,
                    dates_changed: false,
                }, now, &zone,
            ).await?),
            None => None,
        };
        let mut checkpoint_topic = None;
        let note = if publish && a.has_sub_assignments {
            if let Some(super::submittable::Linked::Topic(t)) = linked {
                super::checkpoints::check_checkpoints_supported(pool, course.id).await?;
                checkpoint_topic = Some(t.id);
            }
            false
        } else {
            publish && course.workflow_state == "available"
                && super::api_crud::preflight_note(pool, &course, crate::notifications::AssignmentNote::Created, now).await?
        };
        plans.push((a, plan, note, checkpoint_topic));
    }

    let has_students = if matched.is_empty() {
        false
    } else {
        store::course_has_student_enrollments(pool, course.id).await?
    };
    let deprioritize = if has_students && call.ctx.app.test_mode {
        let gscope2 = GroupScope {
            courses: vec![CourseId(course.id)],
            ..Default::default()
        };
        let mut perm2 = CwPerm::load(&call, &gscope2, &CourseworkScope::default()).await?;
        perm2
            .ask(|p| {
                p.feature_enabled(
                    p.site_admin(),
                    "deprioritize_section_overrides_for_nonactive_enrollments",
                )
            })
            .await?
    } else {
        false
    };

    let count = matched.len();
    let msg = match (publish, count) {
        (true, 1) => "1 quiz successfully published!".to_string(),
        (true, n) => format!("{n} quizzes successfully published!"),
        (false, 1) => "1 quiz successfully unpublished!".to_string(),
        (false, n) => format!("{n} quizzes successfully unpublished!"),
    };

    // Prepare HTML flash redirect cookie BEFORE any DB write so we never fall back after writing.
    let html_cookie = if !wants_json {
        use super::super::auth::session_cookie::SessionHash;
        let key = &call.ctx.app.cookie_key;
        let ts = call.ctx.clock.now().timestamp();
        let mut sess = SessionHash::from_headers(key, &headers, ts);
        sess.flash_keep_set("notice", &msg);
        Some(sess.to_set_cookie(key, ts))
    } else {
        None
    };

    let target_state = if publish { "published" } else { "unpublished" };
    for (a, plan, note, checkpoint_topic) in plans {
        store::set_assignment_workflow_state(pool, a.id, target_state, now).await?;
        let attrs = av::load_attrs(pool, a.id)
            .await
            .map_err(crate::api::Fallback::after_write)?;
        let mut tx = canvas_db::shards::begin_translated(pool, a.id).await?;
        av::insert_version(&mut tx, a.id, &attrs.version_yaml(&["context_id", "workflow_state", "context_type", "title", "points_possible"]), now).await?;
        tx.commit().await?;
        store::touch_assignment_group_of(pool, a.id, now).await?;
        let title = a.title.as_deref().unwrap_or("");
        store::sync_assignment_content_tags(pool, a.id, title, if publish { "active" } else { "unpublished" }, now).await?;
        store::mark_course_progressions_outdated(pool, course.id).await?;
        if a.has_sub_assignments {
            super::checkpoints::sync_from_parent(
                pool, a, target_state, a.grading_type.as_deref().unwrap_or("points"), a.unlock_at, a.lock_at, now,
            ).await.map_err(Fallback::after_write)?;
        }
        if let Some(plan) = plan {
            super::submittable::apply(&call, &plan, now).await.map_err(Fallback::after_write)?;
        }
        if publish && canvas_db::quizzes_store::course_active_now(pool, course.id, now).await? {
            canvas_db::quizzes_store::sync_due_date_smart_alert(pool, a.id, a.due_at, now).await?;
        }
        if let Some(topic_id) = checkpoint_topic {
            super::checkpoints::broadcast_created(&call, course.id, course.root_account_id, a.id, topic_id, now)
                .await.map_err(Fallback::after_write)?;
        }
        if note {
            let msg = crate::notifications::AssignmentMsg {
                course_id: course.id, assignment_id: a.id, title: title.into(), due_at: a.due_at,
            };
            super::api_crud::send_note(&call, course.root_account_id, crate::notifications::AssignmentNote::Created, &msg, deprioritize)
                .await.map_err(Fallback::after_write)?;
        }
        if has_students && call.ctx.app.test_mode {
            // `publish!`/`unpublish!`: `update_cached_due_dates`
            super::slm::recompute(
                pool,
                &super::slm::SlmRun {
                    course_id: course.id,
                    root_account_id: course.root_account_id,
                    assignment_ids: &[a.id],
                    update_grades: true,
                    deprioritize_nonactive: deprioritize,
                    checkpoints: false,
                    executing_user: None,
                    late_policy: true,
                },
                now,
            )
            .await?;
        } else if has_students {
            super::enqueue_slm_recompute(
                pool,
                course.id,
                vec![a.id],
                false,
                Some(me),
                "rust:assignments#publish_quizzes",
                now,
            )
            .await?;
        }
        super::refresh_participation_counts(pool, course.id, 1, now).await?;
    }

    if let Some(error) = transition_error {
        let mut at = crate::page::error_pages::ErrorAt::new("Course", course.id, Some("assignments"));
        at.before_format = true;
        return Err(crate::after_write::rescue(error, at));
    }
    if wants_json {
        let xhr = headers.get("x-requested-with").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"xmlhttprequest"));
        return Ok(crate::routes::auth::login_redirect::cache_buster(xhr, call.enc.render(StatusCode::OK, json!({}))));
    }

    let loc = format!("{}/courses/{}/quizzes", call.origin, course.id);
    let mut res = crate::redirect::found(&loc);
    if let Some(cookie) = html_cookie {
        res.headers_mut().append(header::SET_COOKIE, cookie);
    }
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(res)
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

async fn render_single_assignment_or_quiz(
    call: &Call,
    course: &canvas_db::serializer_rows::Course,
    asg_id: i64,
    use_quiz_json: bool,
    now: NaiveDateTime,
) -> Result<Value, Fallback> {
    if use_quiz_json {
        // Both callers have just saved this assignment in the destination.
        return crate::routes::quizzes::new_quiz_json_by_id(call, course.id, asg_id)
            .await?
            .ok_or(Fallback::AFTER_WRITE);
    }
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: vec![asg_id],
        viewer: me,
        ..AssignmentNeed::default()
    };
    let mut rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    crate::user_content::prerender_assignments(call, &mut rows, me).await;
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load(call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(call)?.to_string();
    let jwt_key = jwt_encryption_key()?;
    let map = perm
        .ask(|p| {
            let v = view(call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            av.assignment_json(&AssignmentArgs {
                assignment: asg_id,
                include_discussion_topic: true,
                override_dates: true,
                ..AssignmentArgs::default()
            })
        })
        .await??;
    Ok(Value::Object(map))
}

fn normalize_title(s: &str) -> String {
    s.replace(' ', "-").to_lowercase()
}

async fn assignment_copy_title(
    pool: &canvas_db::PgPool,
    course_id: i64,
    entity_title: &str,
) -> Result<String, Fallback> {
    let norm = normalize_title(entity_title);
    let is_multiple_copy = norm
        .rfind("copy-")
        .is_some_and(|i| norm[i + 5..].bytes().all(|b| b.is_ascii_digit()));
    let (potential, mut num) = if norm.ends_with("copy") || is_multiple_copy {
        let digits: String = norm
            .chars()
            .rev()
            .take_while(char::is_ascii_digit)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        (entity_title.to_string(), digits.parse::<u64>().map_or(2, |n| n + 1))
    } else {
        (format!("{entity_title} Copy"), 2)
    };
    let base = if is_multiple_copy {
        potential.trim_end_matches(|c: char| c.is_ascii_digit()).to_string()
    } else {
        format!("{potential} ")
    };
    let mut search = base.clone();
    search.pop();
    let titles = store::active_assignment_titles_starting_with_escaped(pool, course_id, &search).await?;
    let taken: HashSet<String> = titles.iter().map(|t| normalize_title(t)).collect();
    if !taken.contains(&normalize_title(&potential)) {
        return Ok(potential);
    }
    loop {
        let attempt = format!("{base}{num}");
        num += 1;
        if !taken.contains(&normalize_title(&attempt)) {
            return Ok(attempt);
        }
    }
}
