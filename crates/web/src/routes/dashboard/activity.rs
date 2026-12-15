//! Activity stream, missing submissions, todo items/ignores, upcoming events, and history.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use axum::extract::{Path, Request, State};
use base64::Engine as _;
use axum::http::StatusCode;
use axum::response::Response;
use canvas_db::calendar_rows::{self as cdb, CalendarEventQuery, DateFilter};
use canvas_db::dashboard_rows::{self as db, AssetUserAccessRow, PlannerOverrideRow, TodoAssignmentRow};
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

fn stream_text_needs_rewrite(text: Option<&str>) -> bool {
    let Some(s) = text else { return false };
    let lower = s.to_ascii_lowercase();
    lower.contains("<a")
        || lower.contains("<img")
        || lower.contains("<iframe")
        || lower.contains("<object")
        || lower.contains("<embed")
        || lower.contains("/files/")
        || lower.contains("/courses/")
        || lower.contains("/groups/")
        || lower.contains("/users/")
        || lower.contains("media_objects")
        || lower.contains("instructure_file_link")
        || lower.contains("data-api-endpoint")
        || lower.contains("equation_image")
        || lower.contains("external_tools")
        || lower.contains("$canvas_")
}

fn yaml_time_to_iso8601(v: &canvas_core::yaml::Value) -> Option<String> {
    use canvas_core::yaml::Value as YV;
    match v {
        YV::Time(t) | YV::DateTime(t) => {
            let naive = chrono::NaiveDate::from_ymd_opt(t.year, u32::from(t.month), u32::from(t.day))?
                .and_hms_opt(u32::from(t.hour), u32::from(t.min), u32::from(t.sec))?;
            let utc = if t.utc || t.utc_offset == 0 {
                naive
            } else {
                naive - Duration::seconds(i64::from(t.utc_offset))
            };
            Some(utc.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        }
        YV::Object { ivars, .. } => ivars.iter().find_map(|(k, v)| match k {
            YV::Str(s) | YV::Symbol(s) if s == "utc" || s == "time" => yaml_time_to_iso8601(v),
            _ => None,
        }),
        YV::Str(s) => Some(s.clone()),
        _ => None,
    }
}

fn yaml_str_or_null(v: Option<&canvas_core::yaml::Value>) -> Value {
    match v {
        Some(canvas_core::yaml::Value::Str(s)) => Value::String(s.clone()),
        _ => Value::Null,
    }
}

/// The context and asset a topic stream item links to, raising as
/// `stream_item_json` does on rows only direct SQL makes: `stream_item.context`
/// loads the polymorphic class (a NameError for an unknown one) and is nil
/// without a type, an id or a row, which `api_user_content` calls `shard` on;
/// only courses and groups have a `*_discussion_topic_url` helper; a nil
/// asset id can't build the route.
async fn topic_item_route<'r>(
    pool: &canvas_db::PgPool,
    context: Option<(&str, i64)>,
    r: &'r db::StreamItemPageRow,
    data_type: &str,
) -> Result<(&'r str, &'static str, i64, i64), Fallback> {
    let ct_name = r.context_type.as_deref().unwrap_or("");
    let table = context_table(ct_name)?;
    let cid = match (table, r.context_id) {
        (Some(table), Some(cid)) if db::context_row_exists(pool, table, cid).await? => cid,
        _ => return Err(Fallback::nil_method("shard")),
    };
    let (helper, controller) = if data_type == "DiscussionTopic" {
        ("discussion_topic_url", "discussion_topics")
    } else {
        ("announcement_url", "announcements")
    };
    let ct = match ct_name {
        "Course" => "courses",
        "Group" => "groups",
        _ => {
            let api = match context {
                Some(("Course", _)) => "CoursesController",
                Some(("Group", _)) => "GroupsController",
                _ => "UsersController",
            };
            let prefix = crate::inflector::underscore(ct_name);
            return Err(Fallback::raised("NoMethodError", format!("undefined method '{prefix}_{helper}' for an instance of {api}")));
        }
    };
    let Some(aid) = r.asset_id else {
        let key = if ct == "courses" { "course_id" } else { "group_id" };
        return Err(Fallback::raised(
            "ActionController::UrlGenerationError",
            format!("No route matches {{action: \"show\", controller: \"{controller}\", {key}: \"{cid}\", id: nil}}, missing required keys: [:id]"),
        ));
    };
    Ok((ct_name, ct, cid, aid))
}

/// The table of a stream item's polymorphic `context_type` (`None` for no
/// type), raising the `NameError` loading an unknown class does.
pub(super) fn context_table(ct_name: &str) -> Result<Option<&'static str>, Fallback> {
    Ok(match ct_name {
        "" => None,
        "Course" => Some("courses"),
        "Group" => Some("groups"),
        "Account" => Some("accounts"),
        "User" => Some("users"),
        "Assignment" => Some("assignments"),
        "AssignmentOverride" => Some("assignment_overrides"),
        t if is_constant_path(t) => {
            return Err(Fallback::raised("NameError", format!("uninitialized constant {t}")));
        }
        t => return Err(Fallback::raised("NameError", format!("wrong constant name {t}"))),
    })
}

/// `String#constantize` reads `Foo` or `Foo::Bar`; anything else is a
/// "wrong constant name".
pub(super) fn is_constant_path(name: &str) -> bool {
    name.strip_prefix("::").unwrap_or(name).split("::").all(|part| {
        part.starts_with(|c: char| c.is_ascii_uppercase()) && part.chars().all(|c| c.is_alphanumeric() || c == '_')
    })
}

fn context_plural_path(ct: &str) -> Option<&'static str> {
    match ct {
        "Course" => Some("courses"),
        "Group" => Some("groups"),
        "Account" => Some("accounts"),
        "User" => Some("users"),
        _ => None,
    }
}

/// How Rails quotes `params[:submission_user_id]` into
/// `submissions.user_id=?`: a list is its items joined by commas, which is
/// a syntax error past one item, and a hash can't be quoted.
fn submission_user_sql(raw: &crate::api::Param) -> Result<Option<(String, db::LiteralCast)>, Fallback> {
    use crate::api::Param;
    Ok(match raw {
        Param::Str(s) => Some((s.clone(), db::LiteralCast::Bigint)),
        Param::Num(n) => Some((n.clone(), db::LiteralCast::Numeric)),
        Param::Bool(b) => Some((b.to_string(), db::LiteralCast::Boolean)),
        Param::Null => None,
        Param::List(items) => match items.as_slice() {
            [] => None,
            [one @ (Param::Str(_) | Param::Num(_) | Param::Bool(_) | Param::Null)] => return submission_user_sql(one),
            _ => {
                return Err(Fallback::raised(
                    "ActiveRecord::StatementInvalid",
                    "PG::SyntaxError: ERROR:  syntax error at or near \",\"".into(),
                ));
            }
        },
        Param::Hash(_) => {
            return Err(Fallback::raised("TypeError", "can't quote ActionController::Parameters".into()));
        }
    })
}

pub(crate) async fn render_activity_stream(
    call: &Call,
    me: i64,
    context: Option<(&str, i64)>,
    paginate_base: &str,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    // the course and group endpoints pass only `contexts:`; the filters are
    // `UsersController#activity_stream`'s
    let user_endpoint = context.is_none();

    // Parse context_code if user-level endpoint received one; unknown/invalid codes resolve to nil in Rails
    let parsed_ctx_owner: Option<(String, i64)>;
    let eff_context: Option<(&str, i64)> = if context.is_some() {
        context
    } else if let Some(cc) = call.params.get("context_code") {
        let parsed = cc.split_once('_').and_then(|(prefix, raw_id)| {
            let ct = match prefix {
                "course" => "Course",
                "group" => "Group",
                "account" => "Account",
                "user" => "User",
                _ => return None,
            };
            raw_id.parse::<i64>().ok().filter(|&id| id > 0).map(|id| (ct.to_string(), id))
        });
        parsed_ctx_owner = parsed;
        parsed_ctx_owner.as_ref().map(|(s, id)| (s.as_str(), *id))
    } else {
        None
    };

    // Parse asset_type (scalar or array)
    let asset_types: Option<Vec<String>> = {
        let arr = ruby_array(&call.params, "asset_type");
        if user_endpoint && !arr.is_empty() {
            Some(arr)
        } else {
            None
        }
    };

    // Parse notification_categories (array only, matching Rails `opts[:notification_categories].is_a?(Array)`)
    let notif_cats: Option<(Vec<String>, bool)> = if !user_endpoint || call.params.get("notification_categories").is_some() {
        // Non-array scalar ignored by Rails (`is_a?(Array)` is false)
        None
    } else {
        let arr = call.params.list("notification_categories");
        if !arr.is_empty() {
            let mut vals = Vec::new();
            let mut has_null = false;
            for c in arr {
                if c == "null" {
                    has_null = true;
                } else {
                    vals.push(c.to_string());
                }
            }
            Some((vals, has_null))
        } else {
            None
        }
    };

    let active_courses = if eff_context.is_none() && value_to_bool(&call.params, "only_active_courses") {
        Some(db::participating_course_ids(pool, me).await?)
    } else {
        None
    };



    let per_page = call
        .params
        .get("per_page")
        .map_or(21, crate::api::paginate::ruby_to_i)
        .clamp(1, 100);
    let current = call
        .params
        .get("page")
        .map_or(1, |p| crate::api::paginate::ruby_to_i(p) as i128);
    if current < 1 {
        return Ok(call.error(ApiError::NotFound));
    }
    let offset = (current - 1).saturating_mul(per_page as i128).min(i64::MAX as i128) as i64;

    // A scalar Submission joins submissions before pagination. For an
    // array Rails uses a left join until the user predicate is present.
    let submission_filter = if asset_types.as_ref().is_some_and(|types| types.iter().any(|s| s == "Submission")) {
        // `where("submissions.user_id=?", params[:submission_user_id])`
        // quotes the raw value, which Postgres casts (or fails to)
        match call.params.value("submission_user_id") {
            Some(raw) => Some(db::SubmissionUser::Is(submission_user_sql(raw)?)),
            None if call.params.get("asset_type") == Some("Submission") => Some(db::SubmissionUser::Any),
            None => None,
        }
    } else {
        None
    };
    let notif_ref = notif_cats.as_ref().map(|(v, n)| (v.as_slice(), *n));
    let (total, raw_rows) = db::visible_stream_items_page(
        pool,
        me,
        eff_context,
        active_courses.as_deref(),
        asset_types.as_deref(),
        submission_filter,
        notif_ref,
        per_page as i64,
        offset,
    )
    .await?;

    let page = Page {
        current,
        per_page,
        total,
    };
    let link = page.link_header(paginate_base, &call.params);
    crate::after_write::note_link(&link);

    // Drop dangling stream_item_instances (where LEFT JOIN stream_items returned NULL)
    // (a stream item's data is NOT NULL, so data marks the joined rows)
    let (rows, datas): (Vec<db::StreamItemPageRow>, Vec<String>) = raw_rows
        .into_iter()
        .filter_map(|mut r| {
            let data = r.data.take()?;
            Some((r, data))
        })
        .unzip();

    // Check for unsupported asset types & parse YAML upfront
    let mut parsed_data: Vec<canvas_core::yaml::Value> = Vec::with_capacity(rows.len());
    let mut conv_ids: Vec<i64> = Vec::new();
    let mut ar_ids: Vec<i64> = Vec::new();
    let mut de_topic_ids: Vec<i64> = Vec::new();
    let mut de_user_ids: Vec<i64> = Vec::new();
    let mut sub_ids: Vec<i64> = Vec::new();

    for (r, raw_yaml) in rows.iter().zip(&datas) {
        let at = r.asset_type.as_deref().unwrap_or("");
        if at == "Submission" {
            sub_ids.push(r.asset_id.ok_or_else(|| Fallback::nil_method("assignment"))?);
        }
        let yv = crate::api::raised::yaml(raw_yaml)?;
        if at == "Conversation" {
            if let Some(aid) = r.asset_id {
                conv_ids.push(aid);
            }
        } else if at.contains("AssessmentRequest") {
            if let Some(aid) = r.asset_id {
                ar_ids.push(aid);
            }
        } else if at.contains("DiscussionEntry") {
            if let Some(tid) = yv.get("discussion_topic_id").and_then(|v| v.as_i64()) {
                de_topic_ids.push(tid);
            }
            if let Some(uid) = yv.get("user_id").and_then(|v| v.as_i64()) {
                de_user_ids.push(uid);
            }
        }
        parsed_data.push(yv);
    }

    let conv_read: HashMap<i64, bool> = db::conversation_participant_read_states(pool, me, &conv_ids)
        .await?
        .into_iter()
        .map(|(cid, ws)| (cid, ws == "read"))
        .collect();
    let ar_info: HashMap<i64, db::AssessmentRequestStreamInfo> =
        db::assessment_request_stream_info(pool, &ar_ids)
            .await?
            .into_iter()
            .map(|row| (row.id, row))
            .collect();
    let de_topics: HashMap<i64, db::DiscussionEntryStreamTopicInfo> =
        db::discussion_topic_stream_info(pool, &de_topic_ids)
            .await?
            .into_iter()
            .map(|row| (row.id, row))
            .collect();
    let de_users: HashMap<i64, String> = db::user_short_names(pool, &de_user_ids)
        .await?
        .into_iter()
        .collect();

    // submission_json(submission, assignment, user, session, nil,
    //   %w[submission_comments assignment course html_url user], params), per course
    let mut sub_json: HashMap<i64, Value> = HashMap::new();
    if !sub_ids.is_empty() {
        let found = db::stream_submission_assignments(pool, &sub_ids).await?;
        if found.len() != sub_ids.iter().collect::<std::collections::HashSet<_>>().len() {
            return Err(Fallback::nil_method("assignment"));
        }
        let includes: Vec<String> =
            ["submission_comments", "assignment", "course", "html_url", "user"].iter().map(|s| s.to_string()).collect();
        // a checkpoint's submission renders with its parent assignment
        let mut by_course: HashMap<i64, (Vec<i64>, Vec<i64>, Vec<(i64, i64)>)> = HashMap::new();
        for (sid, aid, cid, parent) in &found {
            let e = by_course.entry(*cid).or_default();
            e.0.push(*sid);
            let shown = parent.unwrap_or(*aid);
            if !e.1.contains(&shown) {
                e.1.push(shown);
            }
            if parent.is_some() {
                e.2.push((*sid, shown));
            }
        }
        // stream_item_json calls can_unpublish? live, including for a
        // submission graded without a submission_type.
        let shown: Vec<i64> = by_course.values().flat_map(|(_, aids, _)| aids.iter().copied()).collect();
        let shown = db::assignment_ids_with_topic(pool, &shown).await?;
        let live: std::collections::HashSet<i64> =
            db::assignment_ids_having_student_submission(pool, &shown).await?.into_iter().collect();
        for (cid, (sids, aids, as_parent)) in by_course {
            let rendered = crate::routes::submissions::render_submissions_batch_as(
                call, cid, &sids, &aids, &[], &includes, None, &[], false, &as_parent,
            )
            .await?;
            for (sid, mut submission) in rendered {
                if let Some(topic) = submission.pointer_mut("/assignment/discussion_topic").and_then(Value::as_object_mut)
                    && let Some(id) = topic.get("assignment_id").and_then(Value::as_i64)
                {
                    let can_group = !live.contains(&id);
                    topic.insert("can_group".into(), json!(can_group));
                    if topic.get("permissions").and_then(|p| p.get("moderate")).and_then(Value::as_bool) == Some(true) {
                        topic.insert("can_unpublish".into(), json!(can_group));
                    }
                }
                sub_json.insert(sid, submission);
            }
        }
    }

    let mut out = Vec::with_capacity(rows.len());
    for (r, yv) in rows.iter().zip(parsed_data.iter()) {
        let si_id = r.stream_item_id.unwrap();
        let at = r.asset_type.as_deref().unwrap_or("");
        let data_type = yv.get("type").and_then(|v| v.as_str()).unwrap_or(at);
        let mut h = Map::new();
        h.insert("created_at".into(), r.created_at.map(fmt_time).map_or(Value::Null, Value::String));
        h.insert("updated_at".into(), r.updated_at.map(fmt_time).map_or(Value::Null, Value::String));
        h.insert("id".into(), json!(si_id));
        h.insert("title".into(), yaml_str_or_null(yv.get("title")));
        h.insert("message".into(), yaml_str_or_null(yv.get("body")));
        h.insert("type".into(), json!(data_type));
        h.insert(
            "read_state".into(),
            json!(r.instance_workflow_state.as_deref() != Some("unread")),
        );

        // context_data(stream_item)
        if let (Some(ct), Some(cid)) = (r.context_type.as_deref().filter(|s| !s.is_empty()), r.context_id) {
            h.insert("context_type".into(), json!(ct));
            let key = format!("{}_id", ct.to_ascii_lowercase());
            h.insert(key, json!(cid));
        }

        match at {
            "DiscussionTopic" | "Announcement" => {
                let (ct_name, ct, cid, aid) = topic_item_route(pool, context, r, data_type).await?;
                let stream_loc = format!("stream_item_{si_id}");
                let resolve_media_ctx = async |html_str: &str| -> Result<Option<(&'static str, i64)>, Fallback> {
                    if !html_str.contains("instructure_inline_media_comment") {
                        return Ok(None);
                    }
                    match ct_name {
                        "Course" => Ok(Some(("courses", cid))),
                        "User" => Ok(Some(("users", cid))),
                        "Account" => Ok(Some(("accounts", cid))),
                        "Group" => {
                            let grp = canvas_db::calendar_rows::groups_by_ids(pool, &[cid]).await?.pop();
                            Ok(grp.and_then(|g| (g.context_type == "Course").then_some(("courses", g.context_id))))
                        }
                        _ => Ok(None),
                    }
                };
                let raw_msg = yv.get("message").and_then(|v| v.as_str());
                let msg_val = match raw_msg {
                    Some(m) if stream_text_needs_rewrite(Some(m)) => {
                        let mctx = resolve_media_ctx(m).await?;
                        let rw = crate::routes::calendar::rewrite_api_user_content(
                            call,
                            m,
                            ct_name,
                            cid,
                            mctx,
                            Some(&stream_loc),
                            Some(me),
                            false,
                        )
                        .await?;
                        Value::String(rw)
                    }
                    Some(m) => Value::String(m.to_string()),
                    None => Value::Null,
                };
                h.insert("message".into(), msg_val);
                if data_type == "DiscussionTopic" {
                    h.insert("discussion_topic_id".into(), json!(aid));
                    h.insert(
                        "html_url".into(),
                        json!(format!("{}/{ct}/{cid}/discussion_topics/{aid}", call.origin)),
                    );
                } else {
                    h.insert("announcement_id".into(), json!(aid));
                    h.insert(
                        "html_url".into(),
                        json!(format!("{}/{ct}/{cid}/announcements/{aid}", call.origin)),
                    );
                }

                let total_entries = yv
                    .get("total_root_discussion_entries")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let req_init = yv
                    .get("require_initial_post")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let (user_has_posted, hide_entries) = if req_init {
                    if let Some(allowed_ids) = yv.get("user_ids_that_can_see_responses").and_then(|v| v.as_array()) {
                        let allowed = allowed_ids.iter().any(|id| id.as_i64() == Some(me));
                        (Value::Bool(allowed), !allowed)
                    } else {
                        (Value::Bool(true), false)
                    }
                } else {
                    (Value::Null, false)
                };

                h.insert("total_root_discussion_entries".into(), json!(total_entries));
                h.insert("require_initial_post".into(), json!(req_init));
                h.insert("user_has_posted".into(), user_has_posted);

                let mut entries_json = Vec::new();
                if !hide_entries {
                    if let Some(entries) = yv.get("root_discussion_entries").and_then(|v| v.as_array()) {
                        for entry in entries.iter().take(3) {
                            let raw_emsg = entry.get("message").and_then(|v| v.as_str());
                            let emsg_val = match raw_emsg {
                                Some(m) if stream_text_needs_rewrite(Some(m)) => {
                                    let mctx = resolve_media_ctx(m).await?;
                                    let rw = crate::routes::calendar::rewrite_api_user_content(
                                        call,
                                        m,
                                        ct_name,
                                        cid,
                                        mctx,
                                        Some(&stream_loc),
                                        Some(me),
                                        false,
                                    )
                                    .await?;
                                    Value::String(rw)
                                }
                                Some(m) => Value::String(m.to_string()),
                                None => Value::Null,
                            };
                            let e_uid = entry.get("user_id").and_then(|v| v.as_i64());
                            let e_uname = entry.get("user_short_name").and_then(|v| v.as_str());
                            entries_json.push(json!({
                                "user": {
                                    "user_id": e_uid,
                                    "user_name": e_uname,
                                },
                                "message": emsg_val,
                            }));
                        }
                    }
                }
                h.insert("root_discussion_entries".into(), Value::Array(entries_json));
            }
            "Submission" => {
                let sid = r.asset_id.ok_or_else(|| Fallback::nil_method("assignment"))?;
                let Some(Value::Object(mut json)) = sub_json.get(&sid).cloned() else {
                    return Err(Fallback::nil_method("assignment"));
                };
                json.remove("id");
                for (k, v) in json {
                    h.insert(k, v);
                }
                h.insert("submission_id".into(), json!(sid));
                // backwards compat from before using submission_json
                let name = h.get("assignment").and_then(|a| a.get("name")).cloned().unwrap_or(Value::Null);
                if let Some(Value::Object(a)) = h.get_mut("assignment") {
                    a.insert("title".into(), name.clone());
                }
                h.insert("title".into(), name);
                if let Some(Value::Array(cs)) = h.get_mut("submission_comments") {
                    for c in cs.iter_mut() {
                        if let Value::Object(c) = c {
                            let body = c.get("comment").cloned().unwrap_or(Value::Null);
                            c.insert("body".into(), body);
                        }
                    }
                }
            }
            "ContextMessage" => {}
            "Conversation" => {
                let Some(aid) = r.asset_id else {
                    return Err(Fallback::raised(
                        "ActionController::UrlGenerationError",
                        "No route matches {action: \"show\", controller: \"conversations\", id: nil}, missing required keys: [:id]".into(),
                    ));
                };
                h.insert("conversation_id".into(), json!(aid));
                h.insert(
                    "private".into(),
                    yv.get("private").and_then(|v| v.as_bool()).map_or(Value::Null, Value::Bool),
                );
                h.insert(
                    "participant_count".into(),
                    yv.get("participant_count").and_then(|v| v.as_i64()).map_or(Value::Null, |n| json!(n)),
                );
                h.insert("html_url".into(), json!(format!("{}/conversations/{aid}", call.origin)));
                if let Some(msgs) = yv.get("latest_messages").and_then(|v| v.as_array()) {
                    let mut filtered = Vec::new();
                    for m in msgs {
                        let parts: Vec<i64> = m
                            .get("participating_user_ids")
                            .and_then(|v| v.as_array())
                            .map(|a| a.iter().filter_map(|x| x.as_i64()).collect())
                            .unwrap_or_default();
                        if !parts.contains(&me) {
                            continue;
                        }
                        let mut mh = Map::new();
                        mh.insert("id".into(), m.get("id").and_then(|v| v.as_i64()).map_or(Value::Null, |n| json!(n)));
                        mh.insert(
                            "created_at".into(),
                            m.get("created_at").and_then(yaml_time_to_iso8601).map_or(Value::Null, Value::String),
                        );
                        mh.insert(
                            "author_id".into(),
                            m.get("author_id").and_then(|v| v.as_i64()).map_or(Value::Null, |n| json!(n)),
                        );
                        mh.insert("message".into(), yaml_str_or_null(m.get("message")));
                        mh.insert("participating_user_ids".into(), json!(parts));
                        filtered.push(Value::Object(mh));
                    }
                    if !filtered.is_empty() {
                        h.insert("latest_messages".into(), Value::Array(filtered));
                    }
                }
                h.insert(
                    "read_state".into(),
                    conv_read.get(&aid).copied().map_or(Value::Null, Value::Bool),
                );
            }
            "Message" => {
                h.insert("message_id".into(), json!(r.asset_id));
                h.insert("title".into(), yaml_str_or_null(yv.get("subject")));
                h.insert(
                    "notification_category".into(),
                    yaml_str_or_null(yv.get("notification_category")),
                );
                let u = yaml_str_or_null(yv.get("url"));
                h.insert("url".into(), u.clone());
                h.insert("html_url".into(), u);
            }
            _ if at.contains("Conference") => {
                h.insert("web_conference_id".into(), json!(r.asset_id));
                h.insert("type".into(), json!("WebConference"));
                h.insert("message".into(), yaml_str_or_null(yv.get("description")));
                if let (Some(ct), Some(cid), Some(aid)) = (
                    r.context_type.as_deref().and_then(context_plural_path),
                    r.context_id,
                    r.asset_id,
                ) {
                    h.insert(
                        "html_url".into(),
                        json!(format!("{}/{ct}/{cid}/conferences/{aid}", call.origin)),
                    );
                }
            }
            _ if at.contains("Collaboration") => {
                h.insert("collaboration_id".into(), json!(r.asset_id));
                h.insert("type".into(), json!("Collaboration"));
                h.insert("message".into(), yaml_str_or_null(yv.get("description")));
                if let (Some(ct), Some(cid), Some(aid)) = (
                    r.context_type.as_deref().and_then(context_plural_path),
                    r.context_id,
                    r.asset_id,
                ) {
                    h.insert(
                        "html_url".into(),
                        json!(format!("{}/{ct}/{cid}/collaborations/{aid}", call.origin)),
                    );
                }
            }
            _ if at.contains("AssessmentRequest") => {
                // assessment_request.asset.assignment when the referenced
                // submission has disappeared since the stream was built.
                let info = r.asset_id.and_then(|aid| ar_info.get(&aid))
                    .ok_or_else(|| Fallback::nil_method("assignment"))?;
                h.insert("assessment_request_id".into(), json!(info.id));
                h.insert(
                    "html_url".into(),
                    json!(format!(
                        "{}/courses/{}/assignments/{}/submissions/{}",
                        call.origin, info.course_id, info.assignment_id, info.user_id
                    )),
                );
                h.insert(
                    "title".into(),
                    json!(format!("Peer Review for {}", info.assignment_title.as_deref().unwrap_or(""))),
                );
            }
            _ if at.contains("DiscussionEntry") => {
                // StreamItem#post_process reads require_initial_post before
                // the entry's author or message is rendered.
                let topic_id = yv.get("discussion_topic_id").ok_or_else(|| {
                    Fallback::raised(
                        "ActiveModel::MissingAttributeError",
                        "missing attribute 'discussion_topic_id' for DiscussionEntry".into(),
                    )
                })?;
                let (tid, tinfo) = topic_id.as_i64()
                    .and_then(|tid| de_topics.get(&tid).map(|info| (tid, info)))
                    .ok_or_else(|| Fallback::nil_method("require_initial_post"))?;
                let author = yv.get("user_id").and_then(|v| v.as_i64()).unwrap_or(me);
                let anonymous = match tinfo.anonymous_state.as_deref() {
                    Some("full_anonymity") => true,
                    Some("partial_anonymity") => yv.get("is_anonymous_author")
                        .and_then(|v| v.as_bool()).unwrap_or(false),
                    _ => false,
                };
                let author_name = if anonymous {
                    Some(canvas_db::notify_store::anonymous_entry_author_name(
                        pool, tid, tinfo.course_id, author,
                    ).await?)
                } else {
                    de_users.get(&author).cloned()
                        .or_else(|| yv.get("user_short_name").and_then(|v| v.as_str()).map(str::to_string))
                };
                let mut emsg = yaml_str_or_null(yv.get("message"));
                if tinfo.require_initial_post.unwrap_or(false) {
                    if let Some(allowed_ids) = yv.get("user_ids_that_can_see_responses").and_then(|v| v.as_array()) {
                        if !allowed_ids.iter().any(|id| id.as_i64() == Some(me)) {
                            emsg = Value::String(String::new());
                        }
                    }
                }
                h.insert("author_name".into(), json!(author_name));
                h.insert("message".into(), emsg);
            }
            _ => return Err(Fallback::raised("RuntimeError", format!("Unexpected stream item type: {at}"))),
        }

        out.push(Value::Object(h));
    }

    Ok(api::with_link(call.json(Value::Array(out)), &link))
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

async fn account_flag_enabled(
    call: &Call,
    site_admin: i64,
    account_id: i64,
    flag: &str,
) -> Result<bool, Fallback> {
    let env = Env {
        pool: call.ctx.app.db.default_pool(),
        registry: &call.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(call.ctx.domain_root_account.id),
        local: call.ctx.app.test_mode,
    };
    let target = Target::account(&env, account_id).await?;
    Ok(env.feature_enabled(&target, flag).await?)
}

/// Courses where `user` has `manage_grades` right (active-by-date teacher/TA/designer enrollments).
async fn manage_grades_course_ids(call: &Call, user_id: i64) -> Result<Vec<i64>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let cand = db::user_active_teacher_ta_course_ids(pool, user_id).await?;
    if cand.is_empty() {
        return Ok(vec![]);
    }
    let scope = GroupScope {
        users: vec![UserId(user_id)],
        courses: cand.iter().copied().map(CourseId).collect(),
        ..GroupScope::default()
    };
    let mut perm = Perm::load(call, &scope).await?;
    let allowed: Vec<i64> = perm
        .ask(|p| {
            cand.iter()
                .copied()
                .filter(|cid| {
                    p.facts
                        .courses
                        .get(&CourseId(*cid))
                        .is_some_and(|c| p.grants(c, Some(UserId(user_id)), "manage_grades"))
                })
                .collect()
        })
        .await?;
    Ok(allowed)
}

/// Courses among `course_ids` whose account has `discussion_checkpoints` enabled.
async fn checkpoint_enabled_courses(
    call: &Call,
    site_admin: i64,
    course_ids: &[i64],
) -> Result<Vec<i64>, Fallback> {
    if course_ids.is_empty() {
        return Ok(vec![]);
    }
    let pool = call.ctx.app.db.default_pool();
    let infos = db::course_basic_info(pool, course_ids).await?;
    let mut out = Vec::new();
    let mut cache: HashMap<i64, bool> = HashMap::new();
    for (cid, _, _, acct_id, _, _) in infos {
        let on = if let Some(&v) = cache.get(&acct_id) {
            v
        } else {
            let v = account_flag_enabled(call, site_admin, acct_id, "discussion_checkpoints").await?;
            cache.insert(acct_id, v);
            v
        };
        if on {
            out.push(cid);
        }
    }
    Ok(out)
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

/// `todo_items` for a fixed course, knowing whether the request `accepts_jsonapi?`.
pub(crate) async fn render_todo_items_jsonapi(
    call: &Call,
    me: i64,
    fixed_course_id: Option<i64>,
    base_url: &str,
    include_checkpoints: bool,
    jsonapi: bool,
) -> Outcome {
    render_todo_items_with(call, me, fixed_course_id, base_url, include_checkpoints, jsonapi).await
}

/// `todo_items` knowing whether the request `accepts_jsonapi?`, which
/// `quiz_json` reads.
async fn render_todo_items_with(
    call: &Call,
    me: i64,
    fixed_course_id: Option<i64>,
    base_url: &str,
    include_checkpoints: bool,
    jsonapi: bool,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let domain_root = call.ctx.domain_root_account.id;
    let now = call.ctx.clock.now_naive();

    // `BookmarkedCollection.merge` pages by a `bookmark:` naming a collection and its leaf
    let current_bm = match call.params.get("page") {
        None => None,
        Some(p) => match super::planner::decode_planner_bookmark(p)? {
            Ok(b) => b,
            Err(e) => return Ok(call.error(e)),
        },
    };

    let includes = ruby_array(&call.params, "include");
    let include_grading_counts = fixed_course_id.is_none() && includes.iter().any(|s| s == "grading_counts");
    let include_ungraded_quizzes = includes.iter().any(|s| s == "ungraded_quizzes");

    let site_admin = crate::site_admin::id(&call.ctx).await?;
    let grading_metrics = include_grading_counts
        && account_flag_enabled(call, site_admin, domain_root, "educator_dashboard").await?;

    let course_ids_filter: Option<Vec<i64>> = if let Some(cid) = fixed_course_id {
        Some(vec![cid])
    } else if call.params.has("course_ids") {
        let raw = ruby_array(&call.params, "course_ids");
        let mut parsed = Vec::with_capacity(raw.len());
        // `api_find_all(Course, course_ids)`: ids and SIS references, anything
        // `sis_parse_id` can't read dropped
        for r in &raw {
            if let Some(id) = crate::api::find::course_id(call, r).await? {
                parsed.push(id);
            }
        }
        let existing: HashSet<i64> = db::course_basic_info(pool, &parsed)
            .await?
            .into_iter()
            .filter(|(_, _, _, _, _, ws)| ws != "deleted")
            .map(|(id, ..)| id)
            .collect();
        parsed.retain(|id| existing.contains(id));
        Some(parsed)
    } else {
        None
    };

    let mut grading_cids = manage_grades_course_ids(call, me).await?;
    let mut student_cids = db::participating_student_course_ids(pool, me).await?;
    let all_enrolled = db::user_all_enrolled_course_ids(pool, me).await?;
    if let Some(ref flt) = course_ids_filter {
        let fset: HashSet<i64> = flt.iter().copied().collect();
        grading_cids.retain(|id| fset.contains(id));
        student_cids.retain(|id| fset.contains(id));
    }

    let mut all_cids: BTreeSet<i64> = BTreeSet::new();
    all_cids.extend(&grading_cids);
    all_cids.extend(&student_cids);
    all_cids.extend(&all_enrolled);
    let all_cids_vec: Vec<i64> = all_cids.into_iter().collect();
    let cp_cids = if include_checkpoints {
        checkpoint_enabled_courses(call, site_admin, &all_cids_vec).await?
    } else {
        vec![]
    };
    let cp_set: HashSet<i64> = cp_cids.iter().copied().collect();

    let quizzes = if include_ungraded_quizzes {
        db::ungraded_quizzes_needing_submitting(pool, me, &student_cids, now, now + Duration::days(7), now)
            .await?
    } else {
        vec![]
    };

    let due_after = now - Duration::days(28);
    let due_before = now + Duration::days(7);

    let grading_rows =
        db::todo_assignments_needing_grading(pool, me, &grading_cids, &cp_cids, false).await?;
    let submitting_rows = db::todo_assignments_needing_submitting(
        pool,
        me,
        &student_cids,
        &cp_cids,
        false,
        due_after,
        due_before,
        now,
    )
    .await?;

    let mut cp_grading_rows = Vec::new();
    let mut cp_submitting_rows = Vec::new();
    if !cp_cids.is_empty() {
        let cp_g_cids: Vec<i64> = grading_cids
            .iter()
            .copied()
            .filter(|id| cp_set.contains(id))
            .collect();
        let cp_s_cids: Vec<i64> = student_cids
            .iter()
            .copied()
            .filter(|id| cp_set.contains(id))
            .collect();
        cp_grading_rows =
            db::todo_assignments_needing_grading(pool, me, &cp_g_cids, &cp_cids, true).await?;
        cp_submitting_rows = db::todo_assignments_needing_submitting(
            pool,
            me,
            &cp_s_cids,
            &cp_cids,
            true,
            due_after,
            due_before,
            now,
        )
        .await?;
    }

    // Merge collections by `(COALESCE(due_at, created_at), id)` matching `Plannable::Bookmarker`.
    let mut merged: Vec<(&'static str, TodoAssignmentRow)> = Vec::new();
    for r in grading_rows {
        merged.push(("grading", r));
    }
    for r in submitting_rows {
        merged.push(("submitting", r));
    }
    for r in cp_grading_rows {
        merged.push(("grading", r));
    }
    for r in cp_submitting_rows {
        merged.push(("submitting", r));
    }

    // Filter submitting rows by differentiated assignment visibility if needed
    let all_asg_ids: Vec<i64> = merged
        .iter()
        .map(|(_, r)| r.id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let per_page: usize = call
        .params
        .get("per_page")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(10)
        .clamp(1, 100) as usize;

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

    if merged.is_empty() && quizzes.is_empty() && current_bm.is_none() {
        return Ok(api::with_link(call.json(json!([])), &build_single_page_link()));
    }

    let need = AssignmentNeed {
        assignments: all_asg_ids,
        viewer: Some(me),
        include_needs_grading: true,
        ..AssignmentNeed::default()
    };
    let rows = AssignmentRows::load(pool, &need, domain_root, now).await?;
    let (gscope, cw_scope) = rows.policy_scopes(Some(me), domain_root);
    let mut perm = CwCalPerm::load(call, &gscope, &cw_scope).await?;
    let enc_key = encryption_key(call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    // Filter submitting items by DA visibility & sort by Plannable::Bookmarker order
    let visible_submitting: HashSet<i64> = perm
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
            merged
                .iter()
                .filter(|(t, _)| *t == "submitting")
                .filter_map(|(_, r)| {
                    rows.assignments
                        .get(&r.id)
                        .filter(|a| av.assignment_visible_to_user(a, Some(me)))
                        .map(|_| r.id)
                })
                .collect()
        })
        .await?;
    merged.retain(|(t, r)| *t != "submitting" || visible_submitting.contains(&r.id));

    merged.sort_by_key(|(_, r)| (r.due_at.or(r.created_at), r.id));


    // `Assignments::TeacherTodoMetricsQuery#metrics` per grading item
    let mut metrics: HashMap<i64, db::TeacherTodoMetricsRow> = HashMap::new();
    if grading_metrics {
        for (todo_type, item) in &merged {
            if *todo_type != "grading" {
                continue;
            }
            let Some(a) = rows.assignments.get(&item.id) else { continue };
            let vis = db::user_course_section_visibilities(pool, me, item.context_id).await?;
            // `visibility_limited_to_course_sections?`: every visibility is limited
            let sections: Option<Vec<i64>> = (!vis.is_empty() && vis.iter().all(|v| v.1))
                .then(|| vis.iter().map(|v| v.0).collect());
            // `exclude_resolved_by_other_graders`. A grader always has an
            // admin right, so the `sections_limited` section skip can't apply.
            let resolved = if a.moderated_grading && a.grades_published_at.is_none() {
                db::moderated_resolved_submission_ids(pool, item.id, me).await?
            } else {
                vec![]
            };
            let m = db::teacher_todo_metrics(
                pool,
                item.id,
                item.context_id,
                sections.as_deref(),
                a.has_sub_assignments,
                &resolved,
            )
            .await?;
            metrics.insert(item.id, m);
        }
    }

    let rendered: Vec<Value> = perm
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
            let mut out = Vec::with_capacity(merged.len());
            for (todo_type, item) in &merged {
                let is_sub = item.kind == "SubAssignment";
                let asset_str = if is_sub {
                    format!("sub_assignment_{}", item.id)
                } else {
                    format!("assignment_{}", item.id)
                };
                let aj = av
                    .assignment_json(&AssignmentArgs {
                        assignment: item.id,
                        include_discussion_topic: true,
                        include_all_dates: true,
                        override_dates: true,
                        ..AssignmentArgs::default()
                    })
                    .map_err(Fallback::from)?;

                let mut m = Map::new();
                m.insert("context_type".into(), json!("Course"));
                m.insert("course_id".into(), json!(item.context_id));
                m.insert("context_name".into(), json!(item.course_name));
                m.insert("context_short_name".into(), json!(item.course_short_name));
                m.insert("type".into(), json!(todo_type));
                m.insert(
                    "ignore".into(),
                    json!(format!("{}/api/v1/users/self/todo/{asset_str}/{todo_type}?permanent=0", call.origin)),
                );
                m.insert(
                    "ignore_permanently".into(),
                    json!(format!("{}/api/v1/users/self/todo/{asset_str}/{todo_type}?permanent=1", call.origin)),
                );
                m.insert("assignment".into(), Value::Object(aj));
                if is_sub {
                    m.insert("checkpoint_label".into(), json!(item.sub_assignment_tag));
                    m.insert("parent_assignment_id".into(), json!(item.parent_assignment_id));
                }
                let html_url = if *todo_type == "grading" {
                    format!(
                        "{}/courses/{}/gradebook/speed_grader?assignment_id={}",
                        call.origin, item.context_id, item.id
                    )
                } else {
                    format!(
                        "{}/courses/{}/assignments/{}#submit",
                        call.origin, item.context_id, item.id
                    )
                };
                m.insert("html_url".into(), json!(html_url));
                if *todo_type == "grading" {
                    let count = rows.needs_grading_counts.get(&item.id).copied().unwrap_or(0);
                    m.insert("needs_grading_count".into(), json!(count));
                    if let Some(mt) = metrics.get(&item.id) {
                        m.insert("on_time_needs_grading_count".into(), json!(mt.on_time_needs_grading_count));
                        m.insert("late_needs_grading_count".into(), json!(mt.late_needs_grading_count));
                        m.insert("resubmitted_needs_grading_count".into(), json!(mt.resubmitted_needs_grading_count));
                        m.insert("submitted_submissions_count".into(), json!(mt.submitted_submissions_count));
                        m.insert("total_submissions_count".into(), json!(mt.total_submissions_count));
                    }
                }
                out.push(Value::Object(m));
            }
            Ok::<Vec<Value>, Fallback>(out)
        })
        .await??;

    // `BookmarkedCollection.merge` of the collections, in the controller's order, each
    // on `Plannable::Bookmarker` `[due_at || created_at, id]`
    const LABELS: [&str; 5] = ["grading", "submitting", "checkpoint_grading", "checkpoint_submitting", "quizzes"];
    let mut keyed: Vec<(usize, Option<String>, i64, Value)> = Vec::with_capacity(merged.len() + quizzes.len());
    for ((todo_type, r), v) in merged.iter().zip(rendered) {
        let idx = match (*todo_type, r.kind == "SubAssignment") {
            ("grading", false) => 0,
            ("submitting", false) => 1,
            ("grading", true) => 2,
            _ => 3,
        };
        keyed.push((idx, r.due_at.or(r.created_at).map(super::planner::fmt_bookmark_dt), r.id, v));
    }
    for q in &quizzes {
        let dt = Some(super::planner::fmt_bookmark_dt(q.due_at.unwrap_or(q.created_at)));
        keyed.push((4, dt, q.id, ungraded_quiz_todo_json(call, me, q, jsonapi).await?));
    }
    // `MergeProxy#execute_pager`: collections up to the bookmark's resume after its
    // leaf, later ones at it
    if let Some(bm) = &current_bm && let Some((time, key)) = &bm.leaf {
        let start = LABELS.iter().position(|&l| l == bm.label);
        keyed.retain(|(idx, dt, id, _)| {
            let ord = super::planner::cmp_leaf(dt.as_deref(), *id, time.as_deref(), *key, false);
            ord.is_gt() || (ord.is_eq() && start.is_some_and(|i| *idx > i))
        });
    }
    keyed.sort_by(|a, b| {
        super::planner::cmp_leaf(a.1.as_deref(), a.2, b.1.as_deref(), b.2, false).then_with(|| a.0.cmp(&b.0))
    });
    let has_more = keyed.len() > per_page;
    keyed.truncate(per_page);
    let current_page = current_bm.as_ref().map_or("first", |bm| bm.page.as_str());
    let next_page = if has_more {
        keyed.last().map(|(idx, dt, id, _)| {
            let dt_val = dt.clone().map_or(Value::Null, Value::String);
            let json_str = serde_json::to_string(&json!([LABELS[*idx], [dt_val, id]])).expect("json");
            format!("bookmark:{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(json_str.as_bytes()))
        })
    } else {
        None
    };
    let link = super::planner::build_planner_link(base_url, &call.params, current_page, next_page.as_deref(), per_page);
    let rendered: Vec<Value> = keyed.into_iter().map(|(_, _, _, v)| v).collect();
    Ok(api::with_link(call.json(Value::Array(rendered)), &link))
}

/// `todo_item_json(quiz, user, session, "submitting")` for an ungraded quiz.
async fn ungraded_quiz_todo_json(
    call: &Call,
    me: i64,
    q: &db::UngradedQuizTodoRow,
    jsonapi: bool,
) -> Result<Value, Fallback> {
    use canvas_db::quizzes_store::{self as qdb, QuizOverrideRow};
    use crate::routes::quizzes::common::{
        QuizJsonOpts, eval_course_perms, eval_quiz_rights, load_course_perm, load_observer_context,
        quiz_visible_to_user, serialize_quiz_json,
    };
    let pool = call.ctx.app.db.default_pool();
    let course = canvas_db::serializer_rows::courses(pool, &[q.context_id])
        .await?
        .pop()
        .ok_or(Fallback::NOT_FOUND)?;
    let quiz = qdb::find_course_quiz(pool, course.id, q.id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let mut perm = load_course_perm(call, course.id, &[]).await?;
    let mut cp = eval_course_perms(&mut perm, &course, Some(me)).await?;
    load_observer_context(pool, course.id, Some(me), &mut cp).await?;
    let aids: Vec<i64> = quiz.assignment_id.into_iter().collect();
    let all_ovs = qdb::active_overrides_for_quizzes(pool, &[quiz.id], &aids).await?;
    let ov_ids: Vec<i64> = all_ovs.iter().map(|o| o.id).collect();
    let ov_students = qdb::override_student_ids(pool, &ov_ids).await?;
    let q_ovs: Vec<&QuizOverrideRow> = all_ovs.iter().collect();
    let student_secs = qdb::user_student_section_ids(pool, course.id, me).await?;
    let visible = quiz_visible_to_user(pool, &quiz, &cp, Some(me), &q_ovs, &ov_students, &student_secs).await?;
    let has_gp = qdb::course_has_grading_periods(pool, course.id).await?;
    let now = call.ctx.clock.now_naive();
    let rights = eval_quiz_rights(pool, &course, &quiz, &cp, Some(me), visible, has_gp, now).await?;
    let active_sections_count = qdb::course_active_section_count(pool, course.id).await?;
    let asg_meta_map = qdb::quiz_assignments_meta(pool, &aids).await?;
    let am = quiz.assignment_id.and_then(|aid| asg_meta_map.get(&aid));
    let has_subs = qdb::quiz_has_student_submissions(pool, quiz.id).await?;
    let asg_subs = qdb::assignment_ids_with_submissions(pool, &aids).await?;
    let can_unpub = !has_subs && quiz.assignment_id.is_none_or(|aid| !asg_subs.contains(&aid));
    let ver = qdb::version_number(pool, "Quizzes::Quiz", quiz.id).await?;
    let mod_ids = qdb::quiz_ids_in_modules(pool, course.id, &[quiz.id]).await?;
    let in_paced = qdb::course_enable_paces(pool, course.id).await?;
    let quiz_json = serialize_quiz_json(
        call,
        pool,
        &course,
        &quiz,
        am,
        &cp,
        &rights,
        &q_ovs,
        &ov_students,
        &student_secs,
        active_sections_count,
        ver,
        can_unpub,
        mod_ids.contains(&quiz.id),
        in_paced,
        // `Quizzes::QuizApiSerializer` adds `question_types`
        &QuizJsonOpts { jsonapi, include_question_types: jsonapi, ..QuizJsonOpts::default() },
    )
    .await?;
    // `Canvas::APIArraySerializer` with `root: :quizzes`
    let quiz_json = if jsonapi { json!({ "quizzes": [quiz_json] }) } else { quiz_json };
    let (name, short_name) = canvas_db::calendar_feed_rows::course_names(pool, &[course.id])
        .await?
        .pop()
        .map(|(_, n, c)| (n, c))
        .unwrap_or_default();
    let asset = format!("quizzes:quiz_{}", quiz.id);
    let mut m = Map::new();
    m.insert("context_type".into(), json!("Course"));
    m.insert("course_id".into(), json!(course.id));
    m.insert("context_name".into(), json!(name));
    m.insert("context_short_name".into(), json!(short_name));
    m.insert("type".into(), json!("submitting"));
    m.insert(
        "ignore".into(),
        json!(format!("{}/api/v1/users/self/todo/{asset}/submitting?permanent=0", call.origin)),
    );
    m.insert(
        "ignore_permanently".into(),
        json!(format!("{}/api/v1/users/self/todo/{asset}/submitting?permanent=1", call.origin)),
    );
    m.insert("quiz".into(), quiz_json);
    m.insert(
        "html_url".into(),
        json!(format!("{}/courses/{}/quizzes/{}", call.origin, course.id, quiz.id)),
    );
    Ok(Value::Object(m))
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

/// User#select_upcoming_assignments followed by #upcoming_events' sort.
/// A manager can see an assignment if any due date is in range, but
/// the first visible date determines its position in the merged list.
pub(super) fn upcoming_due(
    av: &AssignmentView<'_>,
    a: &canvas_db::serializer_assignment_rows::Assignment,
    me: i64,
    now: NaiveDateTime,
    end_at: NaiveDateTime,
) -> Result<Option<NaiveDateTime>, Fallback> {
    let p = av.view.p;
    let in_range = |due: &NaiveDateTime| *due >= now && *due <= end_at;
    let overrides = av.rows.overrides.iter()
        .any(|o| o.assignment_id == Some(a.id) && o.workflow_state == "active");
    if !overrides {
        return Ok(a.due_at.filter(in_range));
    }
    if p.facts.courses.get(&CourseId(a.context_id)).is_some_and(|c| {
        ["manage_assignments_add", "manage_assignments_edit", "manage_assignments_delete"]
            .iter()
            .any(|r| p.grants(c, Some(UserId(me)), r))
    }) {
        let dates = av.visible_due_dates(a).map_err(Fallback::from)?;
        if dates.iter().flatten().any(in_range) {
            return Ok(dates.into_iter().flatten().next());
        }
        return Ok(None);
    }
    Ok(av.overridden_dates_for(a, Some(me)).2.filter(in_range))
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
        Cal(usize, Option<NaiveDateTime>, String),
        Asg(i64, Option<NaiveDateTime>, String),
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
        let selected_asgs: Vec<(i64, Option<NaiveDateTime>, String)> = perm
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
            entries.push(UpcomingEntry::Asg(aid, due, key));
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
            &call, target_id, None, Some(oldest), None, per_page, call.params.get("page"),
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
