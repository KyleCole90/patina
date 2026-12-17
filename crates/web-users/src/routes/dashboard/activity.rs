//! Activity stream, missing submissions, todo items/ignores, upcoming events, and history.

pub use canvas_web_core::routes::dashboard::activity::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use axum::extract::{Path, Request, State};
use base64::Engine as _;
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::calendar_rows::{self as cdb, CalendarEventQuery, DateFilter};
use canvas_db::dashboard_rows as db;
use canvas_db::dashboard_rows::{AssetUserAccessRow, PlannerOverrideRow};
use canvas_flags::{Env, Target};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::assignment::{AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::course::CourseArgs;
use canvas_serializers::{Need, Rows, View};
use chrono::{Duration, NaiveDateTime};
use serde_json::{Map, Value, json};

use super::{
    Outcome, Perm, decode_prefs_hash, fmt_time,
    read_all_nicknames, require_user, ruby_array, unauthorized, value_to_bool,
};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::routes::calendar::assignments_cal::{
    CwCalPerm, build_assignment_event_json, encryption_key, jwt_encryption_key,
};
use crate::routes::calendar::events_api::load_render_data;
use crate::routes::calendar::json::{EventJsonOpts, calendar_event_json};
use crate::routes::calendar::user_section_context_codes;

// ============================================================================
// Activity stream summary: courses#activity_stream_summary & users#activity_stream_summary
// ============================================================================

pub async fn course_stream_summary(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| course_stream_summary_action(call, course_id)).await
}

async fn course_stream_summary_action(call: Call, raw_cid: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let cid = super::api_find_course(&call, &raw_cid).await?;
    let pool = call.ctx.app.db.default_pool();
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
    let summary = build_stream_summary(pool, me, Some(("Course", cid)), None).await?;
    Ok(call.json(Value::Array(summary)))
}

pub async fn user_stream_summary(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, user_stream_summary_action).await
}

async fn user_stream_summary_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let scoped = with_stream_item_shards(&call, me).await?;
    let call = scoped.as_ref().unwrap_or(&call);
    let pool = call.ctx.app.db.default_pool();
    let active_courses = if value_to_bool(&call.params, "only_active_courses") {
        Some(db::participating_course_ids(pool, me).await?)
    } else {
        None
    };
    let summary = build_stream_summary(pool, me, None, active_courses.as_deref()).await?;
    Ok(call.json(Value::Array(summary)))
}

async fn build_stream_summary(
    pool: &canvas_db::PgPool,
    user_id: i64,
    context: Option<(&str, i64)>,
    only_active_courses: Option<&[i64]>,
) -> Result<Vec<Value>, Fallback> {
    let (rows, ann_rows) = db::stream_summary_counts(pool, user_id, context, only_active_courses).await?;

    let mut full: BTreeMap<(String, Option<String>, String), i64> = BTreeMap::new();
    for r in rows {
        *full
            .entry((r.asset_type, r.notification_category, r.workflow_state))
            .or_insert(0) += r.count;
    }
    for (wf_state, ann_count) in ann_rows {
        full.insert(("Announcement".into(), None, wf_state.clone()), ann_count);
        if let Some(dt_entry) = full.get_mut(&("DiscussionTopic".into(), None, wf_state)) {
            *dt_entry -= ann_count;
        }
    }

    let mut totals: BTreeMap<(String, Option<String>), i64> = BTreeMap::new();
    let mut unreads: BTreeMap<(String, Option<String>), i64> = BTreeMap::new();
    for ((atype, cat, wf), count) in full {
        let key = (atype, cat);
        if wf == "unread" {
            *unreads.entry(key.clone()).or_insert(0) += count;
        }
        *totals.entry(key).or_insert(0) += count;
    }

    let mut items: Vec<(String, Value)> = totals
        .into_iter()
        .map(|((atype, cat), count)| {
            let unread = unreads.get(&(atype.clone(), cat.clone())).copied().unwrap_or(0);
            let mut m = Map::new();
            m.insert("type".into(), json!(atype));
            m.insert("notification_category".into(), json!(cat));
            m.insert("count".into(), json!(count));
            m.insert("unread_count".into(), json!(unread));
            (atype, Value::Object(m))
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(items.into_iter().map(|(_, v)| v).collect())
}

// ============================================================================
// Activity stream list & hide actions
// ============================================================================

pub async fn user_activity_stream(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, user_activity_stream_action).await
}

async fn user_activity_stream_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let base = format!("{}/api/v1/users/self/activity_stream", call.origin);
    render_activity_stream(&call, me, None, &base).await
}

pub async fn ignore_stream_item(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| ignore_stream_item_action(call, id)).await
}

pub async fn ignore_stream_item_method_override(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let method = call.params.get("_method").map(str::to_ascii_lowercase);
        match method.as_deref() {
            Some("delete") => ignore_stream_item_action(call, id).await,
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
}

async fn ignore_stream_item_action(call: Call, raw_id: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    // `where(stream_item_id: Shard.relative_id_for(params[:id], ..))`: an id
    // that isn't integral is nil, and one past bigint matches no row
    let pool = call.ctx.app.db.default_pool();
    if let Ok(Some(sid)) = crate::api::find::find_id(&raw_id) {
        db::hide_stream_item(pool, me, sid).await?;
    }
    Ok(call.json(json!({ "hidden": true })))
}

pub async fn ignore_all_stream_items(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, ignore_all_stream_items_action).await
}

async fn ignore_all_stream_items_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    db::hide_all_stream_items(pool, me).await?;
    Ok(call.json(json!({ "hidden": true })))
}

// ============================================================================
// Missing submissions: GET /api/v1/users/:user_id/missing_submissions
// ============================================================================

pub async fn missing_submissions(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| missing_submissions_action(call, user_id)).await
}

async fn missing_submissions_action(call: Call, raw_uid: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let req_uid = super::api_find_user(&call, &raw_uid).await?;
    if db::user_prefs(pool, req_uid).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    if req_uid != me {
        let scope = GroupScope {
            users: vec![UserId(me), UserId(req_uid)],
            ..GroupScope::default()
        };
        let mut perm = Perm::load(&call, &scope).await?;
        let ok = perm
            .ask(|p| p.grants(&p.facts.users[&UserId(req_uid)], Some(UserId(me)), "read"))
            .await?;
        if !ok {
            return Ok(unauthorized(&call));
        }
    }

    let raw_cids = ruby_array(&call.params, "course_ids");
    let mut included_cids: Vec<i64> = Vec::new();
    for raw in &raw_cids {
        // `api_find_all` drops an id that matches no lookup (`course_ids[]=`)
        if let Some(cid) = crate::api::find::course_id(&call, raw).await? {
            included_cids.push(cid);
        }
    }
    if !included_cids.is_empty() {
        let existing: HashSet<i64> = db::course_basic_info(pool, &included_cids)
            .await?
            .into_iter()
            .filter(|(_, _, _, _, _, ws)| ws != "deleted")
            .map(|(id, ..)| id)
            .collect();
        included_cids.retain(|id| existing.contains(id));
    }

    let target_user = if let Some(obs_str) = call.params.get("observed_user_id") {
        if included_cids.is_empty() {
            return Ok(unauthorized(&call));
        }
        let obs_id = super::api_find_user(&call, obs_str).await?;
        if db::user_prefs(pool, obs_id).await?.is_none() {
            return Ok(call.error(ApiError::NotFound));
        }
        // `where(associated_user_id: params[:observed_user_id])` casts the raw param
        let valid_obs: HashSet<i64> = match crate::api::find::where_id(obs_str) {
            Some(obs) => db::observer_course_ids(pool, me, obs).await?.into_iter().collect(),
            None => HashSet::new(),
        };
        included_cids.retain(|id| valid_obs.contains(id));
        if included_cids.is_empty() {
            return Ok(unauthorized(&call));
        }
        obs_id
    } else {
        req_uid
    };

    let mut course_ids = db::participating_student_course_ids(pool, target_user).await?;
    if !included_cids.is_empty() {
        let inc_set: HashSet<i64> = included_cids.into_iter().collect();
        course_ids.retain(|id| inc_set.contains(id));
    }

    let filters = ruby_array(&call.params, "filter");
    let only_submittable = filters.iter().any(|s| s == "submittable");
    let only_current_gp = filters.iter().any(|s| s == "current_grading_period");

    let now = call.ctx.clock.now_naive();
    let current_gp_map = if only_current_gp {
        Some(db::current_grading_period_ids_for_courses(pool, &course_ids, now).await?)
    } else {
        None
    };
    let asg_ids = db::missing_submissions_assignment_ids_with_gp(
        pool,
        target_user,
        &course_ids,
        only_submittable,
        current_gp_map.as_ref(),
        now,
    )
    .await?;

    let Some(page) = Page::from_params(&call.params, asg_ids.len()) else {
        return Ok(call.error(ApiError::NotFound));
    };
    let base = format!("{}/api/v1/users/{raw_uid}/missing_submissions", call.origin);
    let link = page.link_header(&base, &call.params);
    let page_asg_ids = page.slice(&asg_ids);
    if page_asg_ids.is_empty() {
        return Ok(api::with_link(call.json(json!([])), &link));
    }

    let includes = ruby_array(&call.params, "include");
    let include_po = includes.iter().any(|s| s == "planner_overrides");
    let include_course = includes.iter().any(|s| s == "course");
    let domain_root = call.ctx.domain_root_account.id;

    let need = AssignmentNeed {
        assignments: page_asg_ids.to_vec(),
        viewer: Some(target_user),
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;

    let course_rows_opt = if include_course {
        let cids: Vec<i64> = page_asg_ids
            .iter()
            .filter_map(|aid| rows.assignments.get(aid).map(|a| a.context_id))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let cneed = Need {
            course_json: cids,
            viewer: Some(target_user),
            ..Need::default()
        };
        Some(Rows::load(pool, &cneed, domain_root).await?)
    } else {
        None
    };

    let overrides_map: HashMap<i64, PlannerOverrideRow> = if include_po {
        db::all_planner_overrides_for_user(pool, target_user)
            .await?
            .into_iter()
            .filter(|o| o.plannable_type == "Assignment")
            .map(|o| (o.plannable_id, o))
            .collect()
    } else {
        HashMap::new()
    };

    let (mut gscope, cw_scope) = rows.policy_scopes(Some(target_user), domain_root);
    if let Some(ref cr) = course_rows_opt {
        let cscope = cr.policy_scope(Some(target_user), domain_root);
        gscope.users.extend(cscope.users);
        gscope.accounts.extend(cscope.accounts);
        gscope.courses.extend(cscope.courses);
        gscope.enrollments.extend(cscope.enrollments);
        gscope.course_sections.extend(cscope.course_sections);
    }
    let mut perm = CwCalPerm::load(&call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    let out: Vec<Value> = perm
        .ask(|p| {
            let v = View {
                p,
                rows: &rows.base,
                viewer: Some(target_user),
                domain_root,
                origin: &call.origin,
            };
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let cv = course_rows_opt.as_ref().map(|cr| View {
                p,
                rows: cr,
                viewer: Some(target_user),
                domain_root,
                origin: &call.origin,
            });
            let mut list = Vec::with_capacity(page_asg_ids.len());
            for &aid in page_asg_ids {
                let mut aj = av
                    .assignment_json(&AssignmentArgs {
                        assignment: aid,
                        include_discussion_topic: true,
                        override_dates: true,
                        ..AssignmentArgs::default()
                    })
                    .map_err(Fallback::from)?;
                if include_po {
                    let po_val = overrides_map
                        .get(&aid)
                        .map(|ov| super::planner::planner_override_json(ov, None, Some(aid)))
                        .unwrap_or(Value::Null);
                    aj = insert_before_key(aj, "post_manually", "planner_override", po_val);
                }
                if include_course {
                    if let (Some(cv), Some(asg)) = (&cv, rows.assignments.get(&aid)) {
                        let cj = cv
                            .course_json(&CourseArgs {
                                course: asg.context_id,
                                includes: &[],
                                enrollments: None,
                                prefer_friendly_name: false,
                            })
                            .map_err(Fallback::from)?;
                        aj.insert("course".into(), Value::Object(cj));
                    }
                }
                list.push(Value::Object(aj));
            }
            Ok::<Vec<Value>, Fallback>(list)
        })
        .await??;

    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

fn insert_before_key(
    map: Map<String, Value>,
    anchor: &str,
    key: &str,
    val: Value,
) -> Map<String, Value> {
    let mut out = Map::with_capacity(map.len() + 1);
    let mut inserted = false;
    for (k, v) in map {
        if !inserted && k == anchor {
            out.insert(key.to_string(), val.clone());
            inserted = true;
        }
        out.insert(k, v);
    }
    if !inserted {
        out.insert(key.to_string(), val);
    }
    out
}

// ============================================================================
// Todo items, count, ignore_item, upcoming_events
// ============================================================================

pub async fn todo_items(State(app): State<AppState>, req: Request) -> Response {
    // `accepts_jsonapi?`, which `quiz_json` reads
    let jsonapi = req
        .headers()
        .get(axum::http::header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("application/vnd.api+json"));
    api::serve(app, req, move |call| todo_items_action(call, jsonapi)).await
}

async fn todo_items_action(call: Call, jsonapi: bool) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let base_url = format!("{}/api/v1/users/self/todo", call.origin);
    render_todo_items_with(&call, me, None, &base_url, true, jsonapi).await
}

pub async fn todo_item_count(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, todo_item_count_action).await
}

async fn todo_item_count_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();
    let site_admin = crate::site_admin::id(&call.ctx).await?;

    let grading_cids = manage_grades_course_ids(&call, me).await?;
    let student_cids = db::participating_student_course_ids(pool, me).await?;
    let cp_cids = checkpoint_enabled_courses(&call, site_admin, &student_cids).await?;

    let grading = db::submissions_needing_grading_count(pool, me, &grading_cids).await?;
    let sub_rows = db::todo_assignments_needing_submitting(
        pool,
        me,
        &student_cids,
        &cp_cids,
        false,
        now - Duration::days(28),
        now + Duration::days(7),
        now,
    )
    .await?;

    // Filter by differentiated assignment visibility
    let mut submitting = if sub_rows.is_empty() {
        0i64
    } else {
        let sub_ids: Vec<i64> = sub_rows.iter().map(|r| r.id).collect();
        let need = AssignmentNeed {
            assignments: sub_ids.clone(),
            viewer: Some(me),
            ..AssignmentNeed::default()
        };
        let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
        let (gscope, cw_scope) = rows.policy_scopes(Some(me), domain_root);
        let mut perm = CwCalPerm::load(&call, &gscope, &cw_scope).await?;
        let enc_key = encryption_key(&call)?.to_string();
        let jwt_key = jwt_encryption_key()?;
        perm.ask(|p| {
            let v = View {
                p,
                rows: &rows.base,
                viewer: Some(me),
                domain_root,
                origin: &call.origin,
            };
            let av = AssignmentView {
                view: &v,
                rows: &rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            sub_ids
                .iter()
                .filter(|aid| {
                    rows.assignments
                        .get(aid)
                        .is_some_and(|a| av.assignment_visible_to_user(a, Some(me)))
                })
                .count() as i64
        })
        .await?
    };

    let includes = ruby_array(&call.params, "include");
    if includes.iter().any(|s| s == "ungraded_quizzes") {
        submitting += db::ungraded_quizzes_needing_submitting_count(
            pool,
            me,
            &student_cids,
            now,
            now + Duration::days(7),
            now,
        )
        .await?;
    }

    Ok(call.json(json!({
        "needs_grading_count": grading,
        "assignments_needing_submitting": submitting,
    })))
}

pub async fn upcoming_events(State(app): State<AppState>, req: Request) -> Response {
    api::serve(app, req, upcoming_events_action).await
}

async fn upcoming_events_action(call: Call) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();
    let end_at = now + Duration::days(7);

    let (course_ids, group_ids) = db::user_cached_context_ids(pool, me).await?;
    let mut context_codes: Vec<String> = vec![format!("user_{me}")];
    context_codes.extend(course_ids.iter().map(|id| format!("course_{id}")));
    context_codes.extend(group_ids.iter().map(|id| format!("group_{id}")));

    let section_codes =
        user_section_context_codes(&call, me, &context_codes, false, false).await?;

    let user_asset = format!("user_{me}");
    let mut cal_events = cdb::list_calendar_events(
        pool,
        &CalendarEventQuery {
            user_asset: Some(&user_asset),
            context_codes: &context_codes,
            section_codes: &section_codes,
            date_filter: DateFilter::Between(now, end_at),
            important_dates: false,
            blackout_date: false,
        },
    )
    .await?;

    // Reject hidden events (events with non-deleted child events, except AG slots)
    if !cal_events.is_empty() {
        let ev_ids: Vec<i64> = cal_events.iter().map(|e| e.id).collect();
        let children = cdb::calendar_events_by_parent_ids(pool, &ev_ids).await?;
        let with_children: HashSet<i64> = children
            .into_iter()
            .filter_map(|c| c.parent_calendar_event_id)
            .collect();
        cal_events.retain(|e| {
            e.context_type == "AppointmentGroup" || !with_children.contains(&e.id)
        });
    }
    cal_events.truncate(20);

    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let cp_cids = checkpoint_enabled_courses(&call, site_admin, &course_ids).await?;
    let checkpoints = db::upcoming_assignment_ids(pool, &cp_cids, now, end_at, "SubAssignment").await?;
    let mut asg_ids = db::upcoming_assignment_ids(pool, &course_ids, now, end_at, "Assignment").await?;
    asg_ids.extend_from_slice(&checkpoints);

    if cal_events.is_empty() && asg_ids.is_empty() {
        return Ok(call.json(json!([])));
    }

    enum UpcomingEntry {
        Cal(usize, Option<crate::time_parse::WideTime>, String),
        Asg(i64, Option<crate::time_parse::WideTime>, String),
    }

    let mut entries: Vec<UpcomingEntry> = Vec::new();
    for (idx, ev) in cal_events.iter().enumerate() {
        entries.push(UpcomingEntry::Cal(idx, ev.start_at, ev.title.clone().unwrap_or_default()));
    }

    let mut asg_rows_opt: Option<AssignmentRows> = None;
    let mut courses_map: HashMap<i64, cdb::CourseCalRow> = HashMap::new();
    let mut nicknames: HashMap<i64, String> = HashMap::new();
    let mut pr_courses: HashSet<i64> = HashSet::new();

    if !asg_ids.is_empty() {
        // sub_assignment_event_json embeds the parent but the parent
        // itself need not have a due date in the selected week.
        let mut assignments = asg_ids.clone();
        if !checkpoints.is_empty() {
            let subs = canvas_db::serializer_assignment_rows::assignments(pool, &checkpoints).await?;
            assignments.extend(subs.iter().filter_map(|sub| sub.parent_assignment_id));
            assignments.sort_unstable();
            assignments.dedup();
        }
        let need = AssignmentNeed {
            assignments,
            viewer: Some(me),
            include_needs_grading: true,
            ..AssignmentNeed::default()
        };
        let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
        let (gscope, cw_scope) = rows.policy_scopes(Some(me), domain_root);
        let mut perm = CwCalPerm::load(&call, &gscope, &cw_scope).await?;
        let enc_key = encryption_key(&call)?.to_string();
        let jwt_key = jwt_encryption_key()?;

        let course_set: HashSet<i64> = course_ids.iter().copied().collect();
        let selected_asgs: Vec<(i64, Option<crate::time_parse::WideTime>, String)> = perm
            .ask(|p| {
                let v = View {
                    p,
                    rows: &rows.base,
                    viewer: Some(me),
                    domain_root,
                    origin: &call.origin,
                };
                let av = AssignmentView {
                    view: &v,
                    rows: &rows,
                    encryption_key: &enc_key,
                    jwt_key,
                };
                let mut picked = Vec::new();
                for &aid in &asg_ids {
                    let Some(a) = rows.assignments.get(&aid) else {
                        continue;
                    };
                    if !course_set.contains(&a.context_id) {
                        continue;
                    }
                    if !av.assignment_visible_to_user(a, Some(me)) {
                        continue;
                    }
                    let Some(due) = upcoming_due(&av, a, me, now, end_at)? else {
                        continue;
                    };
                    picked.push((aid, Some(due), a.title.clone().unwrap_or_default()));
                }
                Ok::<_, Fallback>(picked)
            })
            .await??;

        for (aid, due, key) in selected_asgs {
            entries.push(UpcomingEntry::Asg(aid, due.map(Into::into), key));
        }

        let flag_env = Env {
            pool,
            registry: &call.ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(domain_root),
            local: call.ctx.app.test_mode,
        };
        for c in cdb::courses_by_ids(pool, &course_ids).await? {
            if let Some(target) =
                Target::load(&flag_env, canvas_db::feature_flags::ContextRef::Course(c.id)).await?
            {
                if flag_env
                    .feature_enabled(&target, "peer_review_allocation_and_grading")
                    .await?
                {
                    pr_courses.insert(c.id);
                }
            }
            courses_map.insert(c.id, c);
        }
        if let Some(urow) = db::user_prefs(pool, me).await? {
            let prefs = decode_prefs_hash(urow.preferences.as_deref())?;
            nicknames = read_all_nicknames(pool, me, &prefs).await?;
        }
        asg_rows_opt = Some(rows);
    }

    // `Canvas::ICU.collation_key(title)` as dense ranks (Postgres's ICU
    // collation for a title the in-memory table can't key)
    let titles: Vec<String> = entries
        .iter()
        .map(|e| match e {
            UpcomingEntry::Cal(_, _, t) | UpcomingEntry::Asg(_, _, t) => t.clone(),
        })
        .collect();
    let ranks = crate::routes::calendar::icu_ranks(pool, &titles).await?;
    let sort_key = |i: usize| match &entries[i] {
        UpcomingEntry::Cal(_, dt, _) | UpcomingEntry::Asg(_, dt, _) => (dt.is_none(), *dt, ranks[i]),
    };
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&i| sort_key(i));
    let mut slots: Vec<Option<UpcomingEntry>> = entries.into_iter().map(Some).collect();
    let mut entries: Vec<UpcomingEntry> = order.into_iter().filter_map(|i| slots[i].take()).collect();
    entries.truncate(20);

    // Pre-render calendar events if any remain in top 20
    let mut cal_json_map: HashMap<usize, Value> = HashMap::new();
    let cal_indices: Vec<usize> = entries
        .iter()
        .filter_map(|e| match e {
            UpcomingEntry::Cal(idx, ..) => Some(*idx),
            _ => None,
        })
        .collect();
    if !cal_indices.is_empty() {
        let chosen_events: Vec<_> = cal_indices.iter().map(|&i| cal_events[i].clone()).collect();
        let default_includes = vec!["child_events".to_string()];
        let (data, mut cperm) =
            load_render_data(&call, &chosen_events, &[], Some(me), &default_includes).await?;
        let rendered = cperm
            .ask(|p| {
                chosen_events
                    .iter()
                    .map(|ev| {
                        calendar_event_json(
                            ev,
                            &data,
                            p,
                            Some(me),
                            domain_root,
                            &call.origin,
                            &EventJsonOpts {
                                includes: &default_includes,
                                excludes: &[],
                                ..EventJsonOpts::default()
                            },
                        )
                    })
                    .collect::<Result<Vec<_>, Fallback>>()
            })
            .await??;
        for (idx, val) in cal_indices.into_iter().zip(rendered.into_iter()) {
            cal_json_map.insert(idx, val);
        }
    }

    // Pre-render assignments if any remain in top 20
    let mut asg_json_map: HashMap<i64, Value> = HashMap::new();
    let chosen_aids: Vec<i64> = entries
        .iter()
        .filter_map(|e| match e {
            UpcomingEntry::Asg(aid, ..) => Some(*aid),
            _ => None,
        })
        .collect();
    if !chosen_aids.is_empty() {
        let rows = asg_rows_opt.as_ref().unwrap();
        let mut asg_rewritten_descs: HashMap<i64, Result<String, Fallback>> = HashMap::new();
        for &aid in &chosen_aids {
            if let Some(a) = rows.assignments.get(&aid) {
                if let Some(desc) = a.description.as_deref() {
                    if crate::routes::calendar::needs_api_user_content(&call, desc) {
                        let loc = format!("assignment_{}", a.id);
                        let res = crate::routes::calendar::rewrite_api_user_content(
                            &call,
                            desc,
                            "Course",
                            a.context_id,
                            Some(("courses", a.context_id)),
                            Some(&loc),
                            Some(me),
                            false,
                        )
                        .await;
                        asg_rewritten_descs.insert(a.id, res);
                    }
                }
            }
        }
        let (gscope, cw_scope) = rows.policy_scopes(Some(me), domain_root);
        let mut perm = CwCalPerm::load(&call, &gscope, &cw_scope).await?;
        let enc_key = encryption_key(&call)?.to_string();
        let jwt_key = jwt_encryption_key()?;
        let rendered = perm
            .ask(|p| {
                let v = View {
                    p,
                    rows: &rows.base,
                    viewer: Some(me),
                    domain_root,
                    origin: &call.origin,
                };
                let av = AssignmentView {
                    view: &v,
                    rows,
                    encryption_key: &enc_key,
                    jwt_key,
                };
                let mut map = HashMap::new();
                for &aid in &chosen_aids {
                    let a = &rows.assignments[&aid];
                    let overrides = av.overrides_for_viewer(aid, me).unwrap_or_default();
                    let applied: Vec<_> = overrides.into_iter().take_while(|o| !o.unassign_item).collect();
                    let mut effective = crate::routes::calendar::assignments_cal::apply_overrides_to_assignment(a, &applied);
                    (effective.unlock_at, effective.lock_at, effective.due_at) = av.overridden_dates_for(a, Some(me));
                    let applied: Vec<_> = applied.into_iter().cloned().collect();
                    let course = courses_map.get(&a.context_id);
                    let val = if a.kind == "SubAssignment" {
                        crate::routes::calendar::assignments_cal::build_sub_assignment_event_json(
                            &av, &effective, &applied, course, &nicknames, None, None, &[],
                            &call.origin, Some(&asg_rewritten_descs),
                        )?
                    } else {
                        build_assignment_event_json(
                            &av, &effective, &applied, course, &nicknames, None, None,
                            pr_courses.contains(&a.context_id), &[], &call.origin, Some(&asg_rewritten_descs),
                        )?
                    };
                    map.insert(aid, val);
                }
                Ok::<_, Fallback>(map)
            })
            .await??;
        asg_json_map = rendered;
    }

    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        match e {
            UpcomingEntry::Cal(idx, ..) => {
                if let Some(v) = cal_json_map.remove(&idx) {
                    out.push(v);
                }
            }
            UpcomingEntry::Asg(aid, ..) => {
                if let Some(v) = asg_json_map.remove(&aid) {
                    out.push(v);
                }
            }
        }
    }
    Ok(call.json(Value::Array(out)))
}

pub async fn ignore_item(
    State(app): State<AppState>,
    Path((asset_string, purpose)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| ignore_item_action(call, asset_string, purpose)).await
}

pub async fn ignore_item_method_override(
    State(app): State<AppState>,
    Path((asset_string, purpose)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| async move {
        let method = call.params.get("_method").map(str::to_ascii_lowercase);
        match method.as_deref() {
            Some("delete") => ignore_item_action(call, asset_string, purpose).await,
            _ => Err(Fallback::method_override_or_no_route(method.as_deref())),
        }
    })
    .await
}

async fn ignore_item_action(call: Call, asset_string: String, purpose: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    if !matches!(purpose.as_str(), "grading" | "submitting" | "reviewing" | "moderation") {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "ignored": false }),
        )));
    }
    // `find_by_asset_string(params[:asset_string], [...])`: nil (and
    // `nil.ignores`) for another class or an id no row has
    let (class, id) = super::parse_asset_string(&asset_string);
    let asset_type = match class.as_str() {
        "Assignment" => "Assignment",
        "AssessmentRequest" => "AssessmentRequest",
        "Quizzes::Quiz" => "Quizzes::Quiz",
        "SubAssignment" => "SubAssignment",
        "PeerReviewSubAssignment" => "PeerReviewSubAssignment",
        _ => return Err(Fallback::nil_method("ignores")),
    };
    let aid = super::asset_id(id.ok_or_else(|| Fallback::nil_method("ignores"))?)?;
    let pool = call.ctx.app.db.default_pool();
    if !db::asset_exists_for_ignore(pool, asset_type, aid).await? {
        return Err(Fallback::nil_method("ignores"));
    }
    let permanent = call.params.get("permanent") == Some("1");
    let now = call.ctx.clock.now_naive();
    db::upsert_ignore(pool, me, asset_type, aid, &purpose, permanent, now).await?;
    db::touch_user(pool, me, now).await?;
    Ok(call.json(json!({ "ignored": true })))
}

// ============================================================================
// History: GET /api/v1/users/:user_id/history
// ============================================================================

pub async fn history_index(
    State(app): State<AppState>,
    Path(user_id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| history_index_action(call, user_id)).await
}

async fn history_index_action(call: Call, raw_uid: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(id) => id,
        Err(res) => return Ok(res),
    };
    let pool = call.ctx.app.db.default_pool();
    let target_id = super::api_find_user(&call, &raw_uid).await?;
    if db::user_prefs(pool, target_id).await?.is_none() {
        return Ok(call.error(ApiError::NotFound));
    }
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let ok = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "read"))
        .await?;
    if !ok {
        return Ok(unauthorized(&call));
    }

    let per_page = 100_i64;
    let oldest = call.ctx.clock.now_naive() - Duration::days(21);
    let base = format!("{}/api/v1/users/{target_id}/history", call.origin);
    let (pvs, link) = if canvas_db::audit_rows::page_views_pv4(pool).await? {
        let result = crate::routes::page_views::pv4::fetch(
            &call, target_id, None, Some(oldest.into()), None, per_page, call.params.get("page"),
        ).await?;
        let batch = match result {
            Ok(batch) => batch,
            Err(res) => return Ok(res),
        };
        let link = batch.links(&call, &base, per_page);
        let views = batch.rows.into_iter().map(|r| db::HistoryPageViewRow {
            url: r.url, created_at: r.created_at, interaction_seconds: r.interaction_seconds,
            asset_user_access_id: r.asset_user_access_id, real_user_id: r.real_user_id,
        }).collect();
        (views, link)
    } else {
        let current_page = match call.params.get("page") {
            None | Some("") => 1_i64,
            Some(p) => {
                let n = crate::api::paginate::ruby_to_i(p);
                if n < 1 {
                    return Ok(call.error(ApiError::NotFound));
                }
                n
            }
        };
        let offset = (current_page - 1).saturating_mul(per_page);
        let mut pvs = db::history_page_views(pool, target_id, oldest, per_page + 1, offset).await?;
        let has_next = pvs.len() > per_page as usize;
        pvs.truncate(per_page as usize);

        let query = call
            .params
            .to_query(&["page", "per_page", "access_token", "api_key"]);
        let prefix = if query.is_empty() {
            format!("{base}?")
        } else {
            format!("{base}?{query}&")
        };
        let mut links = vec![format!("<{prefix}page={current_page}&per_page={per_page}>; rel=\"current\"")];
        if has_next {
            links.push(format!("<{prefix}page={}&per_page={per_page}>; rel=\"next\"", current_page + 1));
        }
        if current_page > 1 {
            links.push(format!("<{prefix}page={}&per_page={per_page}>; rel=\"prev\"", current_page - 1));
        }
        links.push(format!("<{prefix}page=1&per_page={per_page}>; rel=\"first\""));
        if !has_next {
            links.push(format!("<{prefix}page={current_page}&per_page={per_page}>; rel=\"last\""));
        }
        let link = links.join(",");

        (pvs, link)
    };

    let filtered: Vec<_> = pvs
        .into_iter()
        .filter(|pv| {
            pv.asset_user_access_id.is_some()
                && pv.real_user_id.is_none()
                && pv.url.as_deref().is_some_and(include_history_url)
        })
        .collect();

    let aua_ids: Vec<i64> = filtered
        .iter()
        .filter_map(|pv| pv.asset_user_access_id)
        .collect();
    let auas: HashMap<i64, AssetUserAccessRow> = db::asset_user_accesses_by_ids(pool, &aua_ids)
        .await?
        .into_iter()
        .map(|a| (a.id, a))
        .collect();

    // Preload context names + user nicknames.
    let mut cids = Vec::new();
    let mut gids = Vec::new();
    let mut aids = Vec::new();
    let mut uids = Vec::new();
    for aua in auas.values() {
        match (aua.context_type.as_deref(), aua.context_id) {
            (Some("Course"), Some(id)) => cids.push(id),
            (Some("Group"), Some(id)) => gids.push(id),
            (Some("Account"), Some(id)) => aids.push(id),
            (Some("User"), Some(id)) => uids.push(id),
            _ => {}
        }
    }
    let cnames: HashMap<i64, Option<String>> = db::course_names(pool, &cids).await?.into_iter().collect();
    let gnames: HashMap<i64, Option<String>> = db::group_names(pool, &gids).await?.into_iter().collect();
    let anames: HashMap<i64, Option<String>> = db::account_names(pool, &aids).await?.into_iter().collect();
    let unames: HashMap<i64, Option<String>> = db::user_names(pool, &uids).await?.into_iter().collect();

    let viewer_row = db::user_prefs(pool, me).await?.ok_or(Fallback::NOT_FOUND)?;
    let viewer_prefs = decode_prefs_hash(viewer_row.preferences.as_deref())?;
    let nicks = read_all_nicknames(pool, me, &viewer_prefs).await?;

    let mut repairs = Vec::new();
    let mut out = Vec::new();
    for pv in &filtered {
        let Some(aua_id) = pv.asset_user_access_id else { continue };
        let Some(aua) = auas.get(&aua_id) else { continue };

        let url_raw = pv.url.as_deref().unwrap_or("");
        let visited_url = if aua.asset_category.as_deref() == Some("files") && url_raw.contains("verifier") {
            strip_verifier_param(url_raw)
        } else {
            url_raw.to_string()
        };

        let (icon, readable_cat) = aua_icon_and_category(aua.asset_category.as_deref());
        let readable_name = aua_readable_name(aua, pool, &mut repairs).await?;
        let context_name = match (aua.context_type.as_deref(), aua.context_id) {
            (Some("Course"), Some(cid)) => nicks
                .get(&cid)
                .cloned()
                .or_else(|| cnames.get(&cid).cloned().flatten()),
            (Some("Group"), Some(gid)) => gnames.get(&gid).cloned().flatten(),
            (Some("Account"), Some(aid)) => anames.get(&aid).cloned().flatten(),
            (Some("User"), Some(uid)) => unames.get(&uid).cloned().flatten(),
            _ => None,
        };

        let mut m = Map::new();
        m.insert("asset_code".into(), json!(aua.asset_code));
        m.insert("context_type".into(), json!(aua.context_type));
        m.insert("context_id".into(), json!(aua.context_id));
        m.insert("visited_at".into(), json!(fmt_time(pv.created_at)));
        m.insert("visited_url".into(), json!(visited_url));
        m.insert("interaction_seconds".into(), json!(pv.interaction_seconds));
        m.insert("asset_icon".into(), json!(icon));
        m.insert("asset_readable_category".into(), json!(readable_cat));
        m.insert("asset_name".into(), json!(readable_name));
        m.insert("context_name".into(), json!(context_name));
        out.push(Value::Object(m));
    }

    if !repairs.is_empty() {
        db::repair_history_labels(pool, &repairs, call.ctx.clock.now_naive()).await.map_err(api::raised::db_err)?;
    }
    Ok(api::with_link(call.json(Value::Array(out)), &link))
}

fn include_history_url(raw: &str) -> bool {
    // Reject strings Ruby's URI.parse rejects (whitespace, control chars, invalid URI chars).
    if raw.bytes().any(|b| {
        b <= 0x20 || b >= 0x7f || matches!(b, b'<' | b'>' | b'"' | b'{' | b'}' | b'|' | b'\\' | b'^' | b'`')
    }) {
        return false;
    }
    // Extract path component from URL (absolute or relative).
    let path = if let Some(rest) = raw.strip_prefix("http://").or_else(|| raw.strip_prefix("https://")) {
        match rest.find('/') {
            Some(i) => &rest[i..],
            None => "/",
        }
    } else {
        raw
    };
    let path = path.split('?').next().unwrap_or(path);
    if path.starts_with("/api/v1/") {
        return false;
    }
    // Check `/files/\d+/download`
    if let Some(pos) = path.find("/files/") {
        let after = &path[pos + 7..];
        let digits = after.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0 && after[digits..].starts_with("/download") {
            return false;
        }
    }
    true
}

fn strip_verifier_param(raw: &str) -> String {
    let Some((base, q)) = raw.split_once('?') else {
        return raw.to_string();
    };
    let (query, frag) = match q.split_once('#') {
        Some((q, f)) => (q, Some(f)),
        None => (q, None),
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let k = pair.split('=').next().unwrap_or("");
            k != "verifier"
        })
        .collect();
    let mut res = base.to_string();
    if !kept.is_empty() {
        res.push('?');
        res.push_str(&kept.join("&"));
    }
    if let Some(f) = frag {
        res.push('#');
        res.push_str(f);
    }
    res
}

fn aua_icon_and_category(cat: Option<&str>) -> (&'static str, &'static str) {
    match cat {
        Some("announcements") => ("icon-announcement", "Announcement"),
        Some("assignments") => ("icon-assignment", "Assignment"),
        Some("calendar") => ("icon-calendar-month", "Calendar"),
        Some("collaborations") => ("icon-document", "Collaboration"),
        Some("conferences") => ("icon-group", "Conference"),
        Some("external_tools") => ("icon-link", "App"),
        Some("files") => ("icon-download", "File"),
        Some("grades") => ("icon-gradebook", "Grades"),
        Some("home") => ("icon-home", "Home"),
        Some("inbox") => ("icon-message", "Inbox"),
        Some("modules") => ("icon-module", "Module"),
        Some("outcomes") => ("icon-outcomes", "Outcome"),
        Some("pages") => ("icon-document", "Page"),
        Some("quizzes") => ("icon-quiz", "Quiz"),
        Some("roster") => ("icon-user", "People"),
        Some("syllabus") => ("icon-syllabus", "Syllabus"),
        Some("topics") => ("icon-discussion", "Discussion"),
        Some("wiki") => ("icon-document", "Page"),
        _ => ("icon-question", ""),
    }
}

async fn aua_readable_name(
    aua: &AssetUserAccessRow, pool: &canvas_db::PgPool, repairs: &mut Vec<(i64, Option<String>)>,
) -> Result<String, Fallback> {
    let code = aua.asset_code.as_deref().unwrap_or("");
    if let Some((prefix, rest)) = code.split_once(':') {
        if rest.starts_with("course_") && rest[7..].bytes().all(|b| b.is_ascii_digit()) && rest.len() > 7 {
            let label = match prefix {
                "announcements" => "Course Announcements",
                "assignments" => "Course Assignments",
                "calendar_feed" => "Course Calendar",
                "collaborations" => "Course Collaborations",
                "conferences" => "Course Conferences",
                "files" => "Course Files",
                "grades" => "Course Grades",
                "home" => "Course Home",
                "modules" => "Course Modules",
                "outcomes" => "Course Outcomes",
                "pages" => "Course Pages",
                "quizzes" => "Course Quizzes",
                "roster" => "Course People",
                "speed_grader" => "SpeedGrader",
                "syllabus" => "Course Syllabus",
                "topics" => "Course Discussions",
                other => return Ok(format!("Course {}", titleize(other))),
            };
            return Ok(label.to_string());
        }
        if let Some(gid_str) = rest.strip_prefix("group_") {
            if let Ok(gid) = gid_str.parse::<i64>() {
                if !db::group_names(pool, &[gid]).await?.is_empty() {
                    let label = match prefix {
                        "announcements" => "Group Announcements",
                        "calendar_feed" => "Group Calendar",
                        "collaborations" => "Group Collaborations",
                        "conferences" => "Group Conferences",
                        "files" => "Group Files",
                        "home" => "Group Home",
                        "pages" => "Group Pages",
                        "roster" => "Group People",
                        "topics" => "Group Discussions",
                        other => return Ok(format!("Group {}", titleize(other))),
                    };
                    return Ok(label.to_string());
                }
            }
        }
        if rest.starts_with("user_") && rest[5..].bytes().all(|b| b.is_ascii_digit()) && rest.len() > 5 {
            if prefix == "files" {
                return Ok("User Files".into());
            }
        }
    }
    let mut label = aua.display_name.clone();
    if label.is_some() && label == aua.asset_code {
        label = db::history_asset_name(pool, aua).await?;
        if label != aua.asset_code {
            repairs.push((aua.id, label.clone()));
        }
    }
    let dn = label.as_deref().unwrap_or("");
    let prefix = format!("{code} - ");
    Ok(dn.replace(&prefix, ""))
}

fn titleize(s: &str) -> String {
    s.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                None => String::new(),
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
