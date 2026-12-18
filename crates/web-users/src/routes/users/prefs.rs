//! User preferences & colors endpoints:
//! - `GET /api/v1/users/{id}/colors` (`users#get_custom_colors`)
//! - `GET /api/v1/users/{id}/colors/{asset_string}` (`users#get_custom_color`)
//! - `PUT /api/v1/users/{id}/colors/{asset_string}` (`users#set_custom_color`)
//! - `GET /api/v1/users/{id}/settings` (`users#settings`)
//! - `PUT /api/v1/users/{id}/settings` (`users#settings`)
//! - `PUT /api/v1/users/{id}/text_editor_preference` (`users#set_text_editor_preference`)
//! - `PUT /api/v1/users/{id}/files_ui_version_preference` (`users#set_files_ui_version_preference`)
//! - `GET /api/v1/users/{id}/new_user_tutorial_statuses` (`users#get_new_user_tutorial_statuses`)
//! - `PUT /api/v1/users/{id}/new_user_tutorial_statuses/{page_name}` (`users#set_new_user_tutorial_status`)

use axum::extract::{Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use canvas_core::yaml::Value as Yaml;
use canvas_db::users_rows as db;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::UserId;
use serde_json::{Map, Value, json};

use super::{Outcome, Perm, check_limited_access_for_students, decode_prefs_hash, get_user_pref, param_to_bool, pref_hash_get, pref_hash_set, require_user, ruby_array, set_user_pref, unauthorized, yaml_hash_to_json, yaml_truthy};
use crate::AppState;
use crate::api::{self, ApiError, Call, Fallback};

const BOOLEAN_PREFS: &[&str] = &[
    "manual_mark_as_read",
    "collapse_global_nav",
    "collapse_course_nav",
    "hide_dashcard_color_overlays",
    "release_notes_badge_disabled",
    "comment_library_suggestions_enabled",
    "elementary_dashboard_disabled",
    "default_to_block_editor",
    "widget_dashboard_user_preference",
    "widget_dashboard_dark_mode",
];

const VALID_TUTORIAL_PAGES: &[&str] = &[
    "home",
    "modules",
    "pages",
    "assignments",
    "quizzes",
    "settings",
    "files",
    "people",
    "announcements",
    "grades",
    "discussions",
    "syllabus",
    "collaborations",
    "import",
    "conferences",
];

// ============================================================================
// Route entrypoints
// ============================================================================

pub async fn get_custom_colors(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| get_custom_colors_action(call, id)).await
}

pub async fn get_custom_color(
    State(app): State<AppState>,
    Path((id, asset_string)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| get_custom_color_action(call, id, asset_string)).await
}

pub async fn set_custom_color(
    State(app): State<AppState>,
    Path((id, asset_string)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| set_custom_color_action(call, id, asset_string)).await
}

pub async fn get_settings(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| get_settings_action(call, id)).await
}

pub async fn put_settings(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| put_settings_action(call, id)).await
}

pub async fn post_settings(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let header = super::method_override_header(&req);
    api::serve_json(app, req, move |call| async move {
        if !super::post_is_put(&call, header.as_deref()) {
            return Err(Fallback::method_override_or_no_route(call.params.get("_method")));
        }
        put_settings_action(call, id).await
    })
    .await
}

pub async fn set_text_editor_preference(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let req = Request::from_parts(parts.clone(), body);
    api::serve_json(app, req, move |call| set_text_editor_preference_action(call, id, parts)).await
}

pub async fn set_files_ui_version_preference(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| set_files_ui_version_preference_action(call, id)).await
}

pub async fn get_new_user_tutorial_statuses(
    State(app): State<AppState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    api::serve(app, req, move |call| get_tutorial_statuses_action(call, id)).await
}

pub async fn set_new_user_tutorial_status(
    State(app): State<AppState>,
    Path((id, page_name)): Path<(String, String)>,
    req: Request,
) -> Response {
    api::serve_json(app, req, move |call| set_tutorial_status_action(call, id, page_name)).await
}

// ============================================================================
// Custom colors
// ============================================================================

/// `WCAGColorContrast::Ratio#ratio(rgb, "ffffff")` matching gem 0.1.0 verbatim.
fn wcag_ratio_white(rgb: &str) -> Option<f64> {
    if !((rgb.len() == 3 || rgb.len() == 6) && rgb.bytes().all(|b| b.is_ascii_hexdigit())) {
        return None;
    }
    let hex6 = if rgb.len() == 3 {
        format!("{rgb}{rgb}")
    } else {
        rgb.to_string()
    };
    let ch = |i: usize| -> Option<f64> {
        let v = u8::from_str_radix(&hex6[i..i + 2], 16).ok()? as f64 / 255.0;
        Some(if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) })
    };
    let l1 = 0.2126 * ch(0)? + 0.7152 * ch(2)? + 0.0722 * ch(4)?;
    let l2 = 1.0_f64;
    Some(if l1 > l2 { (l1 + 0.05) / (l2 + 0.05) } else { (l2 + 0.05) / (l1 + 0.05) })
}

/// `User#apply_contrast(colors)`: darkens each hex color by 15% steps until WCAG ratio against white >= 4.5.
pub(crate) fn apply_contrast_colors(colors: &mut Map<String, Value>) {
    for val in colors.values_mut() {
        let Some(orig) = val.as_str() else { continue };
        let mut darkened = orig.to_string();
        let mut ok = true;
        for _ in 0..100 {
            let stripped = darkened.replace('#', "");
            let Some(ratio) = wcag_ratio_white(&stripped) else {
                ok = false;
                break;
            };
            if ratio >= 4.5 {
                break;
            }
            if darkened.len() == 4 {
                let mut exp = String::with_capacity(7);
                exp.push('#');
                for c in darkened.replace('#', "").chars() {
                    exp.push(c);
                    exp.push(c);
                }
                darkened = exp;
            }
            let Some(rest) = darkened.strip_prefix('#').filter(|s| s.len() == 6) else {
                ok = false;
                break;
            };
            let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&rest[0..2], 16),
                u8::from_str_radix(&rest[2..4], 16),
                u8::from_str_radix(&rest[4..6], 16),
            ) else {
                ok = false;
                break;
            };
            let dr = ((r as f64) * 0.85).round() as u8;
            let dg = ((g as f64) * 0.85).round() as u8;
            let db = ((b as f64) * 0.85).round() as u8;
            darkened = format!("#{dr:02x}{dg:02x}{db:02x}");
        }
        if ok {
            *val = Value::String(darkened);
        }
    }
}

async fn load_user_colors(
    call: &Call,
    perm: &Perm<'_>,
    user_id: i64,
    prefs: &[(Yaml, Yaml)],
) -> Result<Map<String, Value>, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let mut colors = match get_user_pref(pool, user_id, prefs, "custom_colors").await? {
        None => Map::new(),
        Some(v) => yaml_hash_to_json(&v)?,
    };
    // `User#custom_colors` outside the user's shard: keys are stored relative
    // to the user's shard and read relative to the current (login) shard;
    // a key already global for the user's own shard is old data and dropped
    let user_shard = canvas_core::id::GlobalId(user_id).shard();
    if user_shard != 0 && !colors.is_empty() {
        let login = canvas_db::default_shard_id(pool).await?;
        colors = colors
            .into_iter()
            .filter_map(|(key, value)| {
                let (prefix, raw) = key.rsplit_once('_').unwrap_or(("", key.as_str()));
                let id = api::paginate::ruby_to_i(raw);
                if id > canvas_core::id::IDS_PER_SHARD && canvas_core::id::GlobalId(id).shard() == user_shard {
                    return None;
                }
                let id = canvas_db::shards::relative_to(id, user_shard, login).ok()?;
                Some((format!("{prefix}_{id}"), value))
            })
            .collect();
    }
    if !colors.is_empty() && perm.user_feature_enabled(user_id, "high_contrast").await? {
        apply_contrast_colors(&mut colors);
    }
    Ok(colors)
}

async fn get_custom_colors_action(call: Call, id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let target_id = super::api_find_user(&call.ctx, &id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "read"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let colors = load_user_colors(&call, &perm, target_id, &prefs).await?;
    Ok(call.json(json!({ "custom_colors": colors })))
}

async fn get_custom_color_action(call: Call, id_raw: String, asset_string: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let target_id = super::api_find_user(&call.ctx, &id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "read"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let colors = load_user_colors(&call, &perm, target_id, &prefs).await?;
    let Some(hex) = colors.get(&asset_string) else {
        return Ok(call.error(ApiError::NotFound));
    };
    Ok(call.json(json!({ "hexcode": hex })))
}

fn valid_hexcode(s: &str) -> bool {
    if s.contains('\n') || s.contains('\r') {
        return false;
    }
    let rest = s.strip_prefix('#').unwrap_or(s);
    (rest.len() == 3 || rest.len() == 6) && rest.bytes().all(|b| b.is_ascii_hexdigit())
}

fn normalize_hexcode(s: &str) -> String {
    if s.starts_with('#') {
        s.to_string()
    } else {
        format!("#{s}")
    }
}

async fn set_custom_color_action(call: Call, id_raw: String, asset_string: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    if let Some(res) = check_limited_access_for_students(&call, me).await? {
        return Ok(res);
    }
    let target_id = super::api_find_user(&call.ctx, &id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            let u = &p.facts.users[&UserId(target_id)];
            p.grants(u, Some(UserId(me)), "manage")
                || p.grants(u, Some(UserId(me)), "manage_user_details")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    // `Context.find_by_asset_string(params[:asset_string])`
    let Some((prefix, raw_ctx_id)) = asset_string.rsplit_once('_') else {
        return Ok(call.error(ApiError::NotFound));
    };
    let ctx_id = match prefix {
        // `where(id:)`
        "course" | "group" | "user" | "account" => super::where_id(raw_ctx_id),
        _ => return Ok(call.error(ApiError::NotFound)),
    };
    if !db::context_exists_by_asset_string(pool, prefix, ctx_id).await? {
        return Ok(call.error(ApiError::NotFound));
    }
    // `user.shard.activate`: the key is relative to the user's shard
    let user_shard = canvas_core::id::GlobalId(target_id).shard();
    let canonical_asset = if user_shard == 0 {
        format!("{prefix}_{ctx_id}")
    } else {
        let login = canvas_db::default_shard_id(pool).await?;
        format!("{prefix}_{}", canvas_db::shards::relative_to(ctx_id, login, user_shard).map_err(crate::api::raised::db_err)?)
    };

    // Regexp#=~ accepts nil, but raises on a non-string JSON value.
    let hex_raw = match call.params.value("hexcode") {
        None | Some(api::Param::Null) => None,
        Some(api::Param::Str(value)) => Some(value.as_str()),
        Some(other) => {
            let class = match other {
                api::Param::Bool(true) => "true",
                api::Param::Bool(false) => "false",
                api::Param::Hash(_) => "ActionController::Parameters",
                _ => other.ruby_class(),
            };
            return Err(Fallback::raised("TypeError", format!("no implicit conversion of {class} into String")));
        }
    };
    let Some(hex_str) = hex_raw.filter(|s| valid_hexcode(s)) else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Invalid Hexcode Provided" }),
        )));
    };
    let normalized = normalize_hexcode(hex_str);

    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
    // inside `user.shard.activate`, `custom_colors` keeps the stored keys
    let mut colors = match get_user_pref(pool, target_id, &prefs, "custom_colors").await? {
        None => Map::new(),
        Some(v) => yaml_hash_to_json(&v)?,
    };
    if !colors.is_empty() && perm.user_feature_enabled(target_id, "high_contrast").await? {
        apply_contrast_colors(&mut colors);
    }
    colors.insert(canonical_asset.clone(), Value::String(normalized.clone()));

    let yaml_entries: Vec<(Yaml, Yaml)> = colors
        .iter()
        .map(|(k, v)| {
            let yv = match v {
                Value::String(s) => Yaml::Str(s.clone()),
                Value::Null => Yaml::Nil,
                other => Yaml::Str(other.to_string()),
            };
            (Yaml::Str(k.clone()), yv)
        })
        .collect();
    let now = call.ctx.clock.now_naive();
    set_user_pref(pool, target_id, &mut prefs, "custom_colors", Yaml::Hash(yaml_entries), now)
        .await?;
    Ok(call.json(json!({ "hexcode": normalized })))
}

// ============================================================================
// User settings (`GET/PUT /api/v1/users/:id/settings`)
// ============================================================================

fn settings_json(prefs: &[(Yaml, Yaml)]) -> Value {
    let mut map = Map::new();
    for &key in BOOLEAN_PREFS {
        map.insert(key.into(), Value::Bool(yaml_truthy(pref_hash_get(prefs, key))));
    }
    Value::Object(map)
}

async fn get_settings_action(call: Call, id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let target_id = super::api_find_user(&call.ctx, &id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| p.grants(&p.facts.users[&UserId(target_id)], Some(UserId(me)), "read"))
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }
    let prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let mut out = settings_json(&prefs);
    if ruby_array(&call.params, "include").iter().any(|s| s == "mobile_settings") {
        let priv_key = |k: &str| -> Value {
            let Ok(raw) = std::fs::read_to_string("config/dynamic_settings.yml") else {
                return Value::Null;
            };
            let Ok(docs) = yaml_rust2::YamlLoader::load_from_str(&raw) else {
                return Value::Null;
            };
            let env = std::env::var("RAILS_ENV").unwrap_or_else(|_| "test".into());
            docs.first()
                .and_then(|d| d[env.as_str()]["private"][k].as_str())
                .map(|s| Value::String(s.to_string()))
                .unwrap_or(Value::Null)
        };
        if let Some(m) = out.as_object_mut() {
            m.insert("pendo_mobile_teacher_api_key".into(), priv_key("pendo_mobile_api_key_teacher"));
            m.insert("pendo_mobile_parent_api_key".into(), priv_key("pendo_mobile_api_key_parent"));
            m.insert("pendo_mobile_student_api_key".into(), priv_key("pendo_mobile_api_key_student"));
            m.insert("usage_metrics".into(), Value::String("no_track_usage".into()));
        }
    }
    Ok(call.json(out))
}

async fn put_settings_action(call: Call, id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let target_id = super::api_find_user(&call.ctx, &id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            let u = &p.facts.users[&UserId(target_id)];
            p.grants(u, Some(UserId(me)), "manage")
                || p.grants(u, Some(UserId(me)), "manage_user_details")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let mut changed = false;
    for &key in BOOLEAN_PREFS {
        if let Some(p) = call.params.value(key) {
            if !matches!(p, crate::api::Param::Null) {
                pref_hash_set(&mut prefs, key, Yaml::Bool(param_to_bool(p)));
                changed = true;
            }
        }
    }
    if changed {
        let encoded = canvas_core::yaml::encode(&Yaml::Hash(prefs.clone()));
        db::update_user_preferences(pool, target_id, &encoded, call.ctx.clock.now_naive()).await?;
    }
    Ok(call.json(settings_json(&prefs)))
}

// ============================================================================
// Text editor preference & Files UI version preference
// ============================================================================

async fn set_text_editor_preference_action(call: Call, id_raw: String, parts: axum::http::request::Parts) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let target_id = super::api_find_user(&call.ctx, &id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            let u = &p.facts.users[&UserId(target_id)];
            p.grants(u, Some(UserId(me)), "manage")
                || p.grants(u, Some(UserId(me)), "manage_user_details")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let val = call.params.get("text_editor_preference");
    let (yaml_val, json_val) = match val {
        Some("rce") => (Yaml::Str("rce".into()), Value::String("rce".into())),
        Some("block_editor") => (Yaml::Str("block_editor".into()), Value::String("block_editor".into())),
        Some("") => (Yaml::Nil, Value::Null),
        _ => {
            // `raise ActiveRecord::RecordInvalid` (with no record) raises NoMethodError in Rails'
            // rescue handler and logs an ErrorReport before rendering 422.
            api::error_report::capture(
                &call.ctx,
                &parts,
                "NoMethodError",
                "undefined method 'errors' for nil caused by Record invalid",
                vec![],
                None,
            )
            .await?;
            let mut res = Response::new(axum::body::Body::empty());
            *res.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
            res.headers_mut().insert(axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json"));
            return Ok(res);
        }
    };
    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
    set_user_pref(
        pool,
        target_id,
        &mut prefs,
        "text_editor_preference",
        yaml_val,
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(call.json(json!({ "text_editor_preference": json_val })))
}

async fn set_files_ui_version_preference_action(call: Call, id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let target_id = super::api_find_user(&call.ctx, &id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    let scope = GroupScope {
        users: vec![UserId(me), UserId(target_id)],
        ..GroupScope::default()
    };
    let mut perm = Perm::load(&call, &scope).await?;
    let allowed = perm
        .ask(|p| {
            let u = &p.facts.users[&UserId(target_id)];
            p.grants(u, Some(UserId(me)), "manage")
                || p.grants(u, Some(UserId(me)), "manage_user_details")
        })
        .await?;
    if !allowed {
        return Ok(unauthorized(&call));
    }

    let Some(ver) = call.params.get("files_ui_version").filter(|&v| v == "v1" || v == "v2") else {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Invalid files_ui_version provided" }),
        )));
    };
    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
    set_user_pref(
        pool,
        target_id,
        &mut prefs,
        "files_ui_version",
        Yaml::Str(ver.to_string()),
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(call.json(json!({ "files_ui_version": ver })))
}

// ============================================================================
// New user tutorial statuses
// ============================================================================

async fn get_tutorial_statuses_action(call: Call, id_raw: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let target_id = super::api_find_user(&call.ctx, &id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if target_id != me {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({ "message": "This endpoint only works against the current user" }),
        )));
    }
    let prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let statuses = match get_user_pref(pool, target_id, &prefs, "new_user_tutorial_statuses").await? {
        None => Map::new(),
        Some(v) => yaml_hash_to_json(&v)?,
    };
    Ok(call.json(json!({ "new_user_tutorial_statuses": { "collapsed": statuses } })))
}

async fn set_tutorial_status_action(call: Call, id_raw: String, page_name: String) -> Outcome {
    let me = match require_user(&call).await? {
        Ok(u) => u,
        Err(res) => return Ok(res),
    };
    let target_id = super::api_find_user(&call.ctx, &id_raw).await?;
    let pool = call.ctx.app.db.default_pool();
    let Some(user) = db::find_user(pool, target_id).await? else {
        return Ok(call.error(ApiError::NotFound));
    };
    if target_id != me {
        return Ok(call.error(ApiError::Json(
            StatusCode::UNAUTHORIZED,
            json!({ "message": "This endpoint only works against the current user" }),
        )));
    }
    if !VALID_TUTORIAL_PAGES.contains(&page_name.as_str()) {
        return Ok(call.error(ApiError::Json(
            StatusCode::BAD_REQUEST,
            json!({ "message": "Invalid Page Name Provided" }),
        )));
    }
    let collapsed = call.params.value("collapsed").is_some_and(param_to_bool);
    let mut prefs = decode_prefs_hash(user.preferences.as_deref())?;
    let mut statuses = match get_user_pref(pool, target_id, &prefs, "new_user_tutorial_statuses").await? {
        None => Map::new(),
        Some(v) => yaml_hash_to_json(&v)?,
    };
    statuses.insert(page_name, Value::Bool(collapsed));
    let yaml_entries: Vec<(Yaml, Yaml)> = statuses
        .iter()
        .map(|(k, v)| {
            let yv = match v {
                Value::Bool(b) => Yaml::Bool(*b),
                Value::String(s) => Yaml::Str(s.clone()),
                Value::Null => Yaml::Nil,
                other => Yaml::Str(other.to_string()),
            };
            (Yaml::Str(k.clone()), yv)
        })
        .collect();
    set_user_pref(
        pool,
        target_id,
        &mut prefs,
        "new_user_tutorial_statuses",
        Yaml::Hash(yaml_entries),
        call.ctx.clock.now_naive(),
    )
    .await?;
    Ok(call.json(json!({ "new_user_tutorial_statuses": { "collapsed": statuses } })))
}
