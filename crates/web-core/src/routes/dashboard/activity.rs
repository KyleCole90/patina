//! The part of `routes::dashboard::activity` other areas use; the rest is in
//! rust/crates/web-users/src/routes/dashboard/activity.rs.

use std::collections::{BTreeSet, HashMap, HashSet};
use base64::Engine as _;
use canvas_db::dashboard_rows as db;
use canvas_db::dashboard_rows::TodoAssignmentRow;
use canvas_flags::{Env, Target};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use canvas_serializers::assignment::{AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentView};
use canvas_serializers::View;
use chrono::{Duration, NaiveDateTime};
use serde_json::{Map, Value, json};

use super::{Outcome, Perm, fmt_time, ruby_array, value_to_bool};
use crate::api::{self, ApiError, Call, Fallback, Page};
use crate::routes::calendar::assignments_cal::{CwCalPerm, encryption_key, jwt_encryption_key};

pub fn stream_text_needs_rewrite(text: Option<&str>) -> bool {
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

pub fn yaml_time_to_iso8601(v: &canvas_core::yaml::Value) -> Option<String> {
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

pub fn yaml_str_or_null(v: Option<&canvas_core::yaml::Value>) -> Value {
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
pub async fn topic_item_route<'r>(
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
pub fn context_table(ct_name: &str) -> Result<Option<&'static str>, Fallback> {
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
pub fn is_constant_path(name: &str) -> bool {
    name.strip_prefix("::").unwrap_or(name).split("::").all(|part| {
        part.starts_with(|c: char| c.is_ascii_uppercase()) && part.chars().all(|c| c.is_alphanumeric() || c == '_')
    })
}

pub fn context_plural_path(ct: &str) -> Option<&'static str> {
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
pub fn submission_user_sql(raw: &crate::api::Param) -> Result<Option<(String, db::LiteralCast)>, Fallback> {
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

/// `call` reading through views over the shards the user's stream items
/// live on, when the request named none of them.
pub async fn with_stream_item_shards(call: &Call, me: i64) -> Result<Option<Call>, Fallback> {
    let app = &call.ctx.app;
    let shards = db::stream_item_shards(app.db.default_pool(), me).await?;
    let Some(dbs) = app.db.including(&shards).await? else {
        return Ok(None);
    };
    let mut ctx = call.ctx.clone();
    ctx.app = crate::AppState::new(crate::App { db: dbs, ..(**app).clone() });
    Ok(Some(Call { ctx, params: call.params.clone(), enc: call.enc, origin: call.origin.clone() }))
}

pub async fn render_activity_stream(
    call: &Call,
    me: i64,
    context: Option<(&str, i64)>,
    paginate_base: &str,
) -> Outcome {
    let scoped;
    let call = match context {
        None => match with_stream_item_shards(call, me).await? {
            Some(c) => {
                scoped = c;
                &scoped
            }
            None => call,
        },
        Some(_) => call,
    };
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
                json.shift_remove("id");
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

pub async fn account_flag_enabled(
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
pub async fn manage_grades_course_ids(call: &Call, user_id: i64) -> Result<Vec<i64>, Fallback> {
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
pub async fn checkpoint_enabled_courses(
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

/// `todo_items` for a fixed course, knowing whether the request `accepts_jsonapi?`.
pub async fn render_todo_items_jsonapi(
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
pub async fn render_todo_items_with(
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
pub async fn ungraded_quiz_todo_json(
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

/// User#select_upcoming_assignments followed by #upcoming_events' sort.
/// A manager can see an assignment if any due date is in range, but
/// the first visible date determines its position in the merged list.
pub fn upcoming_due(
    av: &AssignmentView<'_>,
    a: &canvas_db::serializer_assignment_rows::Assignment,
    me: i64,
    now: NaiveDateTime,
    end_at: NaiveDateTime,
) -> Result<Option<crate::time_parse::WideTime>, Fallback> {
    let p = av.view.p;
    let in_range = |due: &crate::time_parse::WideTime| *due >= now.into() && *due <= end_at.into();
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
