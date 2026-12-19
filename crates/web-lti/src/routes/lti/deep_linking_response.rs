//! `Lti::IMS::DeepLinkingController#deep_linking_response`:
//! - `POST /accounts/:account_id/deep_linking_response`
//! - `POST /courses/:course_id/deep_linking_response`
//! - `POST /groups/:group_id/deep_linking_response`

pub use canvas_web_core::routes::lti::deep_linking_response::*;
pub(crate) mod resources;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64_URL;
use canvas_core::id::GlobalId;
use canvas_db::dev_keys_lti as dkl;
use canvas_db::dev_keys_store::{self as store, Key};
use canvas_db::lti_rows as db;
use canvas_flags::{Env as FlagEnv, Target};
use canvas_policy::Policy;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load};
use rsa::{BigUint, Pkcs1v15Sign, RsaPublicKey};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256, Sha384, Sha512};

use super::crypto;
use super::ims_services::check_and_store_nonce_redis;
use crate::AppState;
use crate::api::Fallback;
use crate::canvas_http;
use crate::page::error_pages::ErrorAt;
use crate::page::{self, AccountShell, CourseShell, Page, Req, Shell};
use crate::policy_flags::PolicyFlags;

const CLAIM_PREFIX: &str = "https://purl.imsglobal.org/spec/lti-dl/claim/";
const REPLACE_EDITOR_SCOPE: &str = "https://canvas.instructure.com/lti/replace_editor_content";
const CREATE_NEW_MODULE_PLACEMENTS: &[&str] = &["course_assignments_menu", "module_index_menu_modal"];
const ALLOW_LINE_ITEM_PLACEMENTS: &[&str] = &[
    "course_assignments_menu",
    "module_index_menu_modal",
    "assignment_selection",
    "link_selection",
    "module_menu_modal",
];

#[derive(Clone, Copy)]
enum DlCtx {
    Account,
    Course,
    Group,
}

pub async fn account_response(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let parts = super::authorize::capture_parts(&req);
    page::serve_csrf_exempt(app, req, move |r| response_action(r, parts, DlCtx::Account, id)).await
}

pub async fn course_response(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let parts = super::authorize::capture_parts(&req);
    page::serve_csrf_exempt(app, req, move |r| response_action(r, parts, DlCtx::Course, id)).await
}

pub async fn group_response(State(app): State<AppState>, Path(id): Path<String>, req: Request) -> Response {
    let parts = super::authorize::capture_parts(&req);
    page::serve_csrf_exempt(app, req, move |r| response_action(r, parts, DlCtx::Group, id)).await
}

fn json_bad_request(val: Value) -> Response {
    let mut res = Response::new(axum::body::Body::from(val.to_string()));
    *res.status_mut() = StatusCode::BAD_REQUEST;
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    res
}

fn data_jwt_error(ty: &'static str, msg: &'static str) -> Response {
    json_bad_request(json!({
        "errors": {
            "data_jwt": [{
                "attribute": "?data=JWT",
                "type": ty,
                "message": msg,
            }]
        }
    }))
}

fn active_model_errors(entries: &[(&str, Vec<String>)]) -> Response {
    let mut errors = Map::new();
    for (attr, msgs) in entries {
        let attr_val = if *attr == "base" { Value::Null } else { json!(attr) };
        let list: Vec<Value> = msgs
            .iter()
            .map(|m| json!({ "attribute": attr_val, "message": m, "type": m }))
            .collect();
        errors.insert((*attr).to_string(), Value::Array(list));
    }
    json_bad_request(json!({ "errors": errors }))
}

fn jwt_err(msgs: &[&str]) -> Response {
    active_model_errors(&[("jwt", msgs.iter().map(|s| (*s).to_string()).collect())])
}

fn parse_jwk_rsa(jwk: &Value) -> Option<RsaPublicKey> {
    if jwk.get("kty").and_then(Value::as_str) != Some("RSA") {
        return None;
    }
    let n = B64_URL.decode(jwk.get("n")?.as_str()?.trim_end_matches('=')).ok()?;
    let e = B64_URL.decode(jwk.get("e")?.as_str()?.trim_end_matches('=')).ok()?;
    RsaPublicKey::new(BigUint::from_bytes_be(&n), BigUint::from_bytes_be(&e)).ok()
}

fn verify_rsa_sig(alg: &str, key: &RsaPublicKey, signing_input: &[u8], sig: &[u8]) -> Result<bool, ()> {
    match alg {
        "RS256" => {
            let d = Sha256::digest(signing_input);
            Ok(key.verify(Pkcs1v15Sign::new::<Sha256>(), &d, sig).is_ok())
        }
        "RS384" => {
            let d = Sha384::digest(signing_input);
            Ok(key.verify(Pkcs1v15Sign::new::<Sha384>(), &d, sig).is_ok())
        }
        "RS512" => {
            let d = Sha512::digest(signing_input);
            Ok(key.verify(Pkcs1v15Sign::new::<Sha512>(), &d, sig).is_ok())
        }
        _ => Err(()),
    }
}

fn verify_jwt_with_jwk(raw: &str, jwk: &Value) -> Result<Map<String, Value>, &'static str> {
    let parts: Vec<&str> = raw.split('.').collect();
    if parts.len() != 3 {
        return Err("JWT format is invalid");
    }
    let hdr_bytes = B64_URL.decode(parts[0].trim_end_matches('=')).map_err(|_| "JWT format is invalid")?;
    let pay_bytes = B64_URL.decode(parts[1].trim_end_matches('=')).map_err(|_| "JWT format is invalid")?;
    let sig_bytes = B64_URL.decode(parts[2].trim_end_matches('=')).map_err(|_| "JWT verification failure")?;
    let hdr: Value = serde_json::from_slice(&hdr_bytes).map_err(|_| "JWT format is invalid")?;
    let alg = hdr.get("alg").and_then(Value::as_str).ok_or("JWT has unexpected alg")?;
    let kid = hdr.get("kid").and_then(Value::as_str);
    let signing_input = format!("{}.{}", parts[0], parts[1]);

    let candidates: Vec<&Value> = if let Some(keys) = jwk.get("keys").and_then(Value::as_array) {
        if let Some(wanted) = kid {
            let matching: Vec<&Value> = keys
                .iter()
                .filter(|k| k.get("kid").and_then(Value::as_str) == Some(wanted))
                .collect();
            if matching.is_empty() { keys.iter().collect() } else { matching }
        } else {
            keys.iter().collect()
        }
    } else {
        vec![jwk]
    };

    let mut verified = false;
    for cand in candidates {
        let Some(pub_key) = parse_jwk_rsa(cand) else {
            continue;
        };
        match verify_rsa_sig(alg, &pub_key, signing_input.as_bytes(), &sig_bytes) {
            Ok(true) => {
                verified = true;
                break;
            }
            Ok(false) => {}
            Err(()) => return Err("JWT has unexpected alg"),
        }
    }
    if !verified {
        return Err("JWT verification failure");
    }
    let Value::Object(map) = serde_json::from_slice(&pay_bytes).map_err(|_| "JWT format is invalid")? else {
        return Err("JWT format is invalid");
    };
    Ok(map)
}

async fn dk_usable_in_account(
    req: &Req,
    site_admin: i64,
    key: &Key,
    account_id: i64,
    root_account_id: i64,
) -> Result<bool, Fallback> {
    if key.workflow_state != "active" {
        return Ok(false);
    }
    let pool = req.ctx.app.db.default_pool();
    if super::authorize::dev_key_test_cluster_blocked(pool, key.test_cluster_only).await? {
        return Ok(false);
    }
    let flags = FlagEnv {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(req.ctx.domain_root_account.id),
        local: req.ctx.app.test_mode,
    };
    let root_target = Target::account(&flags, root_account_id).await?;
    if key.is_lti_key && flags.feature_enabled(&root_target, "lti_deactivate_registrations").await? {
        return Ok(match key.lti_registration_id {
            Some(id) => dkl::registration(pool, id).await?.is_some_and(|r| r.workflow_state == "active"),
            None => false,
        });
    }
    let chain = db::account_chain(pool, account_id).await?;
    let root_first: Vec<i64> = chain.iter().rev().map(|a| a.id).collect();
    let binding = store::binding_for(pool, key, site_admin, &root_first).await?;
    Ok(binding.is_some_and(|b| b.workflow_state == "on"))
}

fn validate_standard_claims(jwt: &Map<String, Value>, expected_aud: Option<&str>, now_secs: i64) -> Vec<String> {
    let mut errs = Vec::new();
    let mut missing = Vec::new();
    let has = |k: &str| jwt.contains_key(k);
    if !has("iss") {
        missing.push("sub");
    }
    if !has("aud") {
        missing.push("aud");
    }
    if !has("exp") {
        missing.push("exp");
    }
    if !has("iat") {
        missing.push("iat");
    }
    if !has("nonce") {
        missing.push("jti");
    }
    if !has("iss") {
        missing.push("iss");
    }
    if !missing.is_empty() {
        errs.push(format!("the following assertions are missing: {}", missing.join(",")));
        return errs;
    }
    let aud_ok = match jwt.get("aud") {
        Some(Value::String(s)) => Some(s.as_str()) == expected_aud,
        Some(Value::Array(arr)) => arr.iter().any(|v| v.as_str().is_some() && v.as_str() == expected_aud),
        _ => false,
    };
    if !aud_ok {
        errs.push("the 'aud' is invalid".into());
        return errs;
    }
    let Some(exp) = jwt.get("exp").and_then(Value::as_f64) else {
        errs.push("the 'exp' must be a number".into());
        return errs;
    };
    if exp < now_secs as f64 {
        errs.push("the JWT has expired".into());
        return errs;
    }
    let Some(iat) = jwt.get("iat").and_then(Value::as_f64) else {
        errs.push("the 'iat' must be a number".into());
        return errs;
    };
    if iat < (now_secs - 300) as f64 {
        errs.push("the 'iat' must be less than 300 seconds old".into());
        return errs;
    }
    if iat > (now_secs + 30) as f64 {
        errs.push("the 'iat' must not be in the future".into());
    }
    errs
}

async fn response_action(req: Req, parts: axum::http::request::Parts, kind: DlCtx, raw_id: String) -> Result<Response, Fallback> {
    let anonymous = req.ctx.login.is_none() && req.ctx.session_cookie.is_none();
    let context = req.ctx.request_context.clone();
    let response = handle_response(req, parts, kind, raw_id).await?;
    // JWT and data validation render JSON without opening a session.
    if anonymous && response.status() == StatusCode::BAD_REQUEST && let Some(rc) = context {
        rc.forget_session_id();
    }
    Ok(response)
}

async fn handle_response(req: Req, parts: axum::http::request::Parts, kind: DlCtx, raw_id: String) -> Result<Response, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let site_admin = crate::site_admin::id(&req.ctx).await?;

    // `get_context`'s `api_find`
    let (ctx_id, account_id, root_id, course_id_opt, group_id_opt, retrieve_seg) = match kind {
        DlCtx::Account => {
            let id = crate::api::find::account_id(&req.ctx, &raw_id).await?.ok_or(Fallback::NOT_FOUND)?;
            let Some(a) = db::find_account(pool, id).await?.filter(|a| a.workflow_state != "deleted") else {
                return Err(Fallback::NOT_FOUND);
            };
            let root = if a.is_root() { a.id } else { a.root_account_id.unwrap_or(a.id) };
            (a.id, a.id, root, None, None, "accounts")
        }
        DlCtx::Course => {
            let id = crate::api::find::course_id_in(&req.ctx, &raw_id).await?.ok_or(Fallback::NOT_FOUND)?;
            let Some(c) = db::find_course(pool, id).await?.filter(|c| c.workflow_state != "deleted") else {
                return Err(Fallback::NOT_FOUND);
            };
            (c.id, c.account_id, c.root_account_id, Some(c.id), None, "courses")
        }
        DlCtx::Group => {
            let id = crate::api::find::group_id(&req.ctx, &raw_id).await?.ok_or(Fallback::NOT_FOUND)?;
            let Some(g) = db::find_group(pool, id).await?.filter(|g| g.workflow_state != "deleted") else {
                return Err(Fallback::NOT_FOUND);
            };
            let (acct_id, c_opt) = if g.context_type == "Course" {
                let c = db::find_course(pool, g.context_id).await?.ok_or(Fallback::NOT_FOUND)?;
                (c.account_id, Some(c.id))
            } else {
                (g.context_id, None)
            };
            (g.id, acct_id, g.root_account_id, c_opt, Some(g.id), "groups")
        }
    };

    // 1. `before_action :validate_jwt`
    let raw_jwt = req.params.get("JWT").unwrap_or_default();
    let (_hdr, unverified) = match crypto::decode_jwt_unverified(raw_jwt) {
        Ok(v) => v,
        Err(_) => return Ok(jwt_err(&["JWT format is invalid"])),
    };
    let iss_str = match unverified.get("iss") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return Ok(jwt_err(&["Client not found"])),
    };
    let dk_local = match GlobalId::parse(&iss_str) {
        Some(g) => {
            if g.shard() != 0 && g.shard() != shard {
                g.0
            } else {
                g.local()
            }
        }
        None => return Ok(jwt_err(&["Client not found"])),
    };
    let Some(dk) = store::find(pool, dk_local).await? else {
        return Ok(jwt_err(&["Client not found"]));
    };
    let expected_aud = crate::security_yml::lti_iss();
    let now = req.ctx.clock.now();
    let now_secs = now.timestamp();

    let jwt_map = if let Some(jwk_url) = dk.public_jwk_url.as_deref().filter(|s| !s.trim().is_empty()) {
        if !canvas_http::plain_absolute_url(jwk_url) {
            return Ok(jwt_err(&["Fetching JWK from public_jwk_url failed", "JWT verification failure"]));
        }
        let res = match canvas_http::get(jwk_url, 3, req.ctx.app.test_mode).await {
            Ok(r) => r,
            Err(_) => {
                return Ok(jwt_err(&["Fetching JWK from public_jwk_url failed", "JWT verification failure"]));
            }
        };
        let Ok(jwk_set) = serde_json::from_slice::<Value>(&res.body) else {
            return Ok(jwt_err(&["Fetching JWK from public_jwk_url failed", "JWT verification failure"]));
        };
        match verify_jwt_with_jwk(raw_jwt, &jwk_set) {
            Ok(m) => m,
            Err(e) => return Ok(jwt_err(&[e])),
        }
    } else if let Some(raw_jwk) = dk.public_jwk.as_deref().filter(|s| !s.trim().is_empty()) {
        let Ok(jwk_val) = serde_json::from_str::<Value>(raw_jwk) else {
            return Ok(jwt_err(&["JWT verification failure"]));
        };
        match verify_jwt_with_jwk(raw_jwt, &jwk_val) {
            Ok(m) => m,
            Err(e) => return Ok(jwt_err(&[e])),
        }
    } else {
        return Ok(jwt_err(&["JWT exception"]));
    };

    let mut jwt_errors: Vec<(&str, Vec<String>)> = Vec::new();
    let std_errs = validate_standard_claims(&jwt_map, expected_aud, now_secs);
    if !std_errs.is_empty() {
        jwt_errors.push(("base", std_errs));
    }
    if !dk_usable_in_account(&req, site_admin, &dk, account_id, root_id).await? {
        jwt_errors.push(("developer_key", vec!["Developer key inactive in context".into()]));
    }
    if !jwt_errors.is_empty() {
        return Ok(active_model_errors(&jwt_errors));
    }

    // 2. Pre-decode `params[:data]` BEFORE consuming the Redis nonce
    let Some(raw_data) = req.params.get("data").filter(|s| !s.trim().is_empty()) else {
        return Ok(data_jwt_error("presence_required", "Do not modify the deep_link_return_url in any way."));
    };
    let Ok(data_map) = crypto::decode_canvas_jwt(raw_data, now, true) else {
        return Ok(data_jwt_error("invalid_or_malformed", "Do not modify the deep_link_return_url in any way."));
    };
    let raw_pfc = data_map.get("parent_frame_context").and_then(|v| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    });
    let mut frame = super::authorize::ParentFrame::default();
    let parent_origin = super::authorize::resolve_parent_frame_origin(&mut frame, &req.ctx, raw_pfc.as_deref()).await?;

    let placement = data_map.get("placement").and_then(Value::as_str);
    let content_items: Vec<Value> = jwt_map
        .get(&format!("{CLAIM_PREFIX}content_items"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let lti_resource_links: Vec<&Value> = content_items
        .iter()
        .filter(|i| i.get("type").and_then(Value::as_str) == Some("ltiResourceLink"))
        .collect();
    let allow_line_items = placement.is_some_and(|p| ALLOW_LINE_ITEM_PLACEMENTS.contains(&p));
    let add_assignment = matches!(kind, DlCtx::Course)
        && allow_line_items
        && lti_resource_links.iter().any(|i| i.get("lineItem").is_some());
    let create_new_module = placement.is_some_and(|p| CREATE_NEW_MODULE_PLACEMENTS.contains(&p));
    let has_module_id = data_map
        .get("context_module_id")
        .is_some_and(|v| !v.is_null() && v.as_str() != Some(""));
    let create_resources = matches!(placement, Some("assignment_selection" | "submission_type_selection"))
        || create_new_module
        || has_module_id
        || add_assignment;

    // A placement may return content, create course links, or save module items.
    let mut render_items = content_items.clone();
    let mut include_tool_id = false;
    let mut create_context_links = false;
    let mut reload_page = false;
    let mut needs_module = false;
    if placement == Some("link_selection") && lti_resource_links.len() == 1 && !add_assignment {
        // fast render, no resource creation
    } else if placement == Some("collaboration") {
        include_tool_id = true;
    } else if placement == Some("ActivityAssetProcessor") {
        render_items = content_items
            .iter()
            .filter(|i| i.get("type").and_then(Value::as_str) == Some("ltiAssetProcessor"))
            .cloned()
            .collect();
        include_tool_id = true;
    } else if placement == Some("ActivityAssetProcessorContribution") {
        render_items = content_items
            .iter()
            .filter(|i| i.get("type").and_then(Value::as_str) == Some("ltiAssetProcessorContribution"))
            .cloned()
            .collect();
        include_tool_id = true;
    } else if !create_resources {
        create_context_links = !lti_resource_links.is_empty();
    } else if matches!(placement, Some("assignment_selection" | "submission_type_selection")) {
        // fast render, no resource creation
    } else {
        reload_page = true;
        needs_module = lti_resource_links.iter().any(|item| item.get("errors").is_none());
    }

    // Look up tool & permissions BEFORE consuming the Redis nonce
    let chain = db::account_chain(pool, account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let course_ids: Vec<i64> = course_id_opt.into_iter().collect();
    let group_ids: Vec<i64> = group_id_opt.into_iter().collect();
    let tools = db::list_active_tools_for_contexts(pool, &course_ids, &account_ids, &group_ids).await?;
    let mut tool = tools.into_iter().find(|t| t.developer_key_id == Some(dk.id));
    // `ToolFinder.from_context` drops 1.3 tools the context controls on
    // `Shard.current` don't make available
    if tool.as_ref().is_some_and(|t| t.lti_version != "1.1") {
        let flags = FlagEnv {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(req.ctx.domain_root_account.id),
            local: req.ctx.app.test_mode,
        };
        let root_target = Target::account(&flags, root_id).await?;
        if flags.feature_enabled(&root_target, "lti_registrations_next").await? {
            let paths = super::lti_apps::context_control_paths(&account_ids, course_id_opt);
            let current = req.ctx.domain_root_account.id;
            let available = db::context_control_available_deployment_ids_on(pool, &paths, current).await?;
            tool = tool.filter(|t| available.contains(&t.id));
        }
    }

    let authorized = if create_resources {
        let uid = req.ctx.login.as_ref().map(|l| UserId(l.user.id));
        let flag_env = FlagEnv {
            pool,
            registry: &req.ctx.app.flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(req.ctx.domain_root_account.id),
            local: req.ctx.app.test_mode,
        };
        let now_naive = req.ctx.clock.now_naive();
        match kind {
            DlCtx::Account => {
                let scope = Scope {
                    users: uid.into_iter().collect(),
                    accounts: vec![AccountId(ctx_id), AccountId(site_admin)],
                    courses: vec![],
                };
                let facts = load(pool, &scope).await?;
                let target = facts.accounts.get(&AccountId(ctx_id)).ok_or(Fallback::NOT_FOUND)?;
                PolicyFlags::new(&req.ctx.app.flags)
                    .settle(&flag_env, |flags| {
                        let p = Policy::new(&facts, flags, now_naive);
                        p.grants(target, uid, "manage_course_content_add") || p.grants(target, uid, "update")
                    })
                    .await?
            }
            DlCtx::Course => {
                let scope = Scope {
                    users: uid.into_iter().collect(),
                    accounts: vec![AccountId(site_admin)],
                    courses: vec![CourseId(ctx_id)],
                };
                let facts = load(pool, &scope).await?;
                let target = facts.courses.get(&CourseId(ctx_id)).ok_or(Fallback::NOT_FOUND)?;
                PolicyFlags::new(&req.ctx.app.flags)
                    .settle(&flag_env, |flags| {
                        let p = Policy::new(&facts, flags, now_naive);
                        p.grants(target, uid, "manage_course_content_add") || p.grants(target, uid, "update")
                    })
                    .await?
            }
            DlCtx::Group => {
                use canvas_policy::enrollment_facts::{GroupScope, load_groups};
                let facts = load_groups(pool, &GroupScope {
                    users: uid.into_iter().collect(),
                    accounts: vec![AccountId(site_admin), AccountId(account_id)],
                    courses: course_id_opt.into_iter().map(CourseId).collect(),
                    groups: vec![ctx_id],
                    ..Default::default()
                }).await?;
                let target = facts.group_facts.groups.get(&ctx_id).ok_or(Fallback::NOT_FOUND)?;
                PolicyFlags::new(&req.ctx.app.flags)
                    .settle(&flag_env, |flags| {
                        let p = Policy::new(&facts, flags, now_naive);
                        p.grants(target, uid, "manage_course_content_add") || p.grants(target, uid, "update")
                    })
                    .await?
            }
        }
    } else {
        true
    };

    let save = if needs_module && authorized && tool.is_some() {
        let client = canvas_db::shards::global_id(shard, dk.id);
        Some(resources::Plan::prepare(&req, ctx_id, root_id, client, allow_line_items, &mut render_items).await?)
    } else {
        None
    };

    // Load shell & context shell before consuming Redis nonce so we never fall back after Redis write
    let shell = if req.ctx.login.is_some() {
        Shell::load(&req).await?
    } else {
        Shell::load_anonymous(&req).await?
    };
    let cshell = match kind {
        DlCtx::Course if req.ctx.login.is_some() => Some(CourseShell::load(&req, &shell, ctx_id, &[]).await?),
        _ => None,
    };
    let ashell = match kind {
        DlCtx::Account if req.ctx.login.is_some() => Some(AccountShell::load(&req, &shell, ctx_id, &[]).await?),
        _ => None,
    };

    let gshell = match kind {
        DlCtx::Group if req.ctx.login.is_some() => Some(page::GroupShell::load_any_root(&req, &shell, ctx_id, &[]).await?),
        _ => None,
    };

    // Now consume the single-use `data` nonce in Redis
    let nonce = data_map.get("nonce").and_then(Value::as_str).unwrap_or_default();
    let nonce_key = format!("nonce:deep_linking_response:{nonce}");
    if !check_and_store_nonce_redis(&nonce_key, now_secs, 3600, now_secs)? {
        return Ok(data_jwt_error("already_used", "Do not attempt to submit content items multiple times."));
    }

    if create_resources && (!authorized || tool.is_none()) {
        let ctx_kind = match kind {
            DlCtx::Account => "Account",
            DlCtx::Course => "Course",
            DlCtx::Group => "Group",
        };
        return Err(Fallback::unauthorized_at(ErrorAt {
            page_no_cache: true,
            ..ErrorAt::new(ctx_kind, ctx_id, None)
        }));
    }

    if include_tool_id && tool.is_none() {
        return Err(Fallback::raised("NoMethodError", "undefined method 'id' for nil".into()));
    }

    let module_created = if let (Some(save), Some(t)) = (save, tool.as_ref()) {
        let name = jwt_map.get("https://canvas.instructure.com/lti/module_name")
            .and_then(Value::as_str).filter(|s| !s.trim().is_empty()).unwrap_or("New Content From App");
        match save.execute(t, &mut render_items, placement, create_new_module.then_some(name), data_map.get("context_module_id")).await {
            Ok(created) => created,
            Err(f) if f.0 == Fallback::NOT_FOUND.0 => return Err(Fallback::not_found_at(ErrorAt::new("Course", ctx_id, None))),
            Err(f) => return Err(Fallback::after_write(f)),
        }
    } else {
        false
    };

    if create_context_links {
        let ctx_type_str = match kind {
            DlCtx::Account => "Account",
            DlCtx::Course => "Course",
            DlCtx::Group => "Group",
        };
        let now_naive = req.ctx.clock.now_naive();
        for item in &mut render_items {
            if item.get("type").and_then(Value::as_str) != Some("ltiResourceLink") {
                continue;
            }
            let url = item.get("url").and_then(Value::as_str).map(str::to_string);
            let title = item.get("title").and_then(Value::as_str).map(str::to_string);
            let custom = resources::custom(item);
            let lookup_val = if let Some(ref t) = tool {
                let uuid = db::insert_context_link(
                    pool,
                    ctx_type_str,
                    ctx_id,
                    t.id,
                    root_id,
                    url.as_deref(),
                    title.as_deref(),
                    custom.as_deref(),
                    now_naive,
                )
                .await
                .map_err(|e| Fallback::after_write(Fallback::from(e)))?;
                json!(uuid)
            } else {
                Value::Null
            };
            if let Some(obj) = item.as_object_mut() {
                obj.insert("lookup_uuid".into(), lookup_val);
            }
        }
    }

    let msg_val = |k: &str| -> Option<String> {
        let v = jwt_map.get(&format!("{CLAIM_PREFIX}{k}"))?;
        let s = match v {
            Value::Null => return None,
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        if s.trim().is_empty() { None } else { Some(s) }
    };
    let dk_scopes = dk.scopes.as_deref().unwrap_or("");
    let tool_has_replace_scope = tool.is_some() && dk_scopes.contains(REPLACE_EDITOR_SCOPE);
    let replace_editor = tool_has_replace_scope
        && jwt_map
            .get("https://canvas.instructure.com/lti/replace_editor_contents")
            .is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false)));

    let mut resp = Map::new();
    if let Some(p) = placement {
        resp.insert("placement".into(), json!(p));
    }
    resp.insert("content_items".into(), Value::Array(render_items));
    if let Some(sid) = data_map.get("content_item_id").filter(|v| !v.is_null()) {
        resp.insert("service_id".into(), sid.clone());
    }
    for k in ["msg", "log", "errormsg", "errorlog"] {
        if let Some(v) = msg_val(k) {
            resp.insert(k.into(), json!(v));
        }
    }
    resp.insert(
        "ltiEndpoint".into(),
        json!(format!("{}://{}/{retrieve_seg}/{ctx_id}/external_tools/retrieve", req.scheme, req.host)),
    );
    resp.insert("reloadpage".into(), json!(reload_page));
    resp.insert("moduleCreated".into(), json!(module_created));
    resp.insert("replaceEditorContents".into(), json!(replace_editor));
    if include_tool_id && let Some(t) = tool {
        resp.insert("tool_id".into(), json!(t.id));
    }

    let mut page = Page {
        bare: true,
        content: "\n<div id=\"deepLinkingContent\"></div>\n".into(),
        ..Page::default()
    };
    page.js_bundles.push("deep_linking_response");
    if let Some(ref o) = parent_origin {
        page.env.insert("DEEP_LINKING_POST_MESSAGE_ORIGIN".into(), json!(o));
        if super::authorize::valid_csp_frame_ancestor(o) {
            page.extra_frame_ancestors.push(o.clone());
        }
    }
    page.env.insert("deep_link_response".into(), Value::Object(resp));
    let page = if let Some(cs) = cshell {
        cs.page(page)
    } else if let Some(a) = ashell {
        a.page(page)
    } else if let Some(g) = gshell {
        g.page(page)
    } else {
        page
    };
    frame.finish(&req.ctx, &parts).await?;
    page::render(&req, &shell, page).await.map_err(Fallback::after_write)
}
