//! `CourseAuditApiController`:
//! - `GET /api/v1/audit/course/courses/{course_id}` (`for_course`)
//! - `GET /api/v1/audit/course/accounts/{account_id}` (`for_account`)

use std::collections::{BTreeSet, HashSet};

use canvas_db::audit_rows::{self, AuditCourse, CourseAuditFilter, CourseEventRow};
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, UserId};
use canvas_serializers::course::CourseArgs;
use canvas_serializers::{Need, Rows, ProjectionError, time};
use serde_json::{Map, Value, json};

use super::auth::find_account;
use super::bookmark::{self, SimplePage, parse_query_time};
use super::linked::{
    ApiId, apply_test_mode_utc_default, check_request_env, page_view_json, parse_api_id,
};
use crate::api::{self, ApiError, Call, Fallback};
use crate::routes::courses::{Outcome, Perm, require_user, unauthorized, view};

pub async fn for_course(call: Call, raw_course_id: String, lang: Option<String>, facts: crate::rescue::RequestFacts) -> Outcome {
    check_request_env(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(course) =
        find_course(&call, &raw_course_id, Some(call.ctx.domain_root_account.id)).await?
    else {
        return Ok(call.error(ApiError::NotFound));
    };
    if !authorize(&call).await? {
        return Ok(unauthorized(&call));
    }

    let oldest = parse_query_time(&call.ctx, &call.params, "start_time").await?;
    let newest = parse_query_time(&call.ctx, &call.params, "end_time").await?;
    let zone = bookmark::Zone::of(&call.ctx).await?;
    let page = match SimplePage::from_params(&call.params, &zone)? {
        Ok(p) => p,
        Err(e) => return Ok(call.error(e)),
    };
    let mut rows = audit_rows::course_events(
        pool,
        CourseAuditFilter::Course(course.id),
        oldest,
        newest,
        page.cursor,
        page.per_page + 1,
    )
    .await?;
    let has_more = rows.len() as i64 > page.per_page;
    rows.truncate(page.per_page as usize);
    let next_page = if has_more {
        rows.last().map(|r| SimplePage::next_page(&zone, r.created_at, r.id))
    } else {
        None
    };

    let path = format!("/api/v1/audit/course/courses/{}", course.id);
    let link = bookmark::link_header(
        &call.origin,
        &path,
        &call.params,
        page.per_page,
        &page.current_page,
        next_page.as_deref(),
    );
    let action = crate::rescue::Action {
        controller: "course_audit_api", action: "for_course",
        path_params: &[("course_id", &raw_course_id)], format_json: true, context: None,
    };
    render_compound(&call, &rows, &link, &facts, &action).await
}

pub async fn for_account(call: Call, raw_account_id: String, lang: Option<String>, facts: crate::rescue::RequestFacts) -> Outcome {
    check_request_env(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let pool = call.ctx.app.db.default_pool();
    let Some(account_id) = find_account(&call, &raw_account_id, false, true).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if !authorize(&call).await? {
        return Ok(unauthorized(&call));
    }

    let oldest = parse_query_time(&call.ctx, &call.params, "start_time").await?;
    let newest = parse_query_time(&call.ctx, &call.params, "end_time").await?;
    let zone = bookmark::Zone::of(&call.ctx).await?;
    let page = match SimplePage::from_params(&call.params, &zone)? {
        Ok(p) => p,
        Err(e) => return Ok(call.error(e)),
    };
    let mut rows = audit_rows::course_events(
        pool,
        CourseAuditFilter::Account(account_id),
        oldest,
        newest,
        page.cursor,
        page.per_page + 1,
    )
    .await?;
    let has_more = rows.len() as i64 > page.per_page;
    rows.truncate(page.per_page as usize);
    let next_page = if has_more {
        rows.last().map(|r| SimplePage::next_page(&zone, r.created_at, r.id))
    } else {
        None
    };

    let path = format!("/api/v1/audit/course/accounts/{account_id}");
    let link = bookmark::link_header(
        &call.origin,
        &path,
        &call.params,
        page.per_page,
        &page.current_page,
        next_page.as_deref(),
    );
    let action = crate::rescue::Action {
        controller: "course_audit_api", action: "for_account",
        path_params: &[("account_id", &raw_account_id)], format_json: true, context: None,
    };
    render_compound(&call, &rows, &link, &facts, &action).await
}

async fn authorize(call: &Call) -> Result<bool, Fallback> {
    let me = call.ctx.login.as_ref().map(|l| UserId(l.user.id));
    let scope = GroupScope { users: me.into_iter().collect(), ..Default::default() };
    let mut perm = Perm::load(call, &scope).await?;
    perm.ask(|p| {
        p.grants(
            p.account(AccountId(call.ctx.domain_root_account.id)),
            me,
            "view_course_changes",
        )
    })
    .await
}

pub async fn find_course(
    call: &Call,
    raw: &str,
    root_scope: Option<i64>,
) -> Result<Option<AuditCourse>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    match parse_api_id(raw)? {
        ApiId::Numeric(n) => Ok(audit_rows::find_course_by_id(pool, n, root_scope).await?),
        ApiId::Uuid(u) => Ok(audit_rows::find_course_by_sis(pool, "uuid", &u, root_scope).await?),
        ApiId::Sis { kind, value } => {
            let col = match kind.as_str() {
                "sis_course_id" => "sis_source_id",
                "sis_integration_id" => "integration_id",
                "lti_context_id" => "lti_context_id",
                _ => return Ok(None),
            };
            // Non-id SIS lookups on courses are always scoped to domain_root_account.
            let root = root_scope.unwrap_or(call.ctx.domain_root_account.id);
            Ok(audit_rows::find_course_by_sis(pool, col, &value, Some(root)).await?)
        }
        ApiId::Invalid => Ok(None),
    }
}

async fn render_compound(
    call: &Call, events: &[CourseEventRow], link: &str,
    facts: &crate::rescue::RequestFacts, action: &crate::rescue::Action<'_>,
) -> Outcome {
    let pool = call.ctx.app.db.default_pool();
    let pv4 = audit_rows::page_views_pv4(pool).await?;

    let mut parsed_data: Vec<Value> = Vec::with_capacity(events.len());
    for e in events {
        let v = match &e.data {
            Some(s) => match serde_json::from_str(s) {
                Ok(value) => value,
                Err(err) => {
                    let (reason, line) = match err.classify() {
                        serde_json::error::Category::Eof => ("unexpected character", 863),
                        _ if err.column() == 1 => ("Empty input", 1239),
                        _ => ("unexpected character", 931),
                    };
                    let path = if s.starts_with('[') { "[0]" } else { "" };
                    let message = format!(
                        "{reason} (after {path}) at line {}, column {} [parse.c:{line}] in '{s}",
                        err.line(), err.column().max(1),
                    );
                    // Api.paginate already set Link when the event parser raised.
                    let raised = crate::rescue::Raised { class: "JSON::ParserError", message: &message };
                    let response = crate::rescue::api_error(call, facts, action, &raised).await?;
                    return Ok(api::with_link(response, link));
                }
            },
            None => Value::Null,
        };
        parsed_data.push(v);
    }

    // copied/reset events link the other course by
    // `Shard.relative_id_for(id, Shard.current, Shard.current)`
    for (e, data) in events.iter().zip(parsed_data.iter_mut()) {
        if !matches!(e.event_type.as_str(), "copied_to" | "copied_from" | "reset_to" | "reset_from") {
            continue;
        }
        let Some(v) = data.as_object_mut().and_then(|m| m.get_mut(e.event_type.as_str())) else {
            continue;
        };
        let id = match &*v {
            Value::Number(n) => n.as_i64(),
            Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => s.parse().ok(),
            _ => None,
        };
        *v = match id {
            Some(id) => match canvas_db::shards::home(pool, id).await? {
                canvas_db::shards::Home::Default(local) => json!(local),
                _ => json!(id),
            },
            None if v.is_number() => v.clone(),
            None => Value::Null,
        };
    }

    let mut course_id_set: BTreeSet<i64> = events.iter().map(|e| e.course_id).collect();
    for (e, data) in events.iter().zip(&parsed_data) {
        if let Some(id) = data.get(&e.event_type).and_then(Value::as_i64) {
            course_id_set.insert(id);
        }
    }
    let course_ids: Vec<i64> = course_id_set.into_iter().collect();
    let existing_courses = audit_rows::existing_course_ids(pool, &course_ids).await?;

    let user_ids: Vec<i64> = events
        .iter()
        .filter_map(|e| e.user_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let existing_users = audit_rows::existing_user_ids(pool, &user_ids).await?;

    let req_ids: Vec<String> = events
        .iter()
        .map(|e| e.request_id.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let page_views = if pv4 {
        vec![]
    } else {
        audit_rows::page_views_by_request_ids(pool, &req_ids).await?
    };
    let pv_set: HashSet<&str> = page_views.iter().map(|pv| pv.request_id.as_str()).collect();

    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let need = Need {
        users: existing_users.clone(),
        course_json: existing_courses.clone(),
        viewer: me,
        ..Need::default()
    };
    let mut rows = Rows::load(pool, &need, call.ctx.domain_root_account.id).await?;
    apply_test_mode_utc_default(&mut rows, call.ctx.app.test_mode);

    let scope = rows.policy_scope(me, call.ctx.domain_root_account.id);
    let mut perm = Perm::load(call, &scope).await?;
    let (courses_json, users_json) = perm
        .ask(|p| -> Result<(Vec<Value>, Vec<Value>), ProjectionError> {
            let v = view(call, p, &rows);
            let courses: Vec<Value> = existing_courses
                .iter()
                .map(|&id| {
                    v.course_json(&CourseArgs {
                        course: id,
                        includes: &[],
                        enrollments: Some(&[]),
                        prefer_friendly_name: true,
                    })
                    .map(Value::Object)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let users: Vec<Value> = existing_users
                .iter()
                .map(|&id| {
                    v.user_json_in_account(id, call.ctx.domain_root_account.id, &[], &[])
                        .map(Value::Object)
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok((courses, users))
        })
        .await??;

    let page_views_json: Vec<Value> = page_views.iter().map(page_view_json).collect();

    let events_json: Vec<Value> = events
        .iter()
        .zip(parsed_data)
        .map(|(e, mut data)| {
            let pv_str = if pv_set.contains(e.request_id.as_str()) {
                e.request_id.clone()
            } else {
                String::new()
            };
            let mut base_links = Map::new();
            base_links.insert("course".into(), Value::String(e.course_id.to_string()));
            base_links.insert("page_view".into(), Value::String(pv_str));
            base_links.insert(
                "user".into(),
                Value::String(e.user_id.map_or_else(String::new, |u| u.to_string())),
            );
            base_links.insert(
                "sis_batch".into(),
                Value::String(e.sis_batch_id.map_or_else(String::new, |s| s.to_string())),
            );

            let is_copy_or_reset = matches!(
                e.event_type.as_str(),
                "copied_to" | "copied_from" | "reset_to" | "reset_from"
            );
            let links = if is_copy_or_reset {
                let mut merged = match data.take() {
                    Value::Object(m) => m,
                    _ => Map::new(),
                };
                for (k, v) in base_links {
                    merged.insert(k, v);
                }
                data = Value::Object(Map::new());
                Value::Object(merged)
            } else {
                Value::Object(base_links)
            };

            json!({
                "id": e.uuid,
                "created_at": time(Some(e.created_at)),
                "event_type": e.event_type,
                "event_source": e.event_source,
                "event_data": data,
                "links": links,
            })
        })
        .collect();

    // `CourseEvent#linked_json` always runs `StringifyIds.recursively_stringify_ids`
    // regardless of the `Accept` header.
    let mut linked = json!({
        "page_views": page_views_json,
        "courses": courses_json,
        "users": users_json,
    });
    crate::api::json::stringify_ids(&mut linked);

    let body = json!({
        "links": {
            "events.course": format!("{}/api/v1/courses/{{events.course}}", call.origin),
            "events.user": null,
            "events.sis_batch": null,
        },
        "events": events_json,
        "linked": linked,
    });
    Ok(api::with_link(call.json(body), link))
}
