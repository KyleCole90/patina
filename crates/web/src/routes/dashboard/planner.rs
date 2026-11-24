//! Planner API: `planner#index`, `planner_notes#{index,show,create,update,destroy}`,
//! and `planner_overrides#{index,show,create,update,destroy}`.

use std::collections::{BTreeSet, HashMap, HashSet};

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::calendar_rows::CalendarEventRow;
use canvas_db::dashboard_rows::{
    self as db, PlannerAssignmentRow, PlannerDiscussionRow, PlannerNoteRow, PlannerOverrideRow,
    PlannerSubStatusRow, PlannerWikiPageRow,
};
use canvas_flags::{Env, Target};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::assignment::{AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::View;
use chrono::{Duration, NaiveDateTime};
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, check_limited_access_for_students, decode_prefs_hash, fmt_time, opt_time,
    parse_local_id, parse_planner_date_in_tz, parse_user_param, read_all_nicknames, require_user,
    resolve_course_image, ruby_array, unauthorized, value_to_bool,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::routes::calendar::assignments_cal::{CwCalPerm, encryption_key, jwt_encryption_key};
use crate::routes::calendar::json::calendar_url_for;
use crate::routes::calendar::tz::CalTz;
use crate::routes::calendar::{ContextRef, user_section_context_codes};

fn plannable_type_to_class(api_type: &str) -> Option<&'static str> {
    match api_type {
        "discussion_topic" => Some("DiscussionTopic"),
        "announcement" => Some("Announcement"),
        "quiz" => Some("Quizzes::Quiz"),
        "assignment" => Some("Assignment"),
        "wiki_page" => Some("WikiPage"),
        "planner_note" => Some("PlannerNote"),
        "calendar_event" => Some("CalendarEvent"),
        "assessment_request" => Some("AssessmentRequest"),
        "sub_assignment" => Some("SubAssignment"),
        "peer_review_sub_assignment" => Some("PeerReviewSubAssignment"),
        _ => None,
    }
}

fn class_to_plannable_type(class_name: &str) -> Option<&'static str> {
    match class_name {
        "DiscussionTopic" => Some("discussion_topic"),
        "Announcement" => Some("announcement"),
        "Quizzes::Quiz" => Some("quiz"),
        "Assignment" => Some("assignment"),
        "WikiPage" => Some("wiki_page"),
        "PlannerNote" => Some("planner_note"),
        "CalendarEvent" => Some("calendar_event"),
        "AssessmentRequest" => Some("assessment_request"),
        "SubAssignment" => Some("sub_assignment"),
        "PeerReviewSubAssignment" => Some("peer_review_sub_assignment"),
        _ => None,
    }
}

fn linked_object_api_type(class_name: &str) -> Option<(&'static str, &'static str)> {
    match class_name {
        "Announcement" => Some(("announcement", "announcement")),
        "Assignment" => Some(("assignment", "assignment")),
        "DiscussionTopic" => Some(("discussion_topic", "discussion_topic")),
        "WikiPage" => Some(("wiki_page", "wiki_page")),
        "Quizzes::Quiz" => Some(("quiz", "quiz")),
        _ => None,
    }
}

fn planner_note_json(note: &PlannerNoteRow, origin: &str) -> Result<Value, Fallback> {
    let mut m = Map::new();
    m.insert("id".into(), json!(note.id));
    m.insert("todo_date".into(), opt_time(note.todo_date));
    m.insert("title".into(), json!(note.title));
    m.insert("details".into(), json!(note.details));
    m.insert("user_id".into(), json!(note.user_id));
    m.insert("course_id".into(), json!(note.course_id));
    m.insert("workflow_state".into(), json!(note.workflow_state));
    m.insert("created_at".into(), json!(fmt_time(note.created_at)));
    m.insert("updated_at".into(), json!(fmt_time(note.updated_at)));
    if let (Some(ltype), Some(lid)) = (note.linked_object_type.as_deref(), note.linked_object_id) {
        let Some((api_type, _)) = linked_object_api_type(ltype) else {
            return Err(Fallback("unknown planner_note linked_object_type"));
        };
        let Some(cid) = note.course_id else {
            return Err(Fallback("linked planner_note without course_id"));
        };
        let (api_url, html_url) = match ltype {
            "Assignment" => (
                format!("{origin}/api/v1/courses/{cid}/assignments/{lid}"),
                format!("{origin}/courses/{cid}/assignments/{lid}"),
            ),
            "DiscussionTopic" | "Announcement" => (
                format!("{origin}/api/v1/courses/{cid}/discussion_topics/{lid}"),
                format!("{origin}/courses/{cid}/discussion_topics/{lid}"),
            ),
            "WikiPage" => (
                format!("{origin}/api/v1/courses/{cid}/pages/page_id:{lid}"),
                format!("{origin}/courses/{cid}/pages/page_id:{lid}"),
            ),
            "Quizzes::Quiz" => (
                format!("{origin}/api/v1/courses/{cid}/quizzes/{lid}"),
                format!("{origin}/courses/{cid}/quizzes/{lid}"),
            ),
            _ => return Err(Fallback("unknown linked_object_type")),
        };
        m.insert("linked_object_id".into(), json!(lid));
        m.insert("linked_object_type".into(), json!(api_type));
        m.insert("linked_object_url".into(), json!(api_url));
        m.insert("linked_object_html_url".into(), json!(html_url));
    }
    Ok(Value::Object(m))
}

pub(crate) fn planner_override_json(
    ov: &PlannerOverrideRow,
    type_override: Option<&str>,
    associated_assignment_id: Option<i64>,
) -> Value {
    let eff_type = type_override.unwrap_or(&ov.plannable_type);
    let api_type = class_to_plannable_type(eff_type);
    let mut m = Map::new();
    m.insert("id".into(), json!(ov.id));
    m.insert("plannable_type".into(), json!(api_type));
    m.insert("plannable_id".into(), json!(ov.plannable_id));
    m.insert("user_id".into(), json!(ov.user_id));
    m.insert("workflow_state".into(), json!(ov.workflow_state));
    m.insert("marked_complete".into(), json!(ov.marked_complete));
    m.insert("deleted_at".into(), opt_time(ov.deleted_at));
    m.insert("created_at".into(), json!(fmt_time(ov.created_at)));
    m.insert("updated_at".into(), json!(fmt_time(ov.updated_at)));
    m.insert("dismissed".into(), json!(ov.dismissed));
    m.insert("assignment_id".into(), json!(associated_assignment_id));
    Value::Object(m)
}

async fn resolve_planner_tz(call: &Call, user_id: Option<i64>) -> Result<CalTz, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let user_tz = match user_id {
        Some(uid) => db::user_prefs(pool, uid)
            .await?
            .ok_or(Fallback("user row"))?
            .time_zone,
        None => None,
    };
    let root = canvas_db::accounts::layout(pool, call.ctx.domain_root_account.id)
        .await?
        .ok_or(Fallback("root account row"))?;
    CalTz::for_request(user_tz.as_deref(), root.default_time_zone.as_deref())
}

// ============================================================================
// GET /api/v1/planner/items & /api/v1/users/:user_id/planner/items
// ============================================================================

pub async fn items_index(State(app): State<AppState>, req: Request) -> Response {
    let test_host = if app.test_mode {
        req.headers()
            .get("x-canvas-test-host")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    } else {
        None
    };
    api::serve(app, req, move |call| planner_items_action(call, None, test_host)).await
}

pub async fn user_items_index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    let test_host = if app.test_mode {
        req.headers()
            .get("x-canvas-test-host")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    } else {
        None
    };
    api::serve(app, req, move |call| {
        planner_items_action(call, Some(user_id), test_host)
    })
    .await
}

async fn planner_items_action(
    call: Call,
    path_user_id: Option<String>,
    test_host: Option<String>,
) -> Outcome {
    let filter = call.params.get("filter").map(str::to_string);
    let public_access = filter.as_deref() == Some("all_ungraded_todo_items");

    let me_opt: Option<i64> = if public_access {
        match &call.ctx.login {
            None => None,
            Some(l) if l.pseudonym.is_none() => {
                return Err(Fallback("require_user without a pseudonym"));
            }
            Some(l) => Some(l.user.id),
        }
    } else {
        match require_user(&call).await? {
            Ok(id) => Some(id),
            Err(res) => return Ok(res),
        }
    };
    if let Some(me) = me_opt {
        if let Some(res) = check_limited_access_for_students(&call, me).await? {
            return Ok(res);
        }
    }
    if call.params.get("page").is_some_and(|p| p != "first" && p != "1") {
        return Err(Fallback("planner bookmark pagination page"));
    }
    let tz = resolve_planner_tz(&call, me_opt).await?;

    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let includes = ruby_array(&call.params, "include");
    let include_concluded = includes.iter().any(|s| s == "concluded");
    let include_all_courses = includes.iter().any(|s| s == "all_courses");
    let include_account_calendars = includes.iter().any(|s| s == "account_calendars");
    let mut raw_context_codes = ruby_array(&call.params, "context_codes");
    let has_context_codes = !raw_context_codes.is_empty();
    let has_observed_user = call.params.get("observed_user_id").is_some();

    // set_user (app/controllers/planner_controller.rb:180-203)
    // Runs before both the public_access (filter=all_ungraded_todo_items) and normal paths.
    let target_user_opt: Option<i64> = if let Some(ref uid_str) = path_user_id {
        let me = me_opt.ok_or(Fallback("planner user_id without login"))?;
        let uid = parse_user_param(uid_str, me)?;
        if uid != me {
            return Err(Fallback("planner items for another user_id"));
        }
        Some(uid)
    } else if let Some(obs_str) = call.params.get("observed_user_id") {
        if !has_context_codes && !include_all_courses {
            return Ok(unauthorized(&call));
        }
        let obs_id = parse_local_id(obs_str)?;
        if db::user_prefs(pool, obs_id).await?.is_none() {
            return Ok(call.error(ApiError::NotFound));
        }
        if !include_all_courses {
            let me = me_opt.ok_or(Fallback("planner observed_user_id without login"))?;
            let valid_course_ids: HashSet<i64> = db::observer_course_ids(pool, me, obs_id)
                .await?
                .into_iter()
                .collect();
            let mut narrowed = Vec::with_capacity(raw_context_codes.len());
            for code in raw_context_codes {
                if let Some(rest) = code.strip_prefix("course_") {
                    if let Some(gid) = canvas_core::id::GlobalId::parse(rest) {
                        if gid.shard() != 0 {
                            return Err(Fallback("cross-shard id"));
                        }
                        if valid_course_ids.contains(&gid.0) {
                            narrowed.push(code);
                        }
                    }
                }
            }
            raw_context_codes = narrowed;
            if raw_context_codes.is_empty() {
                return Ok(unauthorized(&call));
            }
        }
        Some(obs_id)
    } else {
        me_opt
    };

    // set_date_range (in request timezone!)
    let now = call.ctx.clock.now_naive();
    let today = tz.today(now);
    let today_start = tz.beginning_of_day_utc(today);
    let raw_start = call.params.get("start_date").filter(|s| !s.trim().is_empty());
    let raw_end = call.params.get("end_date").filter(|s| !s.trim().is_empty());
    let (start_date, end_date) = if raw_start.is_none() && raw_end.is_none() {
        // `PlannerController#set_date_range` passes `2.weeks.ago.beginning_of_day` (a Time, not
        // String) to `formatted_planner_date`, which requires `val.is_a?(String)` and therefore
        // falls back to `10.years.ago/from_now.beginning_of_day`.
        let s_def = tz.beginning_of_day_utc(today - Duration::days(3652));
        let e_def = tz.beginning_of_day_utc(today + Duration::days(3652));
        (s_def, e_def)
    } else {
        let s_far = tz.beginning_of_day_utc(today - Duration::days(3652));
        let e_far = tz.beginning_of_day_utc(today + Duration::days(3652));
        let s = match parse_planner_date_in_tz("start_date", raw_start, Some(s_far), false, &tz) {
            Ok(Some(dt)) => dt,
            Ok(None) => s_far,
            Err(msg) => {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": msg }),
                )));
            }
        };
        let e = match parse_planner_date_in_tz("end_date", raw_end, Some(e_far), false, &tz) {
            Ok(Some(dt)) => dt,
            Ok(None) => e_far,
            Err(msg) => {
                return Ok(call.error(ApiError::Json(
                    StatusCode::BAD_REQUEST,
                    json!({ "errors": msg }),
                )));
            }
        };
        let _ = today_start;
        (s, e)
    };

    let per_page: usize = call
        .params
        .get("per_page")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(10)
        .clamp(1, 100) as usize;
    let descending = call.params.get("order") == Some("desc");

    let base_url = match (path_user_id, target_user_opt) {
        (Some(_), Some(tu)) => format!("{}/api/v1/users/{tu}/planner/items", call.origin),
        _ => format!("{}/api/v1/planner/items", call.origin),
    };

    let build_single_page_link = || {
        let query = call
            .params
            .to_query(&["page", "per_page", "access_token", "api_key"]);
        let prefix = if query.is_empty() {
            format!("{base_url}?")
        } else {
            format!("{base_url}?{query}&")
        };
        format!(
            "<{prefix}page=first&per_page={per_page}>; rel=\"current\",<{prefix}page=first&per_page={per_page}>; rel=\"first\",<{prefix}page=first&per_page={per_page}>; rel=\"last\""
        )
    };

    let image_origin = if call.ctx.app.test_mode {
        format!("http://{}", test_host.as_deref().unwrap_or("localhost"))
    } else {
        call.origin.clone()
    };

    // Fast path for `filter=all_ungraded_todo_items` (supports public / teacher / student)
    if public_access {
        if has_observed_user && include_all_courses {
            return Err(Fallback("planner all_ungraded observed_user include all_courses"));
        }
        return planner_all_ungraded_action(
            &call,
            target_user_opt,
            &raw_context_codes,
            start_date,
            end_date,
            per_page,
            descending,
            &build_single_page_link(),
            &image_origin,
        )
        .await;
    }

    let me = me_opt.unwrap();
    let target_user = target_user_opt.unwrap();

    // Account calendars check: when explicit context_codes are provided without
    // `include[]=account_calendars` (and no `account_` code, guarded below),
    // Rails sets `@account_ids = []` so visible account calendars have no effect.
    if (!has_context_codes || include_account_calendars)
        && db::any_visible_account_calendars(pool).await?
    {
        return Err(Fallback("visible account calendars"));
    }

    // Resolve valid course_ids, group_ids, user_ids
    let student_courses: Vec<i64> = if include_concluded {
        db::all_course_ids(pool, target_user).await?
    } else {
        db::participating_student_course_ids(pool, target_user).await?
    };
    let student_course_set: HashSet<i64> = student_courses.iter().copied().collect();
    let user_groups: Vec<i64> = db::group_ids_for_todo_lists(pool, target_user).await?;
    let user_group_set: HashSet<i64> = user_groups.iter().copied().collect();

    let (course_ids, group_ids, user_ids) = if has_context_codes {
        let mut req_courses = Vec::new();
        let mut req_groups = Vec::new();
        let mut req_users = Vec::new();
        for code in &raw_context_codes {
            if let Some(rest) = code.strip_prefix("course_") {
                req_courses.push(parse_local_id(rest)?);
            } else if let Some(rest) = code.strip_prefix("group_") {
                req_groups.push(parse_local_id(rest)?);
            } else if let Some(rest) = code.strip_prefix("user_") {
                req_users.push(parse_local_id(rest)?);
            } else if code.starts_with("account_") {
                return Err(Fallback("account context_code in planner"));
            }
        }
        let valid_courses: Vec<i64> = req_courses
            .iter()
            .copied()
            .filter(|c| student_course_set.contains(c))
            .collect();
        let missing_courses: Vec<i64> = req_courses
            .iter()
            .copied()
            .filter(|c| !student_course_set.contains(c))
            .collect();
        let valid_groups: Vec<i64> = req_groups
            .iter()
            .copied()
            .filter(|g| user_group_set.contains(g))
            .collect();
        let missing_groups: Vec<i64> = req_groups
            .iter()
            .copied()
            .filter(|g| !user_group_set.contains(g))
            .collect();
        let valid_users: Vec<i64> = req_users.iter().copied().filter(|&u| u == target_user).collect();
        let missing_users: Vec<i64> = req_users.iter().copied().filter(|&u| u != target_user).collect();
        if !missing_courses.is_empty() || !missing_groups.is_empty() || !missing_users.is_empty() {
            return Err(Fallback("planner deep permission check on requested contexts"));
        }
        (valid_courses, valid_groups, valid_users)
    } else if include_all_courses && target_user != me {
        let obs_cids: HashSet<i64> = db::observer_course_ids(pool, me, target_user)
            .await?
            .into_iter()
            .collect();
        let cids: Vec<i64> = student_courses
            .into_iter()
            .filter(|c| obs_cids.contains(c))
            .collect();
        (cids, user_groups, vec![target_user])
    } else {
        (student_courses, user_groups, vec![target_user])
    };

    let mut context_codes: Vec<String> = course_ids.iter().map(|c| format!("course_{c}")).collect();
    context_codes.extend(group_ids.iter().map(|g| format!("group_{g}")));
    context_codes.extend(user_ids.iter().map(|u| format!("user_{u}")));

    // Handle filter=new_activity
    if filter.as_deref() == Some("new_activity") {
        if db::planner_new_activity_exists(pool, target_user, &course_ids, &group_ids, start_date, end_date).await? {
            return Err(Fallback("planner new_activity items"));
        }
        return Ok(api::with_link(call.json(json!([])), &build_single_page_link()));
    }

    // Check unported item types (`quizzes`, `assessment_requests`, `sub_assignments`)
    let presence = db::planner_range_presence(
        pool,
        target_user,
        &course_ids,
        &group_ids,
        &context_codes,
        start_date,
        end_date,
    )
    .await?;

    let ungraded_only = filter.as_deref() == Some("ungraded_todo_items");
    if !ungraded_only
        && (presence.has_quizzes || presence.has_assessment_requests || presence.has_sub_assignments)
    {
        return Err(Fallback("planner quizzes, peer_reviews, or sub_assignments in range"));
    }

    // Check `planner_submittable_completion_filter` feature flag on site_admin if filtering by completion
    let site_admin = canvas_db::accounts::special(pool, "site_admin")
        .await?
        .ok_or(Fallback("no site admin"))?
        .id;
    let flag_env = Env {
        pool,
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(domain_root),
        local: call.ctx.app.test_mode,
    };

    // Determine courses with discussion_checkpoints enabled
    let cinfo_rows = db::course_basic_info(pool, &course_ids).await?;
    let mut cp_courses: Vec<i64> = Vec::new();
    let mut acct_cp_cache: HashMap<i64, bool> = HashMap::new();
    for &(cid, _, _, acct_id, _, _) in &cinfo_rows {
        let on = if let Some(&v) = acct_cp_cache.get(&acct_id) {
            v
        } else {
            let t = Target::account(&flag_env, acct_id).await?;
            let v = flag_env.feature_enabled(&t, "discussion_checkpoints").await?;
            acct_cp_cache.insert(acct_id, v);
            v
        };
        if on {
            cp_courses.push(cid);
        }
    }

    // Fetch each supported collection!
    let completion_filter = match filter.as_deref() {
        Some("incomplete_items") => Some("incomplete_items"),
        Some("complete_items") => Some("complete_items"),
        _ => None,
    };

    let mut asg_rows: Vec<PlannerAssignmentRow> = if ungraded_only || !presence.has_assignments {
        vec![]
    } else {
        let submittable_filter = if completion_filter.is_some() {
            let sa_t = Target::account(&flag_env, site_admin).await?;
            flag_env
                .feature_enabled(&sa_t, "planner_submittable_completion_filter")
                .await?
        } else {
            false
        };
        db::planner_assignments_for_user_ex(
            pool,
            target_user,
            &course_ids,
            &cp_courses,
            start_date,
            end_date,
            completion_filter,
            submittable_filter,
        )
        .await?
    };

    // If any assignment is linked to a quiz/discussion/wiki_page submittable, fallback cleanly
    // so we don't drift on submittable plannable_type/plannable_id rewriting.
    if asg_rows
        .iter()
        .any(|a| a.quiz_id.is_some() || a.discussion_topic_id.is_some() || a.wiki_page_id.is_some())
    {
        return Err(Fallback("planner assignment with submittable object"));
    }

    // Differentiated assignment visibility filter on assignments
    if !asg_rows.is_empty() && asg_rows.iter().any(|a| a.only_visible_to_overrides) {
        let aids: Vec<i64> = asg_rows.iter().map(|a| a.id).collect();
        let need = AssignmentNeed {
            assignments: aids,
            viewer: Some(target_user),
            ..AssignmentNeed::default()
        };
        let arows = AssignmentRows::load(pool, &need, domain_root, now).await?;
        let (gscope, cw_scope) = arows.policy_scopes(Some(target_user), domain_root);
        let mut perm = CwCalPerm::load(&call, &gscope, &cw_scope).await?;
        let enc_key = encryption_key(&call)?.to_string();
        let jwt_key = jwt_encryption_key()?;
        let vis: HashSet<i64> = perm
            .ask(|p| {
                let v = View {
                    p,
                    rows: &arows.base,
                    viewer: Some(target_user),
                    domain_root,
                    origin: &call.origin,
                };
                let av = AssignmentView {
                    view: &v,
                    rows: &arows,
                    encryption_key: &enc_key,
                    jwt_key,
                };
                asg_rows
                    .iter()
                    .filter(|a| {
                        arows
                            .assignments
                            .get(&a.id)
                            .is_some_and(|row| av.assignment_visible_to_user(row, Some(target_user)))
                    })
                    .map(|a| a.id)
                    .collect()
            })
            .await?;
        asg_rows.retain(|a| vis.contains(&a.id));
    }

    let cal_rows: Vec<CalendarEventRow> = if ungraded_only || !presence.has_calendar_events {
        vec![]
    } else {
        let sec_codes =
            user_section_context_codes(&call, target_user, &context_codes, false, false).await?;
        db::planner_calendar_events(
            pool,
            target_user,
            &context_codes,
            &sec_codes,
            start_date,
            end_date,
            completion_filter,
        )
        .await?
    };

    let page_rows: Vec<PlannerWikiPageRow> = if !presence.has_wiki_pages {
        vec![]
    } else {
        db::planner_wiki_pages(
            pool,
            Some(target_user),
            &course_ids,
            &[],
            &group_ids,
            start_date,
            end_date,
            completion_filter,
        )
        .await?
    };

    let disc_rows: Vec<PlannerDiscussionRow> = if !presence.has_discussion_topics {
        vec![]
    } else {
        db::planner_discussions(
            pool,
            Some(target_user),
            &course_ids,
            &[],
            &group_ids,
            start_date,
            end_date,
            completion_filter,
            ungraded_only,
        )
        .await?
    };

    let include_null_course = !user_ids.is_empty();
    let note_rows: Vec<PlannerNoteRow> = if ungraded_only {
        vec![]
    } else {
        db::planner_notes_for_planner(
            pool,
            target_user,
            &course_ids,
            include_null_course,
            start_date,
            end_date,
            filter.as_deref(),
        )
        .await?
    };

    // Build unified sortable entries
    enum Entry {
        Asg(PlannerAssignmentRow),
        Cal(CalendarEventRow),
        Page(PlannerWikiPageRow),
        Disc(PlannerDiscussionRow),
        Note(PlannerNoteRow),
    }

    let sort_key = |e: &Entry| -> (Option<NaiveDateTime>, i64) {
        match e {
            Entry::Asg(a) => (a.cached_due_date.or(a.due_at).or(a.created_at), a.id),
            Entry::Cal(c) => (c.start_at.or(Some(c.created_at)), c.id),
            Entry::Page(p) => (p.todo_date.or(Some(p.created_at)), p.id),
            Entry::Disc(d) => (d.todo_date.or(d.posted_at).or(d.delayed_post_at).or(Some(d.created_at)), d.id),
            Entry::Note(n) => (n.todo_date.or(Some(n.created_at)), n.id),
        }
    };

    let mut entries: Vec<Entry> = Vec::with_capacity(
        asg_rows.len() + cal_rows.len() + page_rows.len() + disc_rows.len() + note_rows.len(),
    );
    entries.extend(asg_rows.into_iter().map(Entry::Asg));
    entries.extend(cal_rows.into_iter().map(Entry::Cal));
    entries.extend(page_rows.into_iter().map(Entry::Page));
    entries.extend(disc_rows.into_iter().map(Entry::Disc));
    entries.extend(note_rows.into_iter().map(Entry::Note));

    entries.sort_by_key(|e| sort_key(e));
    if descending {
        entries.reverse();
    }
    if entries.len() > per_page {
        return Err(Fallback("planner items multi-page bookmark"));
    }
    if entries.is_empty() {
        return Ok(api::with_link(call.json(json!([])), &build_single_page_link()));
    }

    // Batch-load planner overrides, submission statuses, discussion topic statuses, and context metadata
    let all_overrides: HashMap<(String, i64), PlannerOverrideRow> =
        db::all_planner_overrides_for_user(pool, target_user)
            .await?
            .into_iter()
            .map(|o| ((o.plannable_type.clone(), o.plannable_id), o))
            .collect();

    let asg_ids_in_entries: Vec<i64> = entries
        .iter()
        .filter_map(|e| match e {
            Entry::Asg(a) => Some(a.id),
            _ => None,
        })
        .collect();
    let sub_statuses: HashMap<i64, PlannerSubStatusRow> =
        db::planner_submission_statuses(pool, target_user, &asg_ids_in_entries)
            .await?
            .into_iter()
            .map(|s| (s.assignment_id, s))
            .collect();
    // If any submission has teacher feedback comments, fall back so avatar_url + Nokogiri text stripping match Rails.
    if sub_statuses.values().any(|s| s.has_teacher_comment) {
        return Err(Fallback("planner submission feedback_data"));
    }

    let disc_ids_in_entries: Vec<i64> = entries
        .iter()
        .filter_map(|e| match e {
            Entry::Disc(d) => Some(d.id),
            _ => None,
        })
        .collect();
    let topic_statuses: HashMap<i64, (i64, String)> =
        db::planner_topic_statuses(pool, Some(target_user), &disc_ids_in_entries)
            .await?
            .into_iter()
            .map(|(tid, cnt, st)| (tid, (cnt, st)))
            .collect();

    // Collect referenced courses & groups for context_name / context_image
    let mut ref_cids: BTreeSet<i64> = BTreeSet::new();
    let mut ref_gids: BTreeSet<i64> = BTreeSet::new();
    let mut ref_uids: BTreeSet<i64> = BTreeSet::new();
    for e in &entries {
        match e {
            Entry::Asg(a) => {
                ref_cids.insert(a.context_id);
            }
            Entry::Page(p) => {
                if p.context_type == "Course" {
                    ref_cids.insert(p.context_id);
                } else if p.context_type == "Group" {
                    ref_gids.insert(p.context_id);
                }
            }
            Entry::Disc(d) => {
                if d.context_type == "Course" {
                    ref_cids.insert(d.context_id);
                } else if d.context_type == "Group" {
                    ref_gids.insert(d.context_id);
                }
            }
            Entry::Note(n) => {
                if let Some(cid) = n.course_id {
                    ref_cids.insert(cid);
                }
            }
            Entry::Cal(c) => match c.context_type.as_str() {
                "Course" => {
                    ref_cids.insert(c.context_id);
                }
                "Group" => {
                    ref_gids.insert(c.context_id);
                }
                "User" => {
                    ref_uids.insert(c.context_id);
                }
                _ => {}
            },
        }
    }

    let cids_vec: Vec<i64> = ref_cids.into_iter().collect();
    let gids_vec: Vec<i64> = ref_gids.into_iter().collect();
    let uids_vec: Vec<i64> = ref_uids.into_iter().collect();
    let cinfo_map: HashMap<i64, (Option<String>, Option<String>)> = db::course_basic_info(pool, &cids_vec)
        .await?
        .into_iter()
        .map(|(id, name, settings, ..)| (id, (name, settings)))
        .collect();
    let gnames: HashMap<i64, Option<String>> = db::group_names(pool, &gids_vec).await?.into_iter().collect();
    let unames: HashMap<i64, Option<String>> = db::user_names(pool, &uids_vec).await?.into_iter().collect();

    // Check for Horizon courses or restrict_quantitative_data
    for (cid, (_, csettings)) in &cinfo_map {
        let s = canvas_policy::facts::Settings::parse(csettings.as_deref());
        if s.truthy("horizon_course") || s.truthy("restrict_quantitative_data") {
            let _ = cid;
            return Err(Fallback("planner horizon or restrict_quantitative_data course"));
        }
    }

    let mut course_images: HashMap<i64, Option<String>> = HashMap::new();
    for (&cid, (_, csettings)) in &cinfo_map {
        let settings = canvas_policy::facts::Settings::parse(csettings.as_deref());
        let img = resolve_course_image(pool, cid, &settings, &image_origin).await?;
        course_images.insert(cid, img);
    }

    let user_row = db::user_prefs(pool, target_user).await?.ok_or(Fallback("user row"))?;
    let prefs = decode_prefs_hash(user_row.preferences.as_deref())?;
    let nicks = read_all_nicknames(pool, target_user, &prefs).await?;

    let mut out = Vec::with_capacity(entries.len());
    for entry in &entries {
        let obj = match entry {
            Entry::Note(n) => {
                let mut item = Map::new();
                item.insert("plannable_id".into(), json!(n.id));
                let ov_val = all_overrides
                    .get(&("PlannerNote".into(), n.id))
                    .map(|ov| planner_override_json(ov, Some("PlannerNote"), None))
                    .unwrap_or(Value::Null);
                item.insert("planner_override".into(), ov_val);
                item.insert("plannable_type".into(), json!("planner_note"));
                item.insert("new_activity".into(), json!(false));
                item.insert("submissions".into(), json!(false));
                item.insert("plannable_date".into(), opt_time(n.todo_date.or(Some(n.created_at))));

                let mut plannable = Map::new();
                plannable.insert("id".into(), json!(n.id));
                plannable.insert("title".into(), json!(n.title));
                plannable.insert("course_id".into(), json!(n.course_id));
                plannable.insert("todo_date".into(), opt_time(n.todo_date));
                plannable.insert("details".into(), json!(n.details));
                plannable.insert("created_at".into(), json!(fmt_time(n.created_at)));
                plannable.insert("updated_at".into(), json!(fmt_time(n.updated_at)));
                plannable.insert("user_id".into(), json!(n.user_id));
                item.insert("plannable".into(), Value::Object(plannable));

                if let Some(cid) = n.course_id {
                    if let Some((cname, _)) = cinfo_map.get(&cid) {
                        let display_name = nicks.get(&cid).cloned().or_else(|| cname.clone());
                        item.insert("context_name".into(), json!(display_name));
                        item.insert("context_image".into(), json!(course_images.get(&cid).cloned().flatten()));
                    }
                }
                Value::Object(item)
            }
            Entry::Asg(a) => {
                let sub_opt = sub_statuses.get(&a.id);
                let (subs_json, new_act, has_feedback_url) = build_planner_sub_status(a, sub_opt, now)?;
                let mut item = Map::new();
                item.insert("context_type".into(), json!("Course"));
                item.insert("course_id".into(), json!(a.context_id));
                item.insert("plannable_id".into(), json!(a.id));
                let ov_val = all_overrides
                    .get(&("Assignment".into(), a.id))
                    .map(|ov| planner_override_json(ov, Some("Assignment"), Some(a.id)))
                    .unwrap_or(Value::Null);
                item.insert("planner_override".into(), ov_val);
                item.insert("plannable_type".into(), json!("assignment"));
                item.insert("new_activity".into(), json!(new_act));
                item.insert("submissions".into(), subs_json);
                item.insert("plannable_date".into(), opt_time(a.cached_due_date.or(a.due_at)));

                let mut plannable = Map::new();
                plannable.insert("id".into(), json!(a.id));
                plannable.insert("title".into(), json!(a.title));
                plannable.insert("created_at".into(), opt_time(a.created_at));
                plannable.insert("updated_at".into(), opt_time(a.updated_at));
                plannable.insert("points_possible".into(), json!(a.points_possible));
                plannable.insert("due_at".into(), opt_time(a.due_at));
                item.insert("plannable".into(), Value::Object(plannable));

                let html_url = if has_feedback_url {
                    format!(
                        "/courses/{}/assignments/{}/submissions/{target_user}",
                        a.context_id, a.id
                    )
                } else {
                    format!("/courses/{}/assignments/{}", a.context_id, a.id)
                };
                item.insert("html_url".into(), json!(html_url));
                if let Some((cname, _)) = cinfo_map.get(&a.context_id) {
                    let display_name = nicks.get(&a.context_id).cloned().or_else(|| cname.clone());
                    item.insert("context_name".into(), json!(display_name));
                    item.insert(
                        "context_image".into(),
                        json!(course_images.get(&a.context_id).cloned().flatten()),
                    );
                }
                Value::Object(item)
            }
            Entry::Cal(c) => {
                // If description/location contains an online meeting URL, fallback to Rails regex
                if contains_meeting_url(c.description.as_deref())
                    || contains_meeting_url(c.location_name.as_deref())
                {
                    return Err(Fallback("planner calendar_event online_meeting_url"));
                }
                let mut item = Map::new();
                let (ct_camel, ct_id_key, ct_id_val) = if let Some(ecc) = c.effective_context_code.as_deref() {
                    if let Some((prefix, id_s)) = ecc.rsplit_once('_') {
                        if let Ok(parsed_id) = id_s.parse::<i64>() {
                            (to_camel(prefix), format!("{prefix}_id"), parsed_id)
                        } else {
                            (c.context_type.clone(), format!("{}_id", to_snake(&c.context_type)), c.context_id)
                        }
                    } else {
                        (c.context_type.clone(), format!("{}_id", to_snake(&c.context_type)), c.context_id)
                    }
                } else {
                    (c.context_type.clone(), format!("{}_id", to_snake(&c.context_type)), c.context_id)
                };
                item.insert("context_type".into(), json!(ct_camel));
                item.insert(ct_id_key, json!(ct_id_val));
                item.insert("plannable_id".into(), json!(c.id));
                let ov_val = all_overrides
                    .get(&("CalendarEvent".into(), c.id))
                    .map(|ov| planner_override_json(ov, Some("CalendarEvent"), None))
                    .unwrap_or(Value::Null);
                item.insert("planner_override".into(), ov_val);
                item.insert("plannable_type".into(), json!("calendar_event"));
                item.insert("new_activity".into(), json!(false));
                item.insert("submissions".into(), json!(false));
                item.insert("plannable_date".into(), opt_time(c.start_at.or(Some(c.created_at))));

                let mut plannable = Map::new();
                plannable.insert("id".into(), json!(c.id));
                plannable.insert("title".into(), json!(c.title));
                plannable.insert("location_name".into(), json!(c.location_name));
                plannable.insert("created_at".into(), json!(fmt_time(c.created_at)));
                plannable.insert("updated_at".into(), json!(fmt_time(c.updated_at)));
                plannable.insert("all_day".into(), json!(c.all_day));
                plannable.insert("location_address".into(), json!(c.location_address));
                plannable.insert("description".into(), json!(c.description));
                plannable.insert("start_at".into(), opt_time(c.start_at));
                plannable.insert("end_at".into(), opt_time(c.end_at));
                item.insert("plannable".into(), Value::Object(plannable));

                let eff_ctx = c
                    .effective_context_code
                    .as_deref()
                    .and_then(|s| s.split(',').next())
                    .and_then(|s| ContextRef::parse(s).ok().flatten())
                    .or_else(|| ContextRef::from_type_id(&c.context_type, c.context_id));
                item.insert("html_url".into(), json!(calendar_url_for(&call.origin, eff_ctx, Some(c.id))));

                match c.context_type.as_str() {
                    "Course" => {
                        if let Some((cname, _)) = cinfo_map.get(&c.context_id) {
                            let display_name = nicks.get(&c.context_id).cloned().or_else(|| cname.clone());
                            item.insert("context_name".into(), json!(display_name));
                            item.insert(
                                "context_image".into(),
                                json!(course_images.get(&c.context_id).cloned().flatten()),
                            );
                        }
                    }
                    "Group" => {
                        if let Some(gn) = gnames.get(&c.context_id) {
                            item.insert("context_name".into(), json!(gn));
                        }
                    }
                    "User" => {
                        if let Some(un) = unames.get(&c.context_id) {
                            item.insert("context_name".into(), json!(un));
                        }
                    }
                    _ => {}
                }
                Value::Object(item)
            }
            Entry::Page(p) => {
                build_wiki_page_planner_item(
                    p,
                    all_overrides.get(&("WikiPage".into(), p.id)),
                    &cinfo_map,
                    &course_images,
                    &gnames,
                    &nicks,
                )
            }
            Entry::Disc(d) => {
                let is_ann = d.kind.as_deref() == Some("Announcement");
                let class_name = if is_ann { "Announcement" } else { "DiscussionTopic" };
                let ov = all_overrides
                    .get(&(class_name.into(), d.id))
                    .or_else(|| all_overrides.get(&("DiscussionTopic".into(), d.id)));
                build_discussion_planner_item(
                    d,
                    ov,
                    topic_statuses.get(&d.id),
                    &cinfo_map,
                    &course_images,
                    &gnames,
                    &nicks,
                )
            }
        };
        out.push(obj);
    }

    Ok(api::with_link(call.json(Value::Array(out)), &build_single_page_link()))
}

#[allow(clippy::too_many_arguments)]
async fn planner_all_ungraded_action(
    call: &Call,
    target_user_opt: Option<i64>,
    raw_context_codes: &[String],
    start_date: NaiveDateTime,
    end_date: NaiveDateTime,
    per_page: usize,
    descending: bool,
    link: &str,
    image_origin: &str,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    if raw_context_codes.is_empty() {
        return Ok(api::with_link(call.json(json!([])), link));
    }

    let mut req_courses = Vec::new();
    let mut req_groups = Vec::new();
    for code in raw_context_codes {
        if let Some(rest) = code.strip_prefix("course_") {
            req_courses.push(parse_local_id(rest)?);
        } else if let Some(rest) = code.strip_prefix("group_") {
            req_groups.push(parse_local_id(rest)?);
        } else if code.starts_with("account_") {
            return Err(Fallback("account context_code in planner"));
        }
    }

    let cinfo_vec = db::course_basic_info(pool, &req_courses).await?;
    let existing_courses: Vec<i64> = cinfo_vec
        .iter()
        .filter(|(_, _, _, _, _, ws)| ws != "deleted")
        .map(|(id, ..)| *id)
        .collect();
    let scope = GroupScope {
        users: target_user_opt.map(UserId).into_iter().collect(),
        courses: existing_courses.iter().copied().map(CourseId).collect(),
        groups: req_groups.clone(),
        ..GroupScope::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let (auth_ok, pub_courses, unpub_courses): (bool, Vec<i64>, Vec<i64>) = perm
        .ask(|p| {
            let u = target_user_opt.map(UserId);
            for &cid in &existing_courses {
                let Some(c) = p.facts.courses.get(&CourseId(cid)) else {
                    return (false, vec![], vec![]);
                };
                if !p.grants(c, u, "read") && !p.grants(c, u, "read_syllabus") {
                    return (false, vec![], vec![]);
                }
            }
            for &gid in &req_groups {
                let Some(g) = p.facts.group_facts.groups.get(&gid) else {
                    return (false, vec![], vec![]);
                };
                if !p.grants(g, u, "read") {
                    return (false, vec![], vec![]);
                }
            }
            let mut pub_c = Vec::new();
            let mut unpub_c = Vec::new();
            for &cid in &existing_courses {
                let c = &p.facts.courses[&CourseId(cid)];
                if p.grants(c, u, "view_unpublished_items") {
                    unpub_c.push(cid);
                } else {
                    pub_c.push(cid);
                }
            }
            (true, pub_c, unpub_c)
        })
        .await?;
    if !auth_ok {
        return Ok(unauthorized(call));
    }

    let pages = db::planner_wiki_pages(
        pool,
        target_user_opt,
        &pub_courses,
        &unpub_courses,
        &req_groups,
        start_date,
        end_date,
        None,
    )
    .await?;
    let discs = db::planner_discussions(
        pool,
        target_user_opt,
        &pub_courses,
        &unpub_courses,
        &req_groups,
        start_date,
        end_date,
        None,
        true,
    )
    .await?;

    enum UgEntry {
        Page(PlannerWikiPageRow),
        Disc(PlannerDiscussionRow),
    }
    let mut entries: Vec<UgEntry> = Vec::with_capacity(pages.len() + discs.len());
    entries.extend(pages.into_iter().map(UgEntry::Page));
    entries.extend(discs.into_iter().map(UgEntry::Disc));
    entries.sort_by_key(|e| match e {
        UgEntry::Page(p) => (p.todo_date.or(Some(p.created_at)), p.id),
        UgEntry::Disc(d) => (d.todo_date.or(d.posted_at).or(Some(d.created_at)), d.id),
    });
    if descending {
        entries.reverse();
    }
    if entries.len() > per_page {
        return Err(Fallback("planner all_ungraded multi-page bookmark"));
    }
    if entries.is_empty() {
        return Ok(api::with_link(call.json(json!([])), link));
    }

    let all_overrides: HashMap<(String, i64), PlannerOverrideRow> = match target_user_opt {
        Some(uid) => db::all_planner_overrides_for_user(pool, uid)
            .await?
            .into_iter()
            .map(|o| ((o.plannable_type.clone(), o.plannable_id), o))
            .collect(),
        None => HashMap::new(),
    };
    let disc_ids: Vec<i64> = entries
        .iter()
        .filter_map(|e| match e {
            UgEntry::Disc(d) => Some(d.id),
            _ => None,
        })
        .collect();
    let topic_statuses: HashMap<i64, (i64, String)> =
        db::planner_topic_statuses(pool, target_user_opt, &disc_ids)
            .await?
            .into_iter()
            .map(|(tid, cnt, st)| (tid, (cnt, st)))
            .collect();

    let cinfo_map: HashMap<i64, (Option<String>, Option<String>)> = cinfo_vec
        .into_iter()
        .map(|(id, name, settings, ..)| (id, (name, settings)))
        .collect();
    let gnames: HashMap<i64, Option<String>> = db::group_names(pool, &req_groups).await?.into_iter().collect();
    let mut course_images: HashMap<i64, Option<String>> = HashMap::new();
    for (&cid, (_, csettings)) in &cinfo_map {
        let settings = canvas_policy::facts::Settings::parse(csettings.as_deref());
        if settings.truthy("horizon_course") {
            return Err(Fallback("planner horizon course"));
        }
        let img = resolve_course_image(pool, cid, &settings, image_origin).await?;
        course_images.insert(cid, img);
    }
    let nicks: HashMap<i64, String> = match target_user_opt {
        Some(uid) => match db::user_prefs(pool, uid).await? {
            Some(urow) => {
                let prefs = decode_prefs_hash(urow.preferences.as_deref())?;
                read_all_nicknames(pool, uid, &prefs).await?
            }
            None => HashMap::new(),
        },
        None => HashMap::new(),
    };

    let mut out = Vec::with_capacity(entries.len());
    for entry in &entries {
        match entry {
            UgEntry::Page(p) => out.push(build_wiki_page_planner_item(
                p,
                all_overrides.get(&("WikiPage".into(), p.id)),
                &cinfo_map,
                &course_images,
                &gnames,
                &nicks,
            )),
            UgEntry::Disc(d) => {
                let is_ann = d.kind.as_deref() == Some("Announcement");
                let class_name = if is_ann { "Announcement" } else { "DiscussionTopic" };
                let ov = all_overrides
                    .get(&(class_name.into(), d.id))
                    .or_else(|| all_overrides.get(&("DiscussionTopic".into(), d.id)));
                out.push(build_discussion_planner_item(
                    d,
                    ov,
                    topic_statuses.get(&d.id),
                    &cinfo_map,
                    &course_images,
                    &gnames,
                    &nicks,
                ));
            }
        }
    }
    Ok(api::with_link(call.json(Value::Array(out)), link))
}

fn build_wiki_page_planner_item(
    p: &PlannerWikiPageRow,
    ov: Option<&PlannerOverrideRow>,
    cinfo_map: &HashMap<i64, (Option<String>, Option<String>)>,
    course_images: &HashMap<i64, Option<String>>,
    gnames: &HashMap<i64, Option<String>>,
    nicks: &HashMap<i64, String>,
) -> Value {
    let mut item = Map::new();
    let is_course = p.context_type == "Course";
    item.insert("context_type".into(), json!(p.context_type));
    if is_course {
        item.insert("course_id".into(), json!(p.context_id));
    } else {
        item.insert("group_id".into(), json!(p.context_id));
    }
    item.insert("plannable_id".into(), json!(p.id));
    let ov_val = ov
        .map(|o| planner_override_json(o, Some("WikiPage"), None))
        .unwrap_or(Value::Null);
    item.insert("planner_override".into(), ov_val);
    item.insert("plannable_type".into(), json!("wiki_page"));
    item.insert("new_activity".into(), json!(false));
    item.insert("submissions".into(), json!(false));
    item.insert("plannable_date".into(), opt_time(p.todo_date.or(Some(p.created_at))));

    let mut plannable = Map::new();
    plannable.insert("id".into(), json!(p.id));
    plannable.insert("title".into(), json!(p.title));
    plannable.insert("todo_date".into(), opt_time(p.todo_date));
    plannable.insert("url".into(), json!(p.url));
    plannable.insert("created_at".into(), json!(fmt_time(p.created_at)));
    plannable.insert("updated_at".into(), json!(fmt_time(p.updated_at)));
    item.insert("plannable".into(), Value::Object(plannable));

    let url_slug = p.url.as_deref().unwrap_or("");
    let html_url = if is_course {
        format!("/courses/{}/pages/{url_slug}", p.context_id)
    } else {
        format!("/groups/{}/pages/{url_slug}", p.context_id)
    };
    item.insert("html_url".into(), json!(html_url));
    if is_course {
        if let Some((cname, _)) = cinfo_map.get(&p.context_id) {
            let display_name = nicks.get(&p.context_id).cloned().or_else(|| cname.clone());
            item.insert("context_name".into(), json!(display_name));
            item.insert(
                "context_image".into(),
                json!(course_images.get(&p.context_id).cloned().flatten()),
            );
        }
    } else if let Some(gn) = gnames.get(&p.context_id) {
        item.insert("context_name".into(), json!(gn));
    }
    Value::Object(item)
}

fn build_discussion_planner_item(
    d: &PlannerDiscussionRow,
    ov: Option<&PlannerOverrideRow>,
    status: Option<&(i64, String)>,
    cinfo_map: &HashMap<i64, (Option<String>, Option<String>)>,
    course_images: &HashMap<i64, Option<String>>,
    gnames: &HashMap<i64, Option<String>>,
    nicks: &HashMap<i64, String>,
) -> Value {
    let is_ann = d.kind.as_deref() == Some("Announcement");
    let is_course = d.context_type == "Course";
    let (unread_count, read_state) = match status {
        Some((c, s)) => (*c, s.as_str()),
        None => (0, "unread"),
    };
    let marked_complete = ov.is_some_and(|o| o.marked_complete.unwrap_or(false));
    let new_activity = if is_ann && marked_complete {
        false
    } else {
        read_state == "unread" || unread_count > 0
    };

    let mut item = Map::new();
    item.insert("context_type".into(), json!(d.context_type));
    if is_course {
        item.insert("course_id".into(), json!(d.context_id));
    } else {
        item.insert("group_id".into(), json!(d.context_id));
    }
    item.insert("plannable_id".into(), json!(d.id));
    let class_name = if is_ann { "Announcement" } else { "DiscussionTopic" };
    let ov_val = ov
        .map(|o| planner_override_json(o, Some(class_name), None))
        .unwrap_or(Value::Null);
    item.insert("planner_override".into(), ov_val);
    item.insert(
        "plannable_type".into(),
        json!(if is_ann { "announcement" } else { "discussion_topic" }),
    );
    item.insert("new_activity".into(), json!(new_activity));
    item.insert("submissions".into(), json!(false));

    let plannable_date = if is_ann {
        d.posted_at.or(Some(d.created_at))
    } else {
        d.todo_date.or(d.posted_at).or(Some(d.created_at))
    };
    item.insert("plannable_date".into(), opt_time(plannable_date));

    let mut plannable = Map::new();
    plannable.insert("id".into(), json!(d.id));
    plannable.insert("title".into(), json!(d.title));
    if !is_ann {
        plannable.insert("todo_date".into(), opt_time(d.todo_date));
    }
    plannable.insert("unread_count".into(), json!(unread_count));
    plannable.insert("read_state".into(), json!(read_state));
    plannable.insert("created_at".into(), json!(fmt_time(d.created_at)));
    plannable.insert("updated_at".into(), json!(fmt_time(d.updated_at)));
    if !is_ann {
        plannable.insert("assignment_id".into(), Value::Null);
    }
    item.insert("plannable".into(), Value::Object(plannable));

    let html_url = if is_course {
        format!("/courses/{}/discussion_topics/{}", d.context_id, d.id)
    } else {
        format!("/groups/{}/discussion_topics/{}", d.context_id, d.id)
    };
    item.insert("html_url".into(), json!(html_url));
    if is_course {
        if let Some((cname, _)) = cinfo_map.get(&d.context_id) {
            let display_name = nicks.get(&d.context_id).cloned().or_else(|| cname.clone());
            item.insert("context_name".into(), json!(display_name));
            item.insert(
                "context_image".into(),
                json!(course_images.get(&d.context_id).cloned().flatten()),
            );
        }
    } else if let Some(gn) = gnames.get(&d.context_id) {
        item.insert("context_name".into(), json!(gn));
    }
    Value::Object(item)
}

fn build_planner_sub_status(
    a: &PlannerAssignmentRow,
    sub_opt: Option<&PlannerSubStatusRow>,
    now: NaiveDateTime,
) -> Result<(Value, bool, bool), Fallback> {
    let Some(s) = sub_opt else {
        let mut m = Map::new();
        m.insert("submitted".into(), Value::Null);
        m.insert("excused".into(), Value::Null);
        m.insert("graded".into(), Value::Null);
        m.insert("posted_at".into(), Value::Null);
        m.insert("late".into(), Value::Null);
        m.insert("missing".into(), Value::Null);
        m.insert("needs_grading".into(), Value::Null);
        m.insert("has_feedback".into(), Value::Bool(false));
        m.insert("redo_request".into(), Value::Null);
        return Ok((Value::Object(m), false, false));
    };
    if s.has_teacher_comment {
        return Err(Fallback("planner submission feedback"));
    }
    let submitted = s.submission_type.is_some();
    let excused = s.excused.unwrap_or(false);
    let graded = s.workflow_state == "graded" && !a.muted && s.posted_at.is_some();
    let late = if excused || s.custom_grade_status_id.is_some() {
        false
    } else if let Some(lps) = s.late_policy_status.as_deref().filter(|v| !v.is_empty()) {
        lps == "late"
    } else if let Some(sub_at) = s.submitted_at {
        if let Some(ov) = s.seconds_late_override {
            ov > 0
        } else if let Some(due) = s.cached_due_date {
            sub_at > due
        } else {
            false
        }
    } else {
        false
    };
    let missing = compute_submission_missing(a, s, now);
    let needs_grading = submitted
        && (s.workflow_state == "pending_review"
            || (matches!(s.workflow_state.as_str(), "submitted" | "graded")
                && (s.score.is_none() || !s.grade_matches_current_submission.unwrap_or(true))));
    let has_feedback = false;
    let redo_request = s.redo_request.unwrap_or(false);
    let new_activity = !a.muted && s.has_unread_participation;
    let has_feedback_url = submitted || graded || has_feedback;

    let mut m = Map::new();
    m.insert("submitted".into(), Value::Bool(submitted));
    m.insert("excused".into(), Value::Bool(excused));
    m.insert("graded".into(), Value::Bool(graded));
    m.insert("posted_at".into(), opt_time(s.posted_at));
    m.insert("late".into(), Value::Bool(late));
    m.insert("missing".into(), Value::Bool(missing));
    m.insert("needs_grading".into(), Value::Bool(needs_grading));
    m.insert("has_feedback".into(), Value::Bool(has_feedback));
    m.insert("redo_request".into(), Value::Bool(redo_request));
    Ok((Value::Object(m), new_activity, has_feedback_url))
}

fn compute_submission_missing(
    a: &PlannerAssignmentRow,
    s: &PlannerSubStatusRow,
    now: NaiveDateTime,
) -> bool {
    if s.excused.unwrap_or(false) || s.custom_grade_status_id.is_some() {
        return false;
    }
    if s.late_policy_status.as_deref() == Some("extended")
        || s.late_policy_status.as_deref() == Some("none")
    {
        return false;
    }
    if s.late_policy_status.as_deref() == Some("missing") {
        return true;
    }
    if s.submission_type.is_some() {
        return false;
    }
    if s.late_policy_status.is_none() && s.grader_id.is_some() {
        return false;
    }
    let Some(due) = s.cached_due_date else {
        return false;
    };
    let Some(st) = a.submission_types.as_deref() else {
        return false;
    };
    let non_digital = matches!(
        st,
        "" | "none" | "not_graded" | "on_paper" | "wiki_page" | "external_tool" | "ams"
    );
    if non_digital && !s.cached_quiz_lti.unwrap_or(false) {
        return false;
    }
    let grace = if st == "online_quiz" {
        Duration::minutes(1)
    } else {
        Duration::zero()
    };
    now >= due + grace
}

fn contains_meeting_url(s: Option<&str>) -> bool {
    let Some(text) = s else { return false };
    text.contains("zoom.us/")
        || text.contains("teams.microsoft.com/")
        || text.contains("teams.live.com/")
        || text.contains("webex.com/")
        || text.contains("meet.google.com/")
        || text.contains("/conferences/")
}

fn to_camel(s: &str) -> String {
    match s {
        "course" => "Course".into(),
        "group" => "Group".into(),
        "user" => "User".into(),
        "account" => "Account".into(),
        "course_section" => "CourseSection".into(),
        other => other.to_string(),
    }
}

fn to_snake(s: &str) -> &'static str {
    match s {
        "Course" => "course",
        "Group" => "group",
        "User" => "user",
        "Account" => "account",
        "CourseSection" => "course_section",
        _ => "context",
    }
}

// ============================================================================
// Planner Notes: index, show, create, update, destroy
// ============================================================================

pub async fn notes_index(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, notes_index_action).await
}

async fn notes_index_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let tz = resolve_planner_tz(&call, Some(me)).await?;
    let pool = call.ctx.app.db.default_pool();

    let raw_codes = ruby_array(&call.params, "context_codes");
    let course_filter = if !raw_codes.is_empty() {
        let mut cids = Vec::new();
        let my_code = format!("user_{me}");
        let mut include_null = false;
        for code in &raw_codes {
            if code == &my_code {
                include_null = true;
            } else if let Some(rest) = code.strip_prefix("course_") {
                if let Ok(cid) = parse_local_id(rest) {
                    cids.push(cid);
                }
            }
        }
        let accessible = if cids.is_empty() {
            vec![]
        } else {
            let existing: Vec<i64> = db::course_basic_info(pool, &cids)
                .await?
                .into_iter()
                .filter(|(_, _, _, _, _, ws)| ws != "deleted")
                .map(|(id, ..)| id)
                .collect();
            let scope = GroupScope {
                users: vec![UserId(me)],
                courses: existing.iter().copied().map(CourseId).collect(),
                ..GroupScope::default()
            };
            let mut perm = Perm::load(&call, &scope).await?;
            perm.ask(|p| {
                existing
                    .iter()
                    .copied()
                    .filter(|cid| p.grants(&p.facts.courses[&CourseId(*cid)], Some(UserId(me)), "read"))
                    .collect::<Vec<_>>()
            })
            .await?
        };
        Some((accessible, include_null))
    } else {
        None
    };

    let start_at = match parse_planner_date_in_tz("start_date", call.params.get("start_date"), None, false, &tz) {
        Ok(d) => d,
        Err(msg) => return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": msg })))),
    };
    let end_at = match parse_planner_date_in_tz("end_date", call.params.get("end_date"), None, true, &tz) {
        Ok(d) => d,
        Err(msg) => return Ok(call.error(ApiError::Json(StatusCode::BAD_REQUEST, json!({ "errors": msg })))),
    };

    let filter_ref = course_filter.as_ref().map(|(v, b)| (v.as_slice(), *b));
    let notes = db::list_planner_notes(pool, me, filter_ref, start_at, end_at).await?;
    let mut out = Vec::with_capacity(notes.len());
    for n in &notes {
        out.push(planner_note_json(n, &call.origin)?);
    }
    Ok(call.json(Value::Array(out)))
}

pub async fn notes_show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| notes_show_action(call, id)).await
}

async fn notes_show_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let id = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(note) = db::find_planner_note(pool, me, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    Ok(call.json(planner_note_json(&note, &call.origin)?))
}

pub async fn notes_create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, notes_create_action).await
}

async fn notes_create_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let tz = resolve_planner_tz(&call, Some(me)).await?;
    if call.params.get("linked_object_id").is_some() {
        return Err(Fallback("planner_note create with linked_object"));
    }
    let pool = call.ctx.app.db.default_pool();

    let course_id = match param_opt_str(&call, "course_id") {
        None => None,
        Some(s) if s.trim().is_empty() => None,
        Some(s) => {
            let cid = parse_local_id(&s)?;
            let Some((_, _, _, _, _, ws)) = db::course_basic_info(pool, &[cid]).await?.pop() else {
                return Ok(call.error(ApiError::NotFound));
            };
            if ws == "deleted" {
                return Ok(call.error(ApiError::NotFound));
            }
            let scope = GroupScope {
                users: vec![UserId(me)],
                courses: vec![CourseId(cid)],
                ..GroupScope::default()
            };
            let mut perm = Perm::load(&call, &scope).await?;
            let ok = perm
                .ask(|p| p.grants(&p.facts.courses[&CourseId(cid)], Some(UserId(me)), "read"))
                .await?;
            if !ok {
                return Ok(unauthorized(&call));
            }
            Some(cid)
        }
    };

    let title = param_opt_str(&call, "title").unwrap_or_default();
    let details = param_opt_str(&call, "details");
    let todo_raw = param_opt_str(&call, "todo_date");
    let todo_date = match parse_planner_date_in_tz("todo_date", todo_raw.as_deref(), None, false, &tz) {
        Ok(Some(dt)) => dt,
        _ => return Err(Fallback("planner_note validation error")),
    };
    if title.trim().is_empty() {
        return Err(Fallback("planner_note validation error"));
    }

    let now = call.ctx.clock.now_naive();
    let note = db::create_planner_note(
        pool,
        me,
        &title,
        details.as_deref(),
        course_id,
        todo_date,
        None,
        None,
        now,
    )
    .await?;
    Ok(call
        .enc
        .render(StatusCode::CREATED, planner_note_json(&note, &call.origin)?))
}

pub async fn notes_update(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| notes_update_action(call, id)).await
}

async fn notes_update_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let tz = resolve_planner_tz(&call, Some(me)).await?;
    let id = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(note) = db::find_planner_note(pool, me, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };

    let mut course_id = note.course_id;
    if has_param(&call, "course_id") {
        let new_cid_str = param_opt_str(&call, "course_id");
        let new_cid = match new_cid_str.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(s) => Some(parse_local_id(s)?),
            None => None,
        };
        if note.linked_object_id.is_some() && note.course_id != new_cid {
            return Ok(call.error(ApiError::Json(
                StatusCode::BAD_REQUEST,
                json!({ "message": "course_id cannot be changed for linked planner notes" }),
            )));
        }
        if let Some(cid) = new_cid {
            let Some((_, _, _, _, _, ws)) = db::course_basic_info(pool, &[cid]).await?.pop() else {
                return Ok(call.error(ApiError::NotFound));
            };
            if ws == "deleted" {
                return Ok(call.error(ApiError::NotFound));
            }
            let scope = GroupScope {
                users: vec![UserId(me)],
                courses: vec![CourseId(cid)],
                ..GroupScope::default()
            };
            let mut perm = Perm::load(&call, &scope).await?;
            let ok = perm
                .ask(|p| p.grants(&p.facts.courses[&CourseId(cid)], Some(UserId(me)), "read"))
                .await?;
            if !ok {
                return Ok(unauthorized(&call));
            }
        }
        course_id = new_cid;
    }

    let title = if has_param(&call, "title") {
        param_opt_str(&call, "title").unwrap_or_default()
    } else {
        note.title.clone().unwrap_or_default()
    };
    if title.trim().is_empty() {
        return Err(Fallback("planner_note validation error"));
    }
    let details = if has_param(&call, "details") {
        param_opt_str(&call, "details")
    } else {
        note.details.clone()
    };
    let todo_date = if has_param(&call, "todo_date") {
        let raw = param_opt_str(&call, "todo_date");
        match parse_planner_date_in_tz("todo_date", raw.as_deref(), None, false, &tz) {
            Ok(Some(dt)) => dt,
            _ => return Err(Fallback("planner_note validation error")),
        }
    } else {
        note.todo_date.ok_or(Fallback("planner_note missing todo_date"))?
    };

    let updated = db::update_planner_note(
        pool,
        id,
        &title,
        details.as_deref(),
        course_id,
        todo_date,
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(call.json(planner_note_json(&updated, &call.origin)?))
}

pub async fn notes_destroy(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| notes_destroy_action(call, id)).await
}

async fn notes_destroy_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let id = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    if db::find_planner_note(pool, me, id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let deleted = db::soft_delete_planner_note(pool, id, call.ctx.clock.now_naive()).await?;
    Ok(call.json(planner_note_json(&deleted, &call.origin)?))
}

// ============================================================================
// Planner Overrides: index, show, create, update, destroy
// ============================================================================

pub async fn overrides_index(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, overrides_index_action).await
}

async fn overrides_index_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let rows = db::list_planner_overrides(pool, me).await?;
    let Some(page) = Page::from_params(&call.params, rows.len()) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let mut out = Vec::new();
    for ov in page.slice(&rows) {
        let meta = db::resolve_plannable_for_override(pool, &ov.plannable_type, ov.plannable_id).await?;
        let (type_ov, assign_id) = meta
            .as_ref()
            .map(|m| (m.json_type_override.as_deref(), m.associated_assignment_id))
            .unwrap_or((None, None));
        out.push(planner_override_json(ov, type_ov, assign_id));
    }
    let base = format!("{}/api/v1/planner/overrides", call.origin);
    let link = page.link_header(&base, &call.params);
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

pub async fn overrides_show(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| overrides_show_action(call, id)).await
}

async fn overrides_show_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let id = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(ov) = db::find_planner_override(pool, me, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let meta = db::resolve_plannable_for_override(pool, &ov.plannable_type, ov.plannable_id).await?;
    let (type_ov, assign_id) = meta
        .as_ref()
        .map(|m| (m.json_type_override.as_deref(), m.associated_assignment_id))
        .unwrap_or((None, None));
    Ok(call.json(planner_override_json(&ov, type_ov, assign_id)))
}

pub async fn overrides_create(State(app): State<AppState>, req: Request) -> Response {
    api::serve_json(app, req, overrides_create_action).await
}

async fn overrides_create_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let Some(ptype_str) = param_opt_str(&call, "plannable_type") else {
        return Err(Fallback("missing plannable_type"));
    };
    let Some(ruby_class) = plannable_type_to_class(&ptype_str) else {
        return Err(Fallback("invalid plannable_type"));
    };
    let Some(pid_str) = param_opt_str(&call, "plannable_id") else {
        return Err(Fallback("missing plannable_id"));
    };
    let pid = parse_local_id(&pid_str)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(meta) = db::resolve_plannable_for_override(pool, ruby_class, pid).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if meta.has_module_tag {
        return Err(Fallback("planner_override sync_module_requirement_done"));
    }
    let marked_complete = value_to_bool(&call.params, "marked_complete");
    let dismissed = value_to_bool(&call.params, "dismissed");
    let now = call.ctx.clock.now_naive();
    match db::create_planner_override(
        pool,
        me,
        &meta.canonical_type,
        meta.canonical_id,
        marked_complete,
        dismissed,
        now,
    )
    .await
    {
        Ok(ov) => Ok(call.enc.render(
            StatusCode::CREATED,
            planner_override_json(&ov, meta.json_type_override.as_deref(), meta.associated_assignment_id),
        )),
        Err(canvas_db::Error::Database(e)) if e.is_unique_violation() => Err(Fallback("planner_override duplicate")),
        Err(e) => Err(e.into()),
    }
}

pub async fn overrides_update(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve_json(app, req, move |call| overrides_update_action(call, id)).await
}

async fn overrides_update_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let id = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(ov) = db::find_planner_override(pool, me, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let meta = db::resolve_plannable_for_override(pool, &ov.plannable_type, ov.plannable_id).await?;
    if meta.as_ref().is_some_and(|m| m.has_module_tag) {
        return Err(Fallback("planner_override sync_module_requirement_done"));
    }
    let marked_complete = value_to_bool(&call.params, "marked_complete");
    let dismissed = value_to_bool(&call.params, "dismissed");
    let updated = db::update_planner_override(pool, id, marked_complete, dismissed, call.ctx.clock.now_naive()).await?;
    let (type_ov, assign_id) = meta
        .as_ref()
        .map(|m| (m.json_type_override.as_deref(), m.associated_assignment_id))
        .unwrap_or((None, None));
    Ok(call.json(planner_override_json(&updated, type_ov, assign_id)))
}

pub async fn overrides_destroy(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    api::serve(app, req, move |call| overrides_destroy_action(call, id)).await
}

async fn overrides_destroy_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let id = parse_local_id(&raw_id)?;
    let pool = call.ctx.app.db.default_pool();
    let Some(ov) = db::find_planner_override(pool, me, id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let meta = db::resolve_plannable_for_override(pool, &ov.plannable_type, ov.plannable_id).await?;
    let deleted = db::soft_delete_planner_override(pool, id, call.ctx.clock.now_naive()).await?;
    let (type_ov, assign_id) = meta
        .as_ref()
        .map(|m| (m.json_type_override.as_deref(), m.associated_assignment_id))
        .unwrap_or((None, None));
    Ok(call.json(planner_override_json(&deleted, type_ov, assign_id)))
}

fn has_param(call: &Call, key: &str) -> bool {
    call.params.has(key)
}

fn param_opt_str(call: &Call, key: &str) -> Option<String> {
    call.params.get(key).map(str::to_string)
}
