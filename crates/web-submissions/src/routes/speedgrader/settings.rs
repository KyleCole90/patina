//! `POST /courses/{course_id}/gradebook/speed_grader_settings`
//! (`GradebooksController#speed_grader_settings`)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use canvas_core::yaml::{self, Value as Yaml};
use canvas_db::speedgrader_rows as db;
use serde_json::{Map, Value, json};

use super::common::{
    Outcome, decode_user_prefs, deep_merge_map, ensure_section_view_filter_enabled,
    get_gradebook_settings, not_found, param_i64_list, param_list_strings, parse_id_or_404,
    pref_set, require_user, set_gradebook_settings, value_to_boolean,
};
use crate::AppState;
use crate::api::{self, Call};

pub async fn speed_grader_settings(
    State(app): State<AppState>,
    Path(course_id): Path<String>,
    req: Request,
) -> Response {
    // `head :ok` types the empty body with the request's first format.
    let mime = match crate::api::format::request_formats(req.headers(), crate::api::format::Format::None).first() {
        Some(&"json") => Some("application/json"),
        Some(&"html") => Some("text/html"),
        Some(&"js") => Some("text/javascript"),
        Some(&"xml") => Some("application/xml"),
        _ => None,
    };
    let xhr = crate::page::error_pages::is_xhr(req.headers());
    let mut res = api::serve_json(app, req, move |call| settings_action(call, course_id)).await;
    if res.status() == StatusCode::OK && !res.headers().contains_key(axum::http::header::CONTENT_TYPE) {
        if let Some(m) = mime {
            res.headers_mut().insert(axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static(m));
        }
    }
    crate::routes::auth::login_redirect::cache_buster_after_action(xhr, res)
}

async fn settings_action(call: Call, course_raw: String) -> Outcome {
    let me = match require_user(&call) {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let Some(cid) = parse_id_or_404(&course_raw) else {
        return Ok(not_found(&call));
    };
    let pool = call.ctx.app.db.default_pool();
    let Some(course) = db::course_by_id(pool, cid).await? else {
        return Ok(not_found(&call));
    };
    let users = db::users_by_ids(pool, &[me]).await?;
    let Some(user) = users.first() else {
        return Ok(not_found(&call));
    };
    let now = call.ctx.clock.now_naive();
    let mut current_prefs_raw = user.preferences.clone();

    // 1. `enable_speedgrader_grade_by_question`
    if let Some(p) = call.params.value("enable_speedgrader_grade_by_question") {
        let grade_by_q = value_to_boolean(p);
        let mut prefs = decode_user_prefs(current_prefs_raw.as_deref())?;
        pref_set(
            &mut prefs,
            "enable_speedgrader_grade_by_question",
            Yaml::Bool(grade_by_q),
        );
        let encoded = yaml::encode(&Yaml::Hash(prefs));
        // write-safety: the same preferences; Rails' rerun writes the same
        db::update_user_preferences_yaml(pool, me, &encoded, now).await?;
        current_prefs_raw = Some(encoded);
    }

    let course_gid = super::common::global_id(pool, course.id).await?;

    // 2. `selected_section_id`
    if let Some(raw_sec) = call.params.get("selected_section_id") {
        let section_to_show: Value = if raw_sec == "all" {
            Value::Null
        } else if let Some(sid) = parse_id_or_404(raw_sec) {
            let valid = db::valid_active_section_ids(pool, course.id, &[sid]).await?;
            if valid.is_empty() {
                Value::Null
            } else {
                Value::String(raw_sec.to_string())
            }
        } else {
            Value::Null
        };

        let mut context_settings =
            get_gradebook_settings(pool, me, current_prefs_raw.as_deref(), course_gid).await?;
        let mut filter_patch = Map::new();
        let mut inner = Map::new();
        inner.insert("section_id".into(), section_to_show.clone());
        filter_patch.insert("filter_rows_by".into(), Value::Object(inner));
        deep_merge_map(&mut context_settings, filter_patch);

        if section_to_show.as_str().is_some_and(|s| !s.is_empty()) {
            ensure_section_view_filter_enabled(&mut context_settings);
        }
        // write-safety: the same section setting; Rails' rerun writes the same
        set_gradebook_settings(
            pool,
            me,
            current_prefs_raw.as_deref(),
            course_gid,
            &context_settings,
            now,
        )
        .await?;
        // Refresh cached prefs raw in case `:external` was written
        if let Some(u) = db::users_by_ids(pool, &[me]).await?.into_iter().next() {
            current_prefs_raw = u.preferences;
        }
    }

    // 3. `selected_section_ids` (toggle mode)
    if call.params.value("selected_section_ids").is_some()
        || !call.params.list("selected_section_ids").is_empty()
    {
        let mut context_settings =
            get_gradebook_settings(pool, me, current_prefs_raw.as_deref(), course_gid).await?;
        let current_sections: Vec<String> = context_settings
            .get("filter_rows_by")
            .and_then(|v| v.get("section_ids"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| match x {
                        Value::String(s) => Some(s.clone()),
                        Value::Number(n) => Some(n.to_string()),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();

        let sections_to_show: Value = if call.params.get("selected_section_ids") == Some("all") {
            Value::Null
        } else {
            let selected_ids = param_i64_list(&call.params, "selected_section_ids");
            let valid_ids: Vec<String> = db::valid_active_section_ids(pool, course.id, &selected_ids)
                .await?
                .into_iter()
                .map(|id| id.to_string())
                .collect();

            let mut list = current_sections;
            for id in valid_ids {
                if let Some(pos) = list.iter().position(|x| x == &id) {
                    list.remove(pos);
                } else {
                    list.push(id);
                }
            }
            // uniq preserving order
            let mut seen = std::collections::HashSet::new();
            list.retain(|x| seen.insert(x.clone()));
            json!(list)
        };

        let mut filter_patch = Map::new();
        let mut inner = Map::new();
        inner.insert("section_ids".into(), sections_to_show.clone());
        filter_patch.insert("filter_rows_by".into(), Value::Object(inner));
        deep_merge_map(&mut context_settings, filter_patch);

        if sections_to_show.as_array().is_some_and(|a| !a.is_empty()) {
            ensure_section_view_filter_enabled(&mut context_settings);
        }
        set_gradebook_settings(
            pool,
            me,
            current_prefs_raw.as_deref(),
            course_gid,
            &context_settings,
            now,
        )
        .await?;
        if let Some(u) = db::users_by_ids(pool, &[me]).await?.into_iter().next() {
            current_prefs_raw = u.preferences;
        }
    }

    // 4. `checkboxed_selected_section_ids` (replace mode)
    if call.params.value("checkboxed_selected_section_ids").is_some()
        || !call.params.list("checkboxed_selected_section_ids").is_empty()
    {
        let mut context_settings =
            get_gradebook_settings(pool, me, current_prefs_raw.as_deref(), course_gid)
                .await
                .map_err(crate::api::Fallback::after_write)?;

        let raw_strs = param_list_strings(&call.params, "checkboxed_selected_section_ids");
        let sections_to_show: Value =
            if call.params.get("checkboxed_selected_section_ids") == Some("all")
                || (raw_strs.len() == 1 && raw_strs[0] == "all")
            {
                Value::Null
            } else {
                let selected_ids: Vec<i64> = raw_strs
                    .iter()
                    .filter_map(|s| s.trim().parse::<i64>().ok())
                    .collect();
                let valid_ids: Vec<String> =
                    db::valid_active_section_ids(pool, course.id, &selected_ids)
                        .await?
                        .into_iter()
                        .map(|id| id.to_string())
                        .collect();
                json!(valid_ids)
            };

        let mut filter_patch = Map::new();
        let mut inner = Map::new();
        inner.insert("section_ids".into(), sections_to_show.clone());
        filter_patch.insert("filter_rows_by".into(), Value::Object(inner));
        deep_merge_map(&mut context_settings, filter_patch);

        if sections_to_show.as_array().is_some_and(|a| !a.is_empty()) {
            ensure_section_view_filter_enabled(&mut context_settings);
        }
        set_gradebook_settings(
            pool,
            me,
            current_prefs_raw.as_deref(),
            course_gid,
            &context_settings,
            now,
        )
        .await?;
    }

    Ok(StatusCode::OK.into_response())
}
