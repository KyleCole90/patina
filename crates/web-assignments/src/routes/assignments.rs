//! Route group `assignments`:
//! - `assignment_groups#index` (`GET /api/v1/courses/:course_id/assignment_groups(.json)`)
//! - `assignment_groups_api#{show,create,update,destroy}` and `assignment_groups#reorder`
//! - `assignments_api#{index,show,create,update}`, `assignments#destroy`
//! - `assignment_extensions#create`
//! - `assignment_overrides#{index,show,group_alias,section_alias,create,update,destroy,batch_retrieve,batch_create,batch_update}`
//! - `learning_object_dates#{show,update}` across assignments, pages, discussion_topics, quizzes

pub use canvas_web_core::routes::assignments::*;
mod a11y_rules;
pub(crate) mod api_crud;
mod blueprint;
pub(crate) mod checkpoints;
mod date_details;
mod destroy;
mod duplicate;
pub(crate) mod grading_periods;
mod group_web;
mod groups_api;
mod index_page;
pub(crate) mod overrides;
mod page_assignment;
pub(crate) mod pages;
mod relock;
mod peer_assign;
pub use peer_assign::auto_assign;
pub(crate) mod rubric_views;
mod unregistered;
mod web_actions;

use canvas_core::id::GlobalId;
use std::collections::HashMap;

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use canvas_db::serializer_assignment_rows as adb;
use canvas_policy::coursework_facts::CourseworkScope;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::assignment::{AssignmentArgs, AssignmentNeed, AssignmentRows, AssignmentSubmission, AssignmentView};
use canvas_serializers::assignment_group::AssignmentGroupArgs;
use canvas_serializers::ProjectionError;
use chrono::NaiveDateTime;
use serde_json::{Value, json};

use super::courses::{
    Outcome, accept_language, english, english_context, find_course, require_user, ruby_array, unauthorized, view,
};
use super::ported;
use crate::api::{self, Call, Fallback, Page, Param, Params};
use crate::{AppState, Source};

pub fn routes() -> Router<AppState> {
    Router::new()
        // Assignment groups API (+ .json)
        .route(
            "/api/v1/courses/{course_id}/assignment_groups",
            ported(get(assignment_groups_index).post(groups_api::create)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignment_groups.json",
            ported(get(assignment_groups_index).post(groups_api::create)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignment_groups/{assignment_group_id}",
            ported(get(groups_api::show).put(groups_api::update).delete(groups_api::destroy)),
        )
        .route(
            "/courses/{course_id}/assignment_groups/{id}",
            ported(
                get(group_web::web_show)
                    .put(group_web::web_update)
                    .patch(group_web::web_update)
                    .delete(group_web::web_destroy)
                    .post(group_web::web_post_override),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/assignment_groups/{assignment_group_id}/assignments",
            ported(get(group_assignments_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignment_groups/{assignment_group_id}/assignments.json",
            ported(get(group_assignments_index)),
        )
        .route(
            "/assignments",
            ported(get(unregistered::no_context_index)),
        )
        .route(
            "/assignments/{id}",
            ported(get(unregistered::no_context_show)),
        )
        .route(
            "/courses/{course_id}/assignments",
            ported(get(index_page::assignments_index).post(web_actions::web_create_assignment)),
        )
        .route(
            "/courses/{course_id}/assignments/new",
            ported(get(pages::new_assignment)),
        )
        .route(
            "/courses/{course_id}/assignments/syllabus",
            ported(get(pages::syllabus)),
        )
        .route(
            "/courses/{course_id}/assignments/publish/quiz",
            ported(post(unregistered::publish_quizzes)),
        )
        .route(
            "/courses/{course_id}/assignments/unpublish/quiz",
            ported(post(unregistered::unpublish_quizzes)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}",
            ported(get(pages::show_assignment).delete(web_actions::web_destroy_assignment)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/",
            ported(get(pages::show_assignment).delete(web_actions::web_destroy_assignment)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/edit",
            ported(get(pages::edit_assignment)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/moderate",
            ported(get(pages::show_moderate)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/peer_reviews",
            ported(get(pages::peer_reviews)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/peer_reviews/users/{reviewer_id}",
            ported(post(unregistered::assign_peer_review)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/peer_reviews/{id}",
            ported(
                axum::routing::delete(web_actions::delete_peer_review)
                    .post(web_actions::delete_peer_review_method_override),
            ),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/assign_peer_reviews",
            ported(post(web_actions::assign_peer_reviews)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/rubric",
            ported(
                get(pages::rubric)
                    .post(super::outcomes_rubrics::rubrics_writes::assignment_assoc_create)
                    .put(super::outcomes_rubrics::rubrics_writes::assignment_assoc_update)
                    .patch(super::outcomes_rubrics::rubrics_writes::assignment_assoc_update)
                    .delete(super::outcomes_rubrics::rubrics_writes::assignment_assoc_destroy),
            ),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/rubric_data",
            ported(get(unregistered::rubric_data)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/tool_launch",
            ported(get(unregistered::tool_launch)),
        )
        .route(
            "/courses/{course_id}/assignments/{assignment_id}/mute",
            ported(axum::routing::put(web_actions::toggle_mute)),
        )
        .route(
            "/courses/{course_id}/assignment_groups",
            // `index` off the API answers the API's JSON
            ported(get(web_assignment_groups_index).post(web_actions::web_create_assignment_group)),
        )
        .route(
            "/selection_test",
            ported(post(web_actions::selection_test)),
        )
        .route(
            "/courses/{course_id}/assignment_groups/reorder",
            ported(post(groups_api::reorder)),
        )
        .route(
            "/courses/{course_id}/assignment_groups/{assignment_group_id}/reorder",
            ported(post(groups_api::reorder_assignments)),
        )
        .route(
            "/courses/{course_id}/assignment_groups/{assignment_group_id}/reorder.json",
            ported(post(groups_api::reorder_assignments)),
        )
        // Assignments API (+ .json) & Extensions
        .route(
            "/api/v1/users/{user_id}/courses/{course_id}/assignments",
            ported(get(unregistered::user_index)),
        )
        .route(
            "/api/v1/users/{user_id}/courses/{course_id}/assignments.json",
            ported(get(unregistered::user_index)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments",
            ported(get(assignments_index).post(api_crud::create)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/",
            ported(get(assignments_index).post(api_crud::create)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments.json",
            ported(get(assignments_index).post(api_crud::create)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/bulk_update",
            ported(axum::routing::put(unregistered::bulk_update)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/bulk_update.json",
            ported(axum::routing::put(unregistered::bulk_update)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/overrides",
            ported(
                get(overrides::batch_retrieve)
                    .post(overrides::batch_create)
                    .put(overrides::batch_update),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/overrides.json",
            ported(
                get(overrides::batch_retrieve)
                    .post(overrides::batch_create)
                    .put(overrides::batch_update),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}",
            ported(
                get(api_crud::show)
                    .put(api_crud::update)
                    .post(api_crud::method_override)
                    .delete(api_crud::destroy),
            ),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/duplicate",
            ported(post(unregistered::duplicate)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/duplicate.json",
            ported(post(unregistered::duplicate)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/retry_alignment_clone",
            ported(post(unregistered::retry_alignment_clone)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/retry_alignment_clone.json",
            ported(post(unregistered::retry_alignment_clone)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/accessibility/scan",
            ported(post(unregistered::accessibility_scan)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/accessibility/scan.json",
            ported(post(unregistered::accessibility_scan)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/accessibility/queue_scan",
            ported(post(unregistered::accessibility_queue_scan)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/accessibility/queue_scan.json",
            ported(post(unregistered::accessibility_queue_scan)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/users/{user_id}/group_members",
            ported(get(unregistered::student_group_members)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/users/{user_id}/group_members.json",
            ported(get(unregistered::student_group_members)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/extensions",
            ported(post(api_crud::create_extensions)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/extensions.json",
            ported(post(api_crud::create_extensions)),
        )
        // Assignment overrides API (+ .json)
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/overrides",
            ported(get(overrides::index).post(overrides::create)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/overrides.json",
            ported(get(overrides::index).post(overrides::create)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/overrides/{id}",
            ported(
                get(overrides::show)
                    .put(overrides::update)
                    .post(overrides::method_override)
                    .delete(overrides::destroy),
            ),
        )
        .route(
            "/api/v1/groups/{group_id}/assignments/{assignment_id}/override",
            ported(get(overrides::group_alias)),
        )
        .route(
            "/api/v1/groups/{group_id}/assignments/{assignment_id}/override.json",
            ported(get(overrides::group_alias)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/override",
            ported(get(overrides::section_alias)),
        )
        .route(
            "/api/v1/sections/{id}/assignments/{assignment_id}/override.json",
            ported(get(overrides::section_alias)),
        )
        // Learning object dates API (`date_details`, + .json)
        .route(
            "/api/v1/courses/{course_id}/modules/{context_module_id}/date_details",
            ported(get(date_details::show_module)),
        )
        .route(
            "/api/v1/courses/{course_id}/files/{attachment_id}/date_details",
            ported(get(date_details::file_date_details).put(date_details::file_date_details)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/date_details",
            ported(get(date_details::show_assignment).put(date_details::update_assignment)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/date_details.json",
            ported(get(date_details::show_assignment).put(date_details::update_assignment)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}/date_details",
            ported(get(date_details::show_page).put(date_details::update_page)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}/date_details.json",
            ported(get(date_details::show_page).put(date_details::update_page)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/date_details",
            ported(get(date_details::show_discussion).put(date_details::update_discussion)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/date_details.json",
            ported(get(date_details::show_discussion).put(date_details::update_discussion)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/date_details",
            ported(get(date_details::show_quiz).put(date_details::update_quiz)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/date_details.json",
            ported(get(date_details::show_quiz).put(date_details::update_quiz)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/date_details/convert_tag_overrides",
            ported(axum::routing::put(date_details::convert_tag_overrides_assignment)),
        )
        .route(
            "/api/v1/courses/{course_id}/assignments/{assignment_id}/date_details/convert_tag_overrides.json",
            ported(axum::routing::put(date_details::convert_tag_overrides_assignment)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/date_details/convert_tag_overrides",
            ported(axum::routing::put(date_details::convert_tag_overrides_discussion)),
        )
        .route(
            "/api/v1/courses/{course_id}/discussion_topics/{topic_id}/date_details/convert_tag_overrides.json",
            ported(axum::routing::put(date_details::convert_tag_overrides_discussion)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}/date_details/convert_tag_overrides",
            ported(axum::routing::put(date_details::convert_tag_overrides_page)),
        )
        .route(
            "/api/v1/courses/{course_id}/pages/{url_or_id}/date_details/convert_tag_overrides.json",
            ported(axum::routing::put(date_details::convert_tag_overrides_page)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/date_details/convert_tag_overrides",
            ported(axum::routing::put(date_details::convert_tag_overrides_quiz)),
        )
        .route(
            "/api/v1/courses/{course_id}/quizzes/{quiz_id}/date_details/convert_tag_overrides.json",
            ported(axum::routing::put(date_details::convert_tag_overrides_quiz)),
        )
}

async fn assignment_groups_index(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| assignment_groups_action(call, course, lang)).await
}

/// `assignment_groups#index` off the API: the same JSON (its only format),
/// for a session login, with `cache_buster`. A request that doesn't take
/// JSON gets Rails' 406.
async fn web_assignment_groups_index(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    // `respond_to { format.json }`: no Accept, or one that prefers HTML, is a 406
    let accept = req.headers().get(axum::http::header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
    let wants_html = !(accept.contains("json") || accept.trim() == "*/*");
    let link_slot: std::sync::Arc<std::sync::Mutex<Option<axum::http::HeaderValue>>> =
        std::sync::Arc::new(std::sync::Mutex::new(None));
    let link_for_cb = std::sync::Arc::clone(&link_slot);
    let mut res = crate::routes::grading_content::serve_web(app, req, false, move |call| async move {
        if wants_html {
            let c = match find_course(&call, &course).await? {
                Ok(c) => c,
                Err(res) => return Ok(res),
            };
            let course_id = c.id;
            let inner = assignment_groups_action(call, course, lang).await?;
            if inner.status().is_success() {
                if let Some(link) = inner.headers().get(axum::http::header::LINK).cloned() {
                    if let Ok(mut guard) = link_for_cb.lock() {
                        *guard = Some(link);
                    }
                }
                let at = crate::page::error_pages::ErrorAt::new("Course", course_id, None);
                return Err(Fallback::unknown_format_at(at));
            }
            return Ok(inner);
        }
        assignment_groups_action(call, course, lang).await
    })
    .await;
    if res.status() == axum::http::StatusCode::NOT_ACCEPTABLE {
        if let Some(link) = link_slot.lock().ok().and_then(|mut g| g.take()) {
            res.headers_mut().insert(axum::http::header::LINK, link);
        }
    }
    res
}

async fn assignments_index(
    State(app): State<AppState>,
    Path(course): Path<String>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| assignments_action(call, course, None, lang)).await
}

async fn group_assignments_index(
    State(app): State<AppState>,
    Path((course, group)): Path<(String, String)>,
    req: Request,
) -> Response {
    let lang = accept_language(&req);
    api::serve(app, req, move |call| assignments_action(call, course, Some(group), lang)).await
}

pub(super) fn param_to_json(p: &Param) -> Result<Value, Fallback> {
    match p {
        Param::Null => Ok(Value::Null),
        Param::Bool(b) => Ok(Value::Bool(*b)),
        Param::Str(s) => Ok(Value::String(s.clone())),
        Param::Num(s) => {
            if let Ok(i) = s.parse::<i64>() {
                Ok(Value::Number(i.into()))
            } else if let Ok(f) = s.parse::<f64>() {
                Ok(serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number))
            } else {
                Ok(Value::String(s.clone()))
            }
        }
        Param::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(param_to_json(item)?);
            }
            Ok(Value::Array(out))
        }
        Param::Hash(h) => {
            let mut m = serde_json::Map::new();
            for (k, v) in h {
                m.insert(k.clone(), param_to_json(v)?);
            }
            Ok(Value::Object(m))
        }
    }
}

pub(super) fn yaml_encode_param_hash(
    h: &indexmap::IndexMap<String, Param>,
) -> Result<String, Fallback> {
    let mut m = serde_json::Map::new();
    for (k, v) in h {
        m.insert(k.clone(), param_to_json(v)?);
    }
    yaml_encode_json_map(&m)
}

fn json_to_yaml_value(v: &Value) -> canvas_core::yaml::Value {
    match v {
        Value::Null => canvas_core::yaml::Value::Nil,
        Value::Bool(b) => canvas_core::yaml::Value::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                canvas_core::yaml::Value::Int(i)
            } else if let Some(f) = n.as_f64() {
                canvas_core::yaml::Value::Float(f)
            } else {
                canvas_core::yaml::Value::Str(n.to_string())
            }
        }
        Value::String(s) => canvas_core::yaml::Value::Str(s.clone()),
        Value::Array(arr) => canvas_core::yaml::Value::Array(arr.iter().map(json_to_yaml_value).collect()),
        Value::Object(map) => canvas_core::yaml::Value::Hash(
            map.iter()
                .map(|(k, v)| (canvas_core::yaml::Value::Str(k.clone()), json_to_yaml_value(v)))
                .collect(),
        ),
    }
}

pub(super) fn yaml_encode_json_map(
    m: &serde_json::Map<String, Value>,
) -> Result<String, Fallback> {
    let pairs = m
        .iter()
        .map(|(k, v)| (canvas_core::yaml::Value::Str(k.clone()), json_to_yaml_value(v)))
        .collect();
    Ok(canvas_core::yaml::encode(&canvas_core::yaml::Value::Hash(pairs)))
}

fn yaml_val_to_json(v: &canvas_core::yaml::Value) -> Value {
    match v {
        canvas_core::yaml::Value::Nil => Value::Null,
        canvas_core::yaml::Value::Bool(b) => Value::Bool(*b),
        canvas_core::yaml::Value::Int(i) => Value::Number((*i).into()),
        canvas_core::yaml::Value::BigInt(i) => Value::Number(i.number()),
        canvas_core::yaml::Value::Float(f) => serde_json::Number::from_f64(*f).map_or(Value::Null, Value::Number),
        canvas_core::yaml::Value::BigDecimal(s) => canvas_core::yaml::parse_bigdecimal(s)
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map_or(Value::String(s.clone()), Value::Number),
        canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) => Value::String(s.clone()),
        canvas_core::yaml::Value::Binary(b) => Value::String(String::from_utf8_lossy(b).into_owned()),
        canvas_core::yaml::Value::Date(d) => Value::String(format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)),
        canvas_core::yaml::Value::Time(t) | canvas_core::yaml::Value::DateTime(t) => Value::String(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            t.year, t.month, t.day, t.hour, t.min, t.sec
        )),
        canvas_core::yaml::Value::Array(arr) => Value::Array(arr.iter().map(yaml_val_to_json).collect()),
        canvas_core::yaml::Value::Hash(pairs) | canvas_core::yaml::Value::HashWithIndifferentAccess(pairs) => {
            let mut m = serde_json::Map::new();
            for (k, val) in pairs {
                let key = match k {
                    canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) => s.clone(),
                    other => yaml_val_to_json(other).to_string(),
                };
                m.insert(key, yaml_val_to_json(val));
            }
            Value::Object(m)
        }
        canvas_core::yaml::Value::Object { ivars, .. } => {
            let mut m = serde_json::Map::new();
            for (k, val) in ivars {
                if let canvas_core::yaml::Value::Str(s) | canvas_core::yaml::Value::Symbol(s) = k {
                    m.insert(s.clone(), yaml_val_to_json(val));
                }
            }
            Value::Object(m)
        }
    }
}

/// Convert a Rails serialized YAML hash string into a JSON object (empty `{}` on NULL).
pub(super) fn yaml_hash_to_json(raw: Option<&str>) -> Result<Value, Fallback> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Ok(Value::Object(serde_json::Map::new()));
    };
    let parsed = crate::api::raised::yaml(s)?;
    match parsed {
        canvas_core::yaml::Value::Nil => Ok(Value::Object(serde_json::Map::new())),
        canvas_core::yaml::Value::Hash(_) | canvas_core::yaml::Value::HashWithIndifferentAccess(_) => {
            Ok(yaml_val_to_json(&parsed))
        }
        _ => Ok(Value::Object(serde_json::Map::new())),
    }
}

/// `where(id: params[:assignment_ids])`: each id cast as `where` casts it;
/// `None` matches no row.
fn parse_assignment_ids(params: &Params) -> Result<Option<Vec<Option<i64>>>, Fallback> {
    let raw_list = if !params.list("assignment_ids").is_empty() {
        params
            .list("assignment_ids")
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
    } else if let Some(s) = params.get("assignment_ids") {
        if s.is_empty() {
            return Ok(None);
        }
        s.split(',').map(str::to_string).collect()
    } else {
        return Ok(None);
    };
    if raw_list.is_empty() {
        return Ok(None);
    }
    Ok(Some(raw_list.iter().map(|raw| crate::api::find::where_id(raw)).collect()))
}

fn is_new_quizzes_ungraded_survey(settings: Option<&str>) -> bool {
    let Some(raw) = settings else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    v.get("new_quizzes")
        .and_then(|nq| nq.get("type"))
        .and_then(|t| t.as_str())
        == Some("ungraded_survey")
}

pub(super) fn has_str(list: &[String], name: &str) -> bool {
    list.iter().any(|s| s == name)
}

/// The assignment ids `params[:grading_period_id]` keeps, or `None` when Rails
/// doesn't filter: no param, "0" (all periods), or no such period.
async fn grading_period_assignment_ids(
    pool: &canvas_db::PgPool,
    course_id: i64,
    params: &crate::api::Params,
    me: Option<i64>,
) -> Result<Option<Vec<i64>>, Fallback> {
    let Some(raw) = params.get("grading_period_id").filter(|g| !g.is_empty() && *g != "0") else {
        return Ok(None);
    };
    let Ok(gp_id) = raw.parse::<i64>() else {
        return Ok(None);
    };
    let scope_to_student = matches!(
        params.value("scope_assignments_to_student"),
        Some(p) if !matches!(p, Param::Null | Param::Bool(false))
    );
    if scope_to_student {
        if let Some(uid) = me {
            let term = canvas_db::assignments_store::course_index_meta(pool, course_id)
                .await?
                .and_then(|m| m.enrollment_term_id)
                .unwrap_or(0);
            let (_, periods) = canvas_db::gradebook_rows::course_grading_periods(pool, course_id, term).await?;
            if !periods.iter().any(|p| p.id == gp_id) {
                return Ok(None);
            }
            if canvas_db::assignments_store::user_is_course_student_incl_future(pool, course_id, uid).await? {
                return Ok(Some(
                    canvas_db::assignments_store::grading_period_assignments_for_student(pool, course_id, gp_id, uid)
                        .await?,
                ));
            }
        }
    }
    period_assignment_ids(pool, course_id, gp_id).await
}

/// `GradingPeriod.for(course).find_by(id:)&.assignments(course, ...)` ids, with
/// `GradebookGradingPeriodAssignments`' default settings; `None` if no such period.
async fn period_assignment_ids(
    pool: &canvas_db::PgPool,
    course_id: i64,
    gp_id: i64,
) -> Result<Option<Vec<i64>>, Fallback> {
    let term = canvas_db::assignments_store::course_index_meta(pool, course_id)
        .await?
        .and_then(|m| m.enrollment_term_id)
        .unwrap_or(0);
    let (_, periods) = canvas_db::gradebook_rows::course_grading_periods(pool, course_id, term).await?;
    if !periods.iter().any(|p| p.id == gp_id) {
        return Ok(None);
    }
    let by_period = canvas_db::gradebook_rows::grading_period_assignments(pool, course_id, false, false).await?;
    Ok(Some(
        by_period
            .into_iter()
            .find(|(pid, _)| *pid == Some(gp_id))
            .map(|(_, ids)| ids)
            .unwrap_or_default(),
    ))
}

/// `ScoreStatisticsGenerator.update_score_statistics_in_singleton`. Only
/// refresh statistics the viewer was allowed to see, after rendering the
/// original rows and after the last fallible projection.
async fn refresh_legacy_statistics(
    call: &Call,
    course: i64,
    root: i64,
    rows: &AssignmentRows,
    body: &[Value],
) -> Result<(), Fallback> {
    use canvas_jobs::queue::{OnConflict, Strand};
    use canvas_jobs::ruby::{self, PerformableMethod, RubyJob, RubyOptions, RubyValue};
    if !rows.score_statistics.values().any(|s| s.median.is_none()) {
        return Ok(());
    }
    let legacy = |a: &Value| {
        a.get("score_statistics").is_some() && a.get("id")
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
            .and_then(|id| rows.score_statistics.get(&id))
            .is_some_and(|s| s.median.is_none())
    };
    if !body.iter().any(|v| legacy(v) || v.get("assignments").and_then(Value::as_array)
        .is_some_and(|assignments| assignments.iter().any(legacy))) {
        return Ok(());
    }
    let pool = call.ctx.app.db.default_pool();
    let now = call.ctx.clock.now_naive();
    if call.ctx.app.test_mode {
        return canvas_db::score_statistics::update(pool, course, now).await.map_err(Fallback::after_write);
    }
    let shard = canvas_db::default_shard_id(pool).await?;
    let delay = 10 + getrandom::u32().unwrap_or_default() % 121;
    let job = RubyJob::PerformableMethod(
        PerformableMethod::on_class("ScoreStatisticsGenerator", "update_score_statistics").arg(RubyValue::Int(course)),
    );
    let opts = RubyOptions {
        singleton: Some(format!("ScoreStatisticsGenerator:{}", canvas_db::shards::global_id(shard, course))),
        strand: Strand::N("ScoreStatisticsGenerator".into(), Some(canvas_db::shards::global_id(shard, root).to_string())),
        run_at: Some(now + chrono::Duration::seconds(i64::from(delay))),
        on_conflict: Some(OnConflict::Patient),
        shard_id: ruby::shard_id_from_default(shard),
        ..Default::default()
    };
    let mut conn = pool.acquire().await?;
    ruby::enqueue(&mut conn, &job, &opts, now).await.map_err(Fallback::after_write)?;
    Ok(())
}

async fn assignment_groups_action(call: Call, raw: String, lang: Option<String>) -> Outcome {
    let params = &call.params;
    english(&call, lang.as_deref()).await?;
    let course = match find_course(&call, &raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;
    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let now = call.ctx.clock.now_naive();

    let scope = GroupScope {
        users: me.map(UserId).into_iter().collect(),
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let (allowed, can_manage_asgs, read_as_admin, can_read_all_asgs, can_include_vis, is_student, can_manage_grades) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |r: &str| p.grants(c, me.map(UserId), r);
            let gran = can("manage_assignments_add")
                || can("manage_assignments_edit")
                || can("manage_assignments_delete");
            let allowed = can("read")
                || can("view_all_grades")
                || can("manage_grades")
                || can("manage_assignments_add")
                || can("manage_assignments_edit");
            let read_all = can("manage_grades") || can("read_as_admin") || gran;
            let inc_vis = can("read_as_admin") || can("manage_grades") || gran;
            let student = me.is_some() && can("participate_as_student");
            (allowed, gran, can("read_as_admin"), read_all, inc_vis, student, can("manage_grades"))
        })
        .await?;
    if !allowed {
        let mut res = unauthorized(&call);
        // `assignment_groups#index` skips `require_user` and hits `render_unauthorized_action`,
        // which calls `set_no_cache_headers` (`Cache-Control: no-store`, `Pragma: no-cache`) even on 401.
        let h = res.headers_mut();
        h.insert(axum::http::header::PRAGMA, axum::http::HeaderValue::from_static("no-cache"));
        h.insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
        return Ok(res);
    }

    let all_group_ids = adb::course_active_assignment_group_ids(pool, course.id).await?;
    let page = Page::from_params(params, all_group_ids.len()).ok_or(Fallback::INVALID_PAGE)?;
    let page_groups = page.slice(&all_group_ids);
    let base_url = format!(
        "{}/api/v1/courses/{}/assignment_groups",
        call.origin,
        canvas_core::id::GlobalId(course.id).to_param()
    );
    let link = page.link_header(&base_url, params);

    let includes = ruby_array(params, "include").unwrap_or_default();
    let excludes = ruby_array(params, "exclude_response_fields").unwrap_or_default();
    let override_dates = if params.has("override_assignment_dates") {
        params.boolean("override_assignment_dates")
    } else {
        true
    };
    let hide_zero_point_quizzes = params.boolean("hide_zero_point_quizzes");
    let exclude_types = ruby_array(params, "exclude_assignment_submission_types").unwrap_or_default();
    let filter_asg_ids = parse_assignment_ids(params)?;

    let include_assignments = has_str(&includes, "assignments");
    let include_submission = include_assignments && has_str(&includes, "submission");
    let observed_users = include_submission && has_str(&includes, "observed_users");
    if observed_users && me.is_none() {
        return Err(Fallback::nil_method("id"));
    }
    let include_visibility = include_assignments && has_str(&includes, "assignment_visibility");

    // Select candidate assignments belonging to `page_groups`.
    let candidate_asgs: Vec<adb::CourseAssignmentRef> = if include_assignments && !page_groups.is_empty() {
        let mut list = adb::course_active_assignments(pool, course.id).await?;
        list.retain(|a| {
            let in_group = a.assignment_group_id.is_some_and(|gid| page_groups.contains(&gid));
            if !in_group {
                return false;
            }
            if is_new_quizzes_ungraded_survey(a.settings.as_deref()) {
                return false;
            }
            if hide_zero_point_quizzes && a.hide_in_gradebook {
                return false;
            }
            if !exclude_types.is_empty() {
                if let Some(st) = a.submission_types.as_deref() {
                    if matches!(st, "online_quiz" | "discussion_topic" | "wiki_page" | "external_tool")
                        && exclude_types.iter().any(|x| x == st)
                    {
                        return false;
                    }
                }
            }
            if let Some(ref ids) = filter_asg_ids {
                if !ids.contains(&Some(a.id)) {
                    return false;
                }
            }
            if !can_read_all_asgs && a.workflow_state != "published" {
                return false;
            }
            true
        });
        // `filter_assignments_by_grading_period` (`grading_period.assignments(course, assignments)`)
        if let Some(gp_ids) = grading_period_assignment_ids(pool, course.id, params, me).await? {
            list.retain(|a| gp_ids.contains(&a.id));
        }
        list.sort_by(|a, b| {
            a.title
                .as_deref()
                .unwrap_or("")
                .cmp(b.title.as_deref().unwrap_or(""))
                .then_with(|| a.position.unwrap_or(i32::MAX).cmp(&b.position.unwrap_or(i32::MAX)))
                .then_with(|| a.id.cmp(&b.id))
        });
        list
    } else {
        vec![]
    };

    // Preload submissions if `include[]=submission`.
    let mut subs_by_asg: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut sub_ids_to_load: Vec<i64> = Vec::new();
    if include_submission && !candidate_asgs.is_empty() {
        if let Some(uid) = me {
            let mut sub_users = vec![uid];
            if observed_users {
                sub_users.extend(adb::observed_student_ids(pool, course.id, uid).await?);
                sub_users.sort();
                sub_users.dedup();
            }
            let cand_ids: Vec<i64> = candidate_asgs.iter().map(|a| a.id).collect();
            let subs = adb::submissions_for_assignments_and_users(pool, course.id, &cand_ids, &sub_users).await?;
            for s in subs {
                sub_ids_to_load.push(s.id);
                subs_by_asg.entry(s.assignment_id).or_default().push(s.id);
            }
        }
    }

    let cand_ids: Vec<i64> = candidate_asgs.iter().map(|a| a.id).collect();
    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: cand_ids,
        assignment_groups: page_groups.to_vec(),
        submissions: sub_ids_to_load,
        viewer: me,
        include_needs_grading: include_assignments && can_manage_grades && !has_str(&excludes, "needs_grading_count"),
        include_visibility,
        include_score_statistics: include_assignments && has_str(&includes, "score_statistics"),
        include_peer_review: include_assignments && has_str(&includes, "peer_review"),
        ..AssignmentNeed::default()
    };
    let mut rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    rows.defer_submissions = include_submission;
    crate::user_content::prerender_assignments(&call, &mut rows, me).await;

    // `setup_master_course_restrictions` (needs read_as_admin) only when a manager sees assignments.
    let mc_status = if !candidate_asgs.is_empty() && can_manage_asgs && read_as_admin {
        master_course_status(call.ctx.app.db.login_pool(), &rows, course.id).await?
    } else {
        None
    };

    if let Some(d) = rows.discussion_rows.as_deref_mut() {
        crate::user_content::prerender_discussions(&call, d, me).await;
    }
    let (gscope, cw_scope) = rows.policy_scopes(me, call.ctx.domain_root_account.id);
    let files = rows.discussion_files_scope(me, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load_with_files(&call, &gscope, &cw_scope, files).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;
    let stringify_ids = call.enc.string_ids;

    let mut body = perm
        .project(&call, &mut rows, me, |p, rows| {
            let v = view(&call, p, &rows.base);
            let av = AssignmentView {
                view: &v,
                rows,
                encryption_key: &enc_key,
                jwt_key,
            };

            let enrolled_in_course = me.is_some_and(|uid| {
                p.facts.coursework.cw_enrollments.iter().any(|e| {
                    e.course_id == CourseId(course.id)
                        && e.user_id == UserId(uid)
                        && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
                })
            });
            let visible_asgs: Vec<&adb::CourseAssignmentRef> = if !can_read_all_asgs && enrolled_in_course {
                candidate_asgs
                    .iter()
                    .filter(|a| {
                        p.facts.coursework.assignments.get(&a.id).is_some()
                            && av.assignment_visible_to_viewer_with_observed(&rows.assignments[&a.id], me)
                    })
                    .collect()
            } else {
                candidate_asgs.iter().collect()
            };

            let can_assessment_reqs = is_student
                && p.feature_enabled(AccountId(course.account_id), "assignments_2_student")
                && has_str(&includes, "assessment_requests");
            let mut eff_includes = includes.clone();
            if !can_assessment_reqs {
                eff_includes.retain(|i| i != "assessment_requests");
            }
            let mut out = Vec::with_capacity(page_groups.len());
            for &gid in page_groups {
                let grp_asgs: Vec<i64> = visible_asgs
                    .iter()
                    .filter(|a| a.assignment_group_id == Some(gid))
                    .map(|a| a.id)
                    .collect();
                let gj = av.assignment_group_json(&AssignmentGroupArgs {
                    group: gid,
                    includes: &eff_includes,
                    override_assignment_dates: override_dates,
                    exclude_response_fields: &excludes,
                    stringify_json_ids: stringify_ids,
                    assignments: &grp_asgs,
                    include_overrides: has_str(&eff_includes, "overrides"),
                    include_score_statistics: has_str(&eff_includes, "score_statistics"),
                    include_assessment_requests: can_assessment_reqs,
                    master_course_status: mc_status,
                    submissions: include_submission.then_some(&subs_by_asg),
                    observed_users,
                    empty_visibility_when_everyone: can_include_vis,
                })?;
                out.push(Value::Object(gj));
            }
            Ok::<Vec<Value>, ProjectionError>(out)
        })
        .await?;

    if include_submission {
        splice_full_submissions(&call, me, course.id, &mut body, &subs_by_asg, &includes, &excludes).await?;
    }

    refresh_legacy_statistics(&call, course.id, course.root_account_id, &rows, &body).await?;
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

/// Replaces each rendered assignment's `submission` with the full
/// `submission_json(params[:include])`, as `assignment_json` does in Rails
/// (including `read_state`'s mark_read). Only submissions of assignments
/// already in the output are rendered.
async fn splice_full_submissions(
    call: &Call,
    viewer: Option<i64>,
    course_id: i64,
    body: &mut [Value],
    subs_by_asg: &HashMap<i64, Vec<i64>>,
    includes: &[String],
    excludes: &[String],
) -> Result<(), Fallback> {
    let asg_of = |a: &Value| a.get("id").and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
    let mut asg_ids = Vec::new();
    let mut sub_ids = Vec::new();
    let mut slots = Vec::new();
    for item in body {
        let assignments = if item.get("assignments").is_some_and(Value::is_array) {
            item["assignments"].as_array_mut().unwrap().as_mut_slice()
        } else {
            std::slice::from_mut(item)
        };
        for a in assignments {
            let Some(aid) = asg_of(a) else { continue };
            let Some(slot) = a.get_mut("submission") else { continue };
            let ids = subs_by_asg.get(&aid).map(Vec::as_slice).unwrap_or(&[]);
            asg_ids.push(aid);
            sub_ids.extend_from_slice(ids);
            slots.push((slot, ids));
        }
    }
    let rendered = crate::routes::submissions::reads::render_submissions_for_viewer(
        call, viewer, course_id, &sub_ids, &asg_ids, &[], includes, None, excludes, false, &[],
    ).await?;
    for (slot, ids) in slots {
        *slot = if slot.is_array() {
            Value::Array(ids.iter().filter_map(|sid| rendered.get(sid).cloned()).collect())
        } else {
            ids.first().and_then(|sid| rendered.get(sid).cloned()).unwrap_or(Value::Null)
        };
    }
    Ok(())
}

async fn assignments_action(
    call: Call,
    raw: String,
    raw_group: Option<String>,
    lang: Option<String>,
) -> Outcome {
    assignments_action_for_user(call, raw, raw_group, None, lang).await
}

pub(super) async fn assignments_action_for_user(
    call: Call,
    raw: String,
    raw_group: Option<String>,
    target_user: Option<i64>,
    lang: Option<String>,
) -> Outcome {
    let params = &call.params;
    let search_term = params.get("search_term").filter(|t| !t.is_empty());
    let bucket_param: Option<String> = match params.value("bucket") {
        None | Some(Param::Null) | Some(Param::Bool(false)) => None,
        Some(p) => Some(p.text().map(str::to_string).unwrap_or_else(|| {
            serde_json::to_string(&param_to_json(p).unwrap_or(Value::Null)).unwrap_or_default()
        })),
    };
    let new_quizzes_truthy = matches!(
        params.value("new_quizzes"),
        Some(p) if !matches!(p, Param::Null | Param::Bool(false))
    );
    let order_by = params.get("order_by").filter(|o| !o.is_empty());
    english(&call, lang.as_deref()).await?;
    if let Some(res) = require_user(&call)? {
        return Ok(res);
    }
    let course = match find_course(&call, &raw).await? {
        Ok(c) => c,
        Err(res) => return Ok(res),
    };
    english_context(&call, &course).await?;

    let token = call
        .ctx
        .login
        .as_ref()
        .is_some_and(|l| matches!(l.source, Source::Token(_)));

    let pool = call.ctx.app.db.default_pool();
    let me = call.ctx.login.as_ref().map(|l| l.user.id);
    let subject = target_user.or(me);
    let now = call.ctx.clock.now_naive();

    let mut scope_users: Vec<UserId> = subject.map(UserId).into_iter().collect();
    if let Some(uid) = me {
        if !scope_users.contains(&UserId(uid)) {
            scope_users.push(UserId(uid));
        }
    }
    let scope = GroupScope {
        users: scope_users,
        courses: vec![CourseId(course.id)],
        ..Default::default()
    };
    let mut perm = CwPerm::load(&call, &scope, &CourseworkScope::default()).await?;
    let (allowed, read_as_admin, can_manage_asgs, can_include_vis, can_manage_grades, me_read_as_admin, me_read_roster) = perm
        .ask(|p| {
            let c = &p.facts.courses[&CourseId(course.id)];
            let can = |r: &str| p.grants(c, subject.map(UserId), r);
            let gran = can("manage_assignments_add")
                || can("manage_assignments_edit")
                || can("manage_assignments_delete");
            let me_u = me.map(UserId);
            (
                can("read"),
                can("read_as_admin"),
                gran,
                can("read_as_admin") || can("manage_grades") || gran,
                can("manage_grades"),
                p.grants(c, me_u, "read_as_admin"),
                p.grants(c, me_u, "read_roster"),
            )
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let page_num: i64 = params
        .get("page")
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    if token && page_num <= 1 {
        if let Some(uid) = me {
            let _ = canvas_db::courses_rows::log_course_asset_access(
                pool,
                uid,
                course.id,
                course.root_account_id,
                &format!("assignments:course_{}", course.id),
                "assignments",
                "other",
                None,
                None,
                now,
            )
            .await;
        }
    }

    // `scope.where(assignment_group_id:)` when present; `Some(None)` matches no row
    let raw_group_filter = raw_group.as_deref().or_else(|| params.get("assignment_group_id")).filter(|g| !g.is_empty());
    let group_id_filter: Option<Option<i64>> = raw_group_filter.map(crate::api::find::where_id);

    let raw_asg_ids = ruby_array(params, "assignment_ids");
    let filter_asg_ids = parse_assignment_ids(params)?;
    if let Some(ref ids) = filter_asg_ids {
        if ids.len() > 100 {
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "message": "Request contains too many assignment_ids.  Limit 100" }),
            ));
        }
    }

    let new_quiz_ids: Option<std::collections::HashSet<i64>> = if new_quizzes_truthy {
        Some(
            canvas_db::assignments_store::course_new_quizzes_assignment_ids(pool, course.id)
                .await?
                .into_iter()
                .collect(),
        )
    } else {
        None
    };

    let can_see_unpublished = read_as_admin || can_manage_asgs;
    let mut list = adb::course_active_assignments(pool, course.id).await?;
    let search_lower = search_term.map(str::to_lowercase);
    list.retain(|a| {
        if !can_see_unpublished && a.workflow_state != "published" {
            return false;
        }
        if let Some(ref needle) = search_lower {
            let title = a.title.as_deref().unwrap_or("").to_lowercase();
            if !title.contains(needle.as_str()) {
                return false;
            }
        }
        true
    });

    if let Some(ref bucket) = bucket_param {
        const VALID_BUCKETS: &[&str] = &[
            "past",
            "overdue",
            "undated",
            "ungraded",
            "unsubmitted",
            "upcoming",
            "future",
        ];
        if !VALID_BUCKETS.contains(&bucket.as_str()) {
            let msg = "bucket name must be one of the following: past, overdue, undated, ungraded, unsubmitted, upcoming, future";
            return Ok(call.enc.render(
                StatusCode::BAD_REQUEST,
                json!({ "errors": { "bucket": [{ "attribute": "bucket", "type": msg, "message": msg }] } }),
            ));
        }
        let student_ids: Vec<i64> = if target_user.is_some() && target_user != me {
            target_user.into_iter().collect()
        } else if me_read_as_admin {
            if let Some(uid) = me {
                let vis_rows = canvas_db::gradebook_rows::user_course_visibilities(pool, course.id, uid).await?;
                let vis = canvas_db::gradebook_rows::EnrollmentVisibilityFilter::from_rights(
                    uid,
                    &vis_rows,
                    me_read_roster,
                    true,
                );
                canvas_db::gradebook_rows::visible_student_user_ids(pool, course.id, false, false, &vis).await?
            } else {
                Vec::new()
            }
        } else if let Some(uid) = me {
            let obs = adb::observed_student_ids(pool, course.id, uid).await?;
            if !obs.is_empty() {
                obs
            } else {
                vec![uid]
            }
        } else {
            Vec::new()
        };
        let cand_ids: Vec<i64> = list.iter().map(|a| a.id).collect();
        let sub_rows = canvas_db::assignments_store::bucket_student_submissions(
            pool,
            course.id,
            &cand_ids,
            &student_ids,
            false,
        )
        .await?;
        let week_later = now + chrono::Duration::days(7);
        let expects_sub = |st: Option<&str>, extra: &[&str]| -> bool {
            let Some(s) = st else { return false };
            if s.is_empty() {
                return false;
            }
            !matches!(s, "none" | "not_graded" | "on_paper" | "wiki_page") && !extra.contains(&s)
        };
        let not_submitted_or_graded = |r: &canvas_db::assignments_store::BucketSubmissionRow| -> bool {
            r.submission_type.is_none()
                && (r.score.is_none() || r.workflow_state != "graded")
                && r.excused != Some(true)
        };
        let needs_grading = |r: &canvas_db::assignments_store::BucketSubmissionRow| -> bool {
            r.submission_type.is_some()
                && r.excused != Some(true)
                && (r.workflow_state == "pending_review"
                    || (matches!(r.workflow_state.as_str(), "submitted" | "graded")
                        && (r.score.is_none() || r.grade_matches_current_submission == Some(false))))
        };
        let mut matched_asg_ids: std::collections::HashSet<i64> = std::collections::HashSet::new();
        let mut overdue_candidates: HashMap<i64, Vec<i64>> = HashMap::new();
        for r in &sub_rows {
            let ok = match bucket.as_str() {
                "past" => r.cached_due_date.is_some_and(|d| d < now),
                "overdue" => {
                    r.cached_due_date.is_some_and(|d| d < now)
                        && expects_sub(r.submission_types.as_deref(), &["external_tool", "online_quiz", "attendance"])
                        && not_submitted_or_graded(r)
                }
                "undated" => r.cached_due_date.is_none(),
                "ungraded" => expects_sub(r.submission_types.as_deref(), &["external_tool"]) && needs_grading(r),
                "unsubmitted" => {
                    expects_sub(r.submission_types.as_deref(), &["external_tool"]) && not_submitted_or_graded(r)
                }
                "upcoming" => r.cached_due_date.is_some_and(|d| d >= now && d <= week_later),
                "future" => r.cached_due_date.is_none_or(|d| d >= now),
                _ => false,
            };
            if ok {
                if bucket == "overdue" {
                    overdue_candidates.entry(r.assignment_id).or_default().push(r.user_id);
                } else {
                    matched_asg_ids.insert(r.assignment_id);
                }
            }
        }
        if bucket == "overdue" && !overdue_candidates.is_empty() {
            let ov_asg_ids: Vec<i64> = overdue_candidates.keys().copied().collect();
            let mut ov_users: Vec<i64> = overdue_candidates.values().flatten().copied().collect();
            ov_users.sort_unstable();
            ov_users.dedup();
            let ov_need = AssignmentNeed {
                course: Some(course.id),
                assignments: ov_asg_ids.clone(),
                viewer: me,
                ..AssignmentNeed::default()
            };
            let ov_rows = AssignmentRows::load(pool, &ov_need, call.ctx.domain_root_account.id, now).await?;
            let (mut gs, cw) = ov_rows.policy_scopes(me, call.ctx.domain_root_account.id);
            for uid in &ov_users {
                if !gs.users.contains(&UserId(*uid)) {
                    gs.users.push(UserId(*uid));
                }
            }
            let mut ov_perm = CwPerm::load(&call, &gs, &cw).await?;
            let submittable = ov_perm
                .ask(|p| {
                    let mut out = std::collections::HashSet::new();
                    for (&aid, uids) in &overdue_candidates {
                        if let Some(af) = p.facts.coursework.assignments.get(&aid) {
                            if uids.iter().any(|&uid| p.grants(af, Some(UserId(uid)), "submit")) {
                                out.insert(aid);
                            }
                        }
                    }
                    out
                })
                .await?;
            matched_asg_ids = submittable;
        }
        list.retain(|a| matched_asg_ids.contains(&a.id));
    }

    list.retain(|a| {
        if params.has("post_to_sis") && a.post_to_sis != params.boolean("post_to_sis") {
            return false;
        }
        if let Some(ref nq) = new_quiz_ids {
            if !nq.contains(&a.id) {
                return false;
            }
        }
        if params.boolean("exclude_checkpoints") && a.has_sub_assignments {
            return false;
        }
        if let Some(gid) = group_id_filter {
            if gid.is_none() || a.assignment_group_id != gid {
                return false;
            }
        }
        if let Some(ref ids) = filter_asg_ids {
            if !ids.contains(&Some(a.id)) {
                return false;
            }
        }
        true
    });

    if order_by == Some("due_at") {
        // admins: `with_latest_due_date` (assignment or any overridden override date);
        // others: `with_user_due_date`, an inner join to their own submission
        let ids: Vec<i64> = list.iter().map(|a| a.id).collect();
        let due: std::collections::HashMap<i64, Option<NaiveDateTime>> = if read_as_admin {
            canvas_db::assignments_store::latest_due_dates(pool, &ids).await?.into_iter().collect()
        } else {
            let uid = subject.expect("require_user");
            canvas_db::assignments_store::user_cached_due_dates(pool, &ids, uid).await?.into_iter().collect()
        };
        list.retain(|a| due.contains_key(&a.id));
        list.sort_by(|a, b| {
            let (da, db) = (due[&a.id], due[&b.id]);
            // ORDER BY ... ASC puts NULLs last
            da.is_none()
                .cmp(&db.is_none())
                .then_with(|| da.cmp(&db))
                .then_with(|| {
                    let ta = a.title.as_deref().unwrap_or("").to_lowercase();
                    let tb = b.title.as_deref().unwrap_or("").to_lowercase();
                    canvas_core::icu_collation::collation_key(&ta)
                        .cmp(&canvas_core::icu_collation::collation_key(&tb))
                        .then_with(|| ta.cmp(&tb))
                })
                .then_with(|| a.group_position.unwrap_or(i32::MAX).cmp(&b.group_position.unwrap_or(i32::MAX)))
                .then_with(|| a.position.unwrap_or(i32::MAX).cmp(&b.position.unwrap_or(i32::MAX)))
                .then_with(|| a.id.cmp(&b.id))
        });
    } else if order_by == Some("name") {
        list.sort_by(|a, b| {
            let ta = a.title.as_deref().unwrap_or("").to_lowercase();
            let tb = b.title.as_deref().unwrap_or("").to_lowercase();
            canvas_core::icu_collation::collation_key(&ta)
                .cmp(&canvas_core::icu_collation::collation_key(&tb))
                .then_with(|| ta.cmp(&tb))
                .then_with(|| a.group_position.unwrap_or(i32::MAX).cmp(&b.group_position.unwrap_or(i32::MAX)))
                .then_with(|| a.position.unwrap_or(i32::MAX).cmp(&b.position.unwrap_or(i32::MAX)))
                .then_with(|| a.id.cmp(&b.id))
        });
    } else {
        list.sort_by_key(|a| (a.group_position.unwrap_or(i32::MAX), a.position.unwrap_or(i32::MAX), a.id));
    }

    let all_ids: Vec<i64> = list.iter().map(|a| a.id).collect();
    let visible_ids: Vec<i64> = if !can_see_unpublished && !all_ids.is_empty() {
        let vis_need = AssignmentNeed {
            course: Some(course.id),
            assignments: all_ids.clone(),
            viewer: subject,
            ..AssignmentNeed::default()
        };
        let vis_rows = AssignmentRows::load(pool, &vis_need, call.ctx.domain_root_account.id, now).await?;
        let (gs, cw) = vis_rows.policy_scopes(subject, call.ctx.domain_root_account.id);
        let mut vp = CwPerm::load(&call, &gs, &cw).await?;
        let ek = encryption_key(&call)?.to_string();
        let jk = jwt_encryption_key()?;
        vp.ask(|p| {
            let enrolled_in_course = subject.is_some_and(|uid| {
                p.facts.coursework.cw_enrollments.iter().any(|e| {
                    e.course_id == CourseId(course.id)
                        && e.user_id == UserId(uid)
                        && !matches!(e.workflow_state.as_str(), "deleted" | "rejected" | "inactive")
                })
            });
            if !enrolled_in_course {
                return Ok(all_ids.clone());
            }
            let mut v = view(&call, p, &vis_rows.base);
            v.viewer = subject;
            let av = AssignmentView {
                view: &v,
                rows: &vis_rows,
                encryption_key: &ek,
                jwt_key: jk,
            };
            Ok::<Vec<i64>, ProjectionError>(
                all_ids
                    .iter()
                    .copied()
                    .filter(|id| av.assignment_visible_to_viewer_with_observed(&vis_rows.assignments[id], subject))
                    .collect(),
            )
        })
        .await??
    } else {
        all_ids
    };

    let page = Page::from_params(params, visible_ids.len()).ok_or(Fallback::INVALID_PAGE)?;
    let page_asgs = page.slice(&visible_ids);
    let mut course_param = canvas_core::id::GlobalId(course.id).to_param();
    if let Some(uid) = target_user.filter(|&u| GlobalId(u).shard() != 0) {
        // `user_index` paginates inside `@user.shard.activate`
        let login = canvas_db::default_shard_id(call.ctx.app.db.default_pool()).await?;
        let rel = canvas_db::shards::relative_to(course.id, login, GlobalId(uid).shard()).unwrap_or(course.id);
        course_param = GlobalId(rel).to_param();
    }
    let base_url = match raw_group_filter {
        Some(g) => format!(
            "{}/api/v1/courses/{course_param}/assignment_groups/{}/assignments",
            call.origin,
            crate::routes::pages::json::escape_url_segment(g)
        ),
        None => format!("{}/api/v1/courses/{course_param}/assignments", call.origin),
    };
    let link = page.link_header(&base_url, params);

    if let Some(ref raw_ids) = raw_asg_ids {
        if page_asgs.len() != raw_ids.len() {
            let present: Vec<String> = page_asgs.iter().map(|id| id.to_string()).collect();
            let invalid: Vec<&str> = raw_ids
                .iter()
                .map(String::as_str)
                .filter(|id| !present.iter().any(|p| p == id))
                .collect();
            // `Api.paginate` ran first, so the 400 carries its Link header
            return Ok(api::with_link(
                call.enc.render(
                    StatusCode::BAD_REQUEST,
                    json!({ "message": format!("Invalid assignment_ids: {}", invalid.join(",")) }),
                ),
                &link,
            ));
        }
    }

    let includes = ruby_array(params, "include").unwrap_or_default();
    // Note: Rails `AssignmentsApiController#index` does NOT pass `include_peer_review`
    // to `assignment_json` (unlike `show`/`create`/`update` and `assignment_groups`).
    let include_peer_review = false;
    let include_submission = has_str(&includes, "submission");
    let observed_users = include_submission && has_str(&includes, "observed_users");
    let override_dates = if params.has("override_assignment_dates") {
        params.boolean("override_assignment_dates")
    } else {
        true
    };
    let needs_grading_by_section = params.boolean("needs_grading_count_by_section");
    let include_all_dates = has_str(&includes, "all_dates");
    let include_overrides = has_str(&includes, "overrides") && can_manage_asgs;
    let include_visibility = has_str(&includes, "assignment_visibility") && can_include_vis;

    let mut subs_by_asg: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut sub_ids_to_load: Vec<i64> = Vec::new();
    if include_submission && !page_asgs.is_empty() {
        if let Some(uid) = me {
            let mut sub_users = vec![uid];
            if observed_users {
                sub_users.extend(adb::observed_student_ids(pool, course.id, uid).await?);
                sub_users.sort();
                sub_users.dedup();
            }
            let subs = adb::submissions_for_assignments_and_users(pool, course.id, page_asgs, &sub_users).await?;
            for s in subs {
                sub_ids_to_load.push(s.id);
                subs_by_asg.entry(s.assignment_id).or_default().push(s.id);
            }
        }
    }

    let need = AssignmentNeed {
        course: Some(course.id),
        assignments: page_asgs.to_vec(),
        submissions: sub_ids_to_load,
        viewer: subject,
        include_needs_grading: can_manage_grades,
        include_needs_grading_by_section: can_manage_grades && needs_grading_by_section,
        include_visibility,
        include_score_statistics: has_str(&includes, "score_statistics"),
        include_peer_review,
        ..AssignmentNeed::default()
    };
    let mut rows = AssignmentRows::load(pool, &need, call.ctx.domain_root_account.id, now).await?;
    rows.defer_submissions = include_submission;
    if GlobalId(course.id).shard() != target_user.map_or(0, |u| GlobalId(u).shard()) {
        // `DatesOverridable.preload_override_data_for_objects` runs on the
        // active shard with the course shard's assignment ids: no overrides.
        rows.association_overrides = Some(std::mem::take(&mut rows.overrides));
    }
    crate::user_content::prerender_assignments(&call, &mut rows, subject).await;

    let mc_status = if read_as_admin { master_course_status(call.ctx.app.db.login_pool(), &rows, course.id).await? } else { None };

    if let Some(d) = rows.discussion_rows.as_deref_mut() {
        crate::user_content::prerender_discussions(&call, d, subject).await;
    }
    let (mut gscope, cw_scope) = rows.policy_scopes(subject, call.ctx.domain_root_account.id);
    if let Some(uid) = me {
        if !gscope.users.contains(&UserId(uid)) {
            gscope.users.push(UserId(uid));
        }
    }
    let files = rows.discussion_files_scope(subject, call.ctx.domain_root_account.id);
    let mut perm = CwPerm::load_with_files(&call, &gscope, &cw_scope, files).await?;
    let enc_key = encryption_key(&call)?.to_string();
    let jwt_key = jwt_encryption_key()?;

    let mut body = perm
        .project(&call, &mut rows, subject, |p, rows| {
            let mut v = view(&call, p, &rows.base);
            v.viewer = subject;
            let av = AssignmentView {
                view: &v,
                rows,
                encryption_key: &enc_key,
                jwt_key,
            };
            let mut out = Vec::with_capacity(page_asgs.len());
            for &aid in page_asgs {
                let sub = if include_submission {
                    if observed_users {
                        let slice = subs_by_asg.get(&aid).map(Vec::as_slice).unwrap_or(&[]);
                        Some(AssignmentSubmission::Many(slice))
                    } else {
                        subs_by_asg
                            .get(&aid)
                            .and_then(|v| v.first().copied())
                            .map(AssignmentSubmission::One)
                    }
                } else {
                    None
                };
                let mut aj = av.assignment_json(&AssignmentArgs {
                    assignment: aid,
                    include_discussion_topic: true,
                    include_all_dates,
                    override_dates,
                    needs_grading_count_by_section: needs_grading_by_section,
                    include_can_edit: has_str(&includes, "can_edit"),
                    include_visibility,
                    visibility_requires_published: true,
                    include_score_statistics: has_str(&includes, "score_statistics"),
                    include_overrides,
                    include_ab_guid: has_str(&includes, "ab_guid"),
                    include_checkpoints: has_str(&includes, "checkpoints"),
                    include_peer_review,
                    master_course_status: mc_status,
                    submission: sub,
                    submission_includes: &includes,
                    ..AssignmentArgs::default()
                })?;
                if let Some(ref b) = bucket_param {
                    aj.insert("bucket".into(), Value::String(b.clone()));
                }
                out.push(Value::Object(aj));
            }
            Ok::<Vec<Value>, ProjectionError>(out)
        })
        .await?;

    if include_submission {
        splice_full_submissions(&call, subject, course.id, &mut body, &subs_by_asg, &includes, &[]).await?;
    }
    refresh_legacy_statistics(&call, course.id, course.root_account_id, &rows, &body).await?;
    if let Some(uid) = target_user.filter(|&u| GlobalId(u).shard() != 0) {
        let login = canvas_db::default_shard_id(call.ctx.app.db.default_pool()).await?;
        for item in &mut body {
            render_on_user_shard(item, login, GlobalId(uid).shard());
        }
    }
    Ok(api::with_link(call.json(Value::Array(body)), &link))
}

/// `assignments_api#user_index` renders inside `@user.shard.activate`, so
/// Switchman prints ids, and the ids in urls, relative to the user's shard.
fn render_on_user_shard(item: &mut Value, login: i64, shard: i64) {
    let rel = |id: i64| canvas_db::shards::relative_to(id, login, shard).unwrap_or(id);
    let Some(obj) = item.as_object_mut() else { return };
    for key in ["id", "assignment_group_id", "course_id"] {
        let out: Option<Value> = match obj.get(key) {
            Some(Value::Number(n)) => n.as_i64().map(|id| rel(id).into()),
            Some(Value::String(t)) => t.parse::<i64>().ok().map(|id| rel(id).to_string().into()),
            _ => None,
        };
        if let Some(v) = out {
            obj.insert(key.into(), v);
        }
    }
    // `course_assignment_url(@context.id, ...)` vs record-based helpers.
    for (key, full_course) in [("html_url", true), ("submissions_download_url", false)] {
        let Some(url) = obj.get(key).and_then(Value::as_str).map(str::to_owned) else { continue };
        let Some(start) = url.find("/courses/") else { continue };
        let rest = &url[start + "/courses/".len()..];
        let mut parts = rest.splitn(3, '/');
        let (Some(c), Some("assignments"), Some(a)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let a_seg = a.split(['?', '/']).next().unwrap_or(a);
        let (Some(cid), Some(aid)) = (parse_param(c), parse_param(a_seg)) else { continue };
        let c_out = if full_course { rel(cid).to_string() } else { GlobalId(rel(cid)).to_param() };
        let tail = &rest[c.len() + "/assignments/".len() + a_seg.len()..];
        let new_url = format!("{}/courses/{c_out}/assignments/{}{tail}", &url[..start], GlobalId(rel(aid)).to_param());
        obj.insert(key.into(), new_url.into());
    }
}

/// A login-relative id from a url segment (`2~1` or a full id).
fn parse_param(seg: &str) -> Option<i64> {
    match seg.split_once('~') {
        Some((sh, local)) => Some(canvas_db::shards::global_id(sh.parse().ok()?, local.parse().ok()?)),
        None => seg.parse().ok(),
    }
}

/// `setup_master_course_restrictions`' status once the caller has checked `read_as_admin`.
async fn master_course_status(
    login: &canvas_db::PgPool,
    rows: &AssignmentRows,
    course_id: i64,
) -> Result<Option<canvas_serializers::assignment::MasterCourseStatus>, Fallback> {
    use canvas_serializers::assignment::MasterCourseStatus;
    use canvas_db::page_env_store::{BlueprintStatus, course_blueprint_status};
    // Rails checks subscriptions on the active shard, outside the course
    // shard scope used to load assignments.
    if GlobalId(course_id).shard() != 0 {
        return Ok(match course_blueprint_status(login, course_id).await? {
            BlueprintStatus::Master => Some(MasterCourseStatus::Master),
            BlueprintStatus::Child => Some(MasterCourseStatus::Child),
            BlueprintStatus::None => None,
        });
    }
    Ok(rows.course_extras.get(&course_id).and_then(|ce| {
        if ce.is_master_course {
            Some(MasterCourseStatus::Master)
        } else if ce.is_child_course {
            Some(MasterCourseStatus::Child)
        } else {
            None
        }
    }))
}
