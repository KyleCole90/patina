//! `Lti::IMS::ToolSettingController` (`show` and `update`):
//! - `GET/PUT /api/lti/tool_settings/{tool_setting_id}[.json]`
//! - `GET/PUT /api/lti/tool_proxy/{tool_proxy_guid}/tool_setting[.json]`
//! - `GET/PUT /api/lti/tool_proxy/{tool_proxy_guid}/{accounts,courses}/{id}/tool_setting[.json]`
//! - `GET/PUT /api/lti/tool_proxy/{tool_proxy_guid}/{accounts,courses}/{id}/resource_link_id/{resource_link_id}/tool_setting[.json]`

use std::collections::HashSet;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use canvas_core::yaml;
use canvas_db::lti_rows::{self as db, ToolProxyRow, ToolSettingRow};
use serde_json::{Map, Value, json};

use super::Outcome;
use super::crypto::{self, validate_lti2_access_token, verify_oauth_request};
use super::ims_services::{ServiceCall, serve_lti_service, tool_proxy_allows_service};
use super::settings::yaml_to_json;
use crate::AppState;
use crate::api::Fallback;

const CT_FULL: &str = "application/vnd.ims.lti.v2.toolsettings+json";
const CT_SIMPLE: &str = "application/vnd.ims.lti.v2.toolsettings.simple+json";
const TOOL_SETTINGS_CONTEXT: &str = "http://purl.imsglobal.org/ctx/lti/v2/ToolSettings";
const SERVICE_NAMES: &[&str] = &[
    "ToolProxySettings",
    "ToolProxyBindingSettings",
    "LtiLinkSettings",
];

enum Target {
    ById(String),
    ByProxy {
        guid: String,
        context: Option<(&'static str, String)>,
        resource_link_id: Option<String>,
    },
}

fn accept_header(req: &Request) -> String {
    req.headers()
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string()
}

// ============================================================================
// Route entrypoints
// ============================================================================

pub async fn show_by_id(
    State(app): State<AppState>,
    Path(tool_setting_id): Path<String>,
    req: Request,
) -> Response {
    let accept = accept_header(&req);
    serve_lti_service(app, req, move |call| {
        show_action(call, accept, Target::ById(tool_setting_id))
    })
    .await
}

pub async fn update_by_id(
    State(app): State<AppState>,
    Path(tool_setting_id): Path<String>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| {
        update_action(call, Target::ById(tool_setting_id))
    })
    .await
}

pub async fn show_by_proxy(
    State(app): State<AppState>,
    Path(guid): Path<String>,
    req: Request,
) -> Response {
    let accept = accept_header(&req);
    serve_lti_service(app, req, move |call| {
        show_action(
            call,
            accept,
            Target::ByProxy {
                guid,
                context: None,
                resource_link_id: None,
            },
        )
    })
    .await
}

pub async fn update_by_proxy(
    State(app): State<AppState>,
    Path(guid): Path<String>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| {
        update_action(
            call,
            Target::ByProxy {
                guid,
                context: None,
                resource_link_id: None,
            },
        )
    })
    .await
}

pub async fn show_by_account(
    State(app): State<AppState>,
    Path((guid, account_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let accept = accept_header(&req);
    serve_lti_service(app, req, move |call| {
        show_action(
            call,
            accept,
            Target::ByProxy {
                guid,
                context: Some(("Account", account_id)),
                resource_link_id: None,
            },
        )
    })
    .await
}

pub async fn update_by_account(
    State(app): State<AppState>,
    Path((guid, account_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| {
        update_action(
            call,
            Target::ByProxy {
                guid,
                context: Some(("Account", account_id)),
                resource_link_id: None,
            },
        )
    })
    .await
}

pub async fn show_by_course(
    State(app): State<AppState>,
    Path((guid, course_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    let accept = accept_header(&req);
    serve_lti_service(app, req, move |call| {
        show_action(
            call,
            accept,
            Target::ByProxy {
                guid,
                context: Some(("Course", course_id)),
                resource_link_id: None,
            },
        )
    })
    .await
}

pub async fn update_by_course(
    State(app): State<AppState>,
    Path((guid, course_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| {
        update_action(
            call,
            Target::ByProxy {
                guid,
                context: Some(("Course", course_id)),
                resource_link_id: None,
            },
        )
    })
    .await
}

pub async fn show_by_account_link(
    State(app): State<AppState>,
    Path((guid, account_id, resource_link_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let accept = accept_header(&req);
    serve_lti_service(app, req, move |call| {
        show_action(
            call,
            accept,
            Target::ByProxy {
                guid,
                context: Some(("Account", account_id)),
                resource_link_id: Some(resource_link_id),
            },
        )
    })
    .await
}

pub async fn update_by_account_link(
    State(app): State<AppState>,
    Path((guid, account_id, resource_link_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| {
        update_action(
            call,
            Target::ByProxy {
                guid,
                context: Some(("Account", account_id)),
                resource_link_id: Some(resource_link_id),
            },
        )
    })
    .await
}

pub async fn show_by_course_link(
    State(app): State<AppState>,
    Path((guid, course_id, resource_link_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    let accept = accept_header(&req);
    serve_lti_service(app, req, move |call| {
        show_action(
            call,
            accept,
            Target::ByProxy {
                guid,
                context: Some(("Course", course_id)),
                resource_link_id: Some(resource_link_id),
            },
        )
    })
    .await
}

pub async fn update_by_course_link(
    State(app): State<AppState>,
    Path((guid, course_id, resource_link_id)): Path<(String, String, String)>,
    req: Request,
) -> Response {
    serve_lti_service(app, req, move |call| {
        update_action(
            call,
            Target::ByProxy {
                guid,
                context: Some(("Course", course_id)),
                resource_link_id: Some(resource_link_id),
            },
        )
    })
    .await
}

// ============================================================================
// Authentication & error responses
// ============================================================================

fn render_unauthorized(call: &ServiceCall) -> Response {
    call.json(StatusCode::UNAUTHORIZED, json!({ "error": "unauthorized" }))
}

fn render_unauthorized_api(call: &ServiceCall) -> Response {
    call.json(
        StatusCode::UNAUTHORIZED,
        json!({
            "status": "unauthorized",
            "errors": [{ "message": "unauthorized request" }],
        }),
    )
}

fn render_bad_request(call: &ServiceCall) -> Response {
    call.json(
        StatusCode::BAD_REQUEST,
        json!({
            "status": "bad_request",
            "errors": [{ "message": "bad_request" }],
        }),
    )
}

fn render_not_found(call: &ServiceCall) -> Response {
    call.json(
        StatusCode::NOT_FOUND,
        json!({
            "status": "not_found",
            "errors": [{ "message": "not_found" }],
        }),
    )
}

async fn authenticate(call: &ServiceCall) -> Result<Result<ToolProxyRow, Response>, Fallback> {
    let Some(auth_hdr) = call.authorization.as_deref() else {
        return Ok(Err(render_unauthorized(call)));
    };
    if let Some(raw_jwt) = auth_hdr.strip_prefix("Bearer ") {
        let token = match validate_lti2_access_token(raw_jwt, &call.host, call.now()) {
            Ok(t) => t,
            Err(_) => return Ok(Err(render_unauthorized(call))),
        };
        let Some(tp) = db::find_tool_proxy_by_guid(&call.pool, &token.sub).await? else {
            return Ok(Err(render_unauthorized(call)));
        };
        if tp.workflow_state != "active" {
            return Ok(Err(render_unauthorized(call)));
        }
        if !tool_proxy_allows_service(&tp.raw_data, SERVICE_NAMES, &call.method)? {
            return Ok(Err(render_unauthorized(call)));
        }
        if let Some(dk_id) = tp.developer_key_id {
            if let Some(dk) = db::find_developer_key(&call.pool, dk_id).await? {
                if dk.workflow_state != "active" {
                    return Ok(Err(render_unauthorized(call)));
                }
            }
        }
        return Ok(Ok(tp));
    }

    let Some(parsed) = crypto::parse_oauth_header(auth_hdr) else {
        return Ok(Err(render_unauthorized_api(call)));
    };
    let Some(tp) = db::find_tool_proxy_by_guid(&call.pool, &parsed.consumer_key).await? else {
        return Ok(Err(render_unauthorized_api(call)));
    };
    if verify_oauth_request(
        &call.method,
        &call.full_url,
        auth_hdr,
        call.content_type.as_deref(),
        &call.raw_body,
        &tp.shared_secret,
        call.now().timestamp(),
        true,
    )
    .is_err()
    {
        return Ok(Err(render_unauthorized_api(call)));
    }
    Ok(Ok(tp))
}

// ============================================================================
// ToolSetting resolution & serialization
// ============================================================================

async fn resolve_tool_setting(
    call: &ServiceCall,
    tp: &ToolProxyRow,
    target: &Target,
) -> Result<Result<ToolSettingRow, Response>, Fallback> {
    let shard = call.default_shard().await?;
    match target {
        Target::ById(raw_id) => {
            let clean = raw_id.strip_suffix(".json").unwrap_or(raw_id);
            let Ok(id) = call.local_id(clean, shard) else {
                return Ok(Err(render_not_found(call)));
            };
            let Some(ts) = db::find_tool_setting_by_id(&call.pool, tp.id, id).await? else {
                return Ok(Err(render_not_found(call)));
            };
            Ok(Ok(ts))
        }
        Target::ByProxy {
            guid,
            context,
            resource_link_id,
        } => {
            let resolved_ctx: Option<(&'static str, i64)> = match context {
                None => None,
                Some(("Account", raw_aid)) => {
                    let Ok(aid) = call.local_id(raw_aid, shard) else {
                        return Ok(Err(render_not_found(call)));
                    };
                    let exists = db::find_account(&call.pool, aid)
                        .await?
                        .is_some_and(|a| a.workflow_state != "deleted");
                    if !exists {
                        return Ok(Err(render_not_found(call)));
                    }
                    Some(("Account", aid))
                }
                Some(("Course", raw_cid)) => {
                    let Ok(cid) = call.local_id(raw_cid, shard) else {
                        return Ok(Err(render_not_found(call)));
                    };
                    let exists = db::find_course(&call.pool, cid)
                        .await?
                        .is_some_and(|c| c.workflow_state != "deleted");
                    if !exists {
                        return Ok(Err(render_not_found(call)));
                    }
                    Some(("Course", cid))
                }
                _ => return Ok(Err(render_not_found(call))),
            };
            if guid != &tp.guid {
                return Ok(Err(render_unauthorized(call)));
            }
            let (ct, cid) = match resolved_ctx {
                Some((t, i)) => (Some(t), Some(i)),
                None => (None, None),
            };
            let Some(ts) = db::find_tool_setting_by_scope(
                &call.pool,
                tp.id,
                ct,
                cid,
                resource_link_id.as_deref(),
            )
            .await?
            else {
                return Ok(Err(render_not_found(call)));
            };
            Ok(Ok(ts))
        }
    }
}

fn tool_setting_type(ts: &ToolSettingRow) -> &'static str {
    if ts
        .resource_link_id
        .as_deref()
        .is_some_and(|s| !s.is_empty())
    {
        "LtiLink"
    } else if ts.context_id.is_some() && ts.context_type.as_deref().is_some_and(|s| !s.is_empty()) {
        "ToolProxyBinding"
    } else {
        "ToolProxy"
    }
}

pub(super) fn decode_custom(raw: Option<&str>) -> Map<String, Value> {
    let Some(s) = raw.filter(|s| !s.trim().is_empty()) else {
        return Map::new();
    };
    let Ok(y) = yaml::decode(s) else {
        return Map::new();
    };
    match yaml_to_json(&y) {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

// ============================================================================
// `show` and `update`
// ============================================================================

async fn show_action(call: ServiceCall, accept: String, target: Target) -> Outcome {
    let tp = match authenticate(&call).await? {
        Ok(tp) => tp,
        Err(res) => return Ok(res),
    };

    let bubble = call
        .params
        .get("bubble")
        .filter(|s| !s.trim().is_empty());

    let valid_show = match bubble {
        None => true,
        Some("distinct") => true,
        Some("all") => accept.contains(CT_FULL),
        _ => false,
    };
    if !valid_show {
        return Ok(render_bad_request(&call));
    }

    let ts = match resolve_tool_setting(&call, &tp, &target).await? {
        Ok(ts) => ts,
        Err(res) => return Ok(res),
    };

    let mut res = if matches!(bubble, Some("all") | Some("distinct")) {
        let mut graph_items: Vec<(String, String, Map<String, Value>)> = Vec::new();
        let mut distinct: Option<HashSet<String>> = if bubble == Some("distinct") {
            Some(HashSet::new())
        } else {
            None
        };
        let mut current = Some(ts);
        while let Some(cur) = current {
            let kind = tool_setting_type(&cur);
            let url = format!("{}/api/lti/tool_settings/{}", call.origin, cur.id);
            let mut custom = decode_custom(cur.custom.as_deref());
            if let Some(ref mut seen) = distinct {
                custom.retain(|k, _| !seen.contains(k));
                for k in custom.keys() {
                    seen.insert(k.clone());
                }
            }
            graph_items.push((kind.to_string(), url, custom));

            current = match kind {
                "LtiLink" => {
                    db::find_tool_setting_by_scope(
                        &call.pool,
                        cur.tool_proxy_id,
                        cur.context_type.as_deref(),
                        cur.context_id,
                        None,
                    )
                    .await?
                }
                "ToolProxyBinding" => {
                    db::find_tool_setting_by_scope(&call.pool, cur.tool_proxy_id, None, None, None)
                        .await?
                }
                _ => None,
            };
        }

        if accept.contains(CT_FULL) {
            let graph: Vec<Value> = graph_items
                .into_iter()
                .map(|(t, id, c)| {
                    json!({
                        "@type": t,
                        "@id": id,
                        "custom": Value::Object(c),
                    })
                })
                .collect();
            call.json_ct(
                StatusCode::OK,
                json!({
                    "@context": TOOL_SETTINGS_CONTEXT,
                    "@graph": graph,
                }),
                CT_FULL,
            )
        } else if bubble == Some("distinct") && accept.contains(CT_SIMPLE) {
            let mut merged = Map::new();
            for (_, _, c) in graph_items.into_iter().rev() {
                for (k, v) in c {
                    merged.insert(k, v);
                }
            }
            call.json_ct(StatusCode::OK, Value::Object(merged), CT_SIMPLE)
        } else {
            call.json(StatusCode::OK, Value::Null)
        }
    } else if accept.contains(CT_FULL) {
        let kind = tool_setting_type(&ts);
        let url = format!("{}/api/lti/tool_settings/{}", call.origin, ts.id);
        let custom = decode_custom(ts.custom.as_deref());
        call.json_ct(
            StatusCode::OK,
            json!({
                "@context": TOOL_SETTINGS_CONTEXT,
                "@graph": [{
                    "@type": kind,
                    "@id": url,
                    "custom": Value::Object(custom),
                }],
            }),
            CT_FULL,
        )
    } else {
        let custom = decode_custom(ts.custom.as_deref());
        call.json_ct(StatusCode::OK, Value::Object(custom), CT_SIMPLE)
    };

    // Match Rails `content_type:` behavior (charset=utf-8 is fine or exact media type)
    if let Some(ct) = res.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()) {
        if ct == CT_FULL || ct == CT_SIMPLE {
            let with_charset = format!("{ct}; charset=utf-8");
            if let Ok(hv) = HeaderValue::from_str(&with_charset) {
                res.headers_mut().insert(header::CONTENT_TYPE, hv);
            }
        }
    }
    Ok(res)
}

async fn update_action(call: ServiceCall, target: Target) -> Outcome {
    let tp = match authenticate(&call).await? {
        Ok(tp) => tp,
        Err(res) => return Ok(res),
    };

    let body_json = super::lti_api::parse_json(&call.raw_body).map_err(crate::api::raised::before_write)?;

    let bubble_blank = call
        .params
        .get("bubble")
        .is_none_or(|s| s.trim().is_empty());
    let media_type = call
        .content_type
        .as_deref()
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    let valid_update = if !bubble_blank {
        false
    } else if media_type == CT_FULL {
        match &body_json["@graph"] {
            Value::Array(a) => a.len() == 1,
            Value::Object(h) => h.len() == 1,
            Value::String(_) => return Err(Fallback::raised("ArgumentError", "wrong number of arguments (given 0, expected 1+)".into())),
            other => return Err(Fallback::raised("NoMethodError", format!("undefined method 'count' for {}", super::schema::receiver(other)))),
        }
    } else if media_type == CT_SIMPLE {
        match &body_json {
            Value::Object(map) => !map.contains_key("@graph"),
            other => return Err(Fallback::raised("NoMethodError", format!("undefined method 'key?' for {}", super::schema::receiver(other)))),
        }
    } else {
        true
    };
    if !valid_update {
        return Ok(render_bad_request(&call));
    }

    let ts = match resolve_tool_setting(&call, &tp, &target).await? {
        Ok(ts) => ts,
        Err(res) => return Ok(res),
    };

    let custom_val = if media_type == CT_FULL {
        let kind = tool_setting_type(&ts);
        let Some(found) = body_json
            .get("@graph")
            .and_then(Value::as_array)
            .and_then(|arr| arr.iter().find(|s| s.get("@type").and_then(Value::as_str) == Some(kind)))
        else {
            let first = &body_json["@graph"][0];
            if body_json["@graph"].is_object() || first.is_array() || first.is_i64() {
                return Err(Fallback::raised("TypeError", "no implicit conversion of String into Integer".into()));
            }
            if !first.is_object() && !first.is_string() {
                return Err(Fallback::raised("NoMethodError", format!("undefined method '[]' for {}", super::schema::receiver(first))));
            }
            return Err(Fallback::nil_method("[]"));
        };
        found.get("custom").cloned().unwrap_or(Value::Null)
    } else {
        body_json
    };

    let custom_yaml = if custom_val.is_null() {
        None
    } else {
        Some(yaml::encode_ruby(&super::lti_api::ruby_json(&custom_val)))
    };

    db::update_tool_setting_custom(&call.pool, ts.id, custom_yaml.as_deref(), call.now_naive())
        .await?;

    let mut res = StatusCode::OK.into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    Ok(res)
}
