//! `ExternalToolsController#resource_selection` for an LTI 1.3 tool whose
//! placement sends an `LtiDeepLinkingRequest`
//! (`Lti::Messages::DeepLinkingRequest` via `LtiAdvantageAdapter`): the
//! id_token claims cached in Redis under a random verifier, and the
//! borderless page posting the login-initiation params to the tool.

use canvas_db::lti13_launch as rows;
use serde_json::{Map, Value, json};

use super::super::crypto::{
    RedisClient, decode_canvas_jwt, hmac_sha1_hex, random_hex, random_uuid_v4, sign_jwt_hs256,
};
use super::eula::{
    CACHE_TTL, CLAIM, EULA_DEPLOYMENT_SCOPE, EULA_USER_SCOPE, HINT_LIFESPAN, ID_TOKEN_PREFIX, LaunchCtx, all_roles_lti13,
    context_opaque_id, expand_custom_value, lti_iss, tool_custom_fields,
};
use super::*;

/// `DeepLinkingRequest::DEEP_LINKING_DETAILS`: accept_multiple, accept_types,
/// auto_create, document_targets, media_types. `collaboration` (its content
/// item lookup) is not here, so it falls back.
const DETAILS: &[(&str, bool, &[&str], bool, &[&str], &[&str])] = &[
    ("assignment_selection", false, &["ltiResourceLink"], false, &["iframe", "window"], &["application/vnd.ims.lti.v1.ltilink"]),
    ("ActivityAssetProcessor", true, &["ltiAssetProcessor"], true, &["iframe", "window"], &["application/vnd.ims.lti.v1.ltilink"]),
    ("conference_selection", false, &["link", "html"], true, &["iframe", "window"], &["text/html", "*/*"]),
    ("course_assignments_menu", true, &["ltiResourceLink"], false, &["iframe", "window"], &["application/vnd.ims.lti.v1.ltilink"]),
    (
        "ActivityAssetProcessorContribution",
        true,
        &["ltiAssetProcessorContribution"],
        true,
        &["iframe", "window"],
        &["application/vnd.ims.lti.v1.ltilink"],
    ),
    (
        "editor_button",
        true,
        &["link", "file", "html", "ltiResourceLink", "image"],
        false,
        &["embed", "iframe", "window"],
        &["image/*", "text/html", "application/vnd.ims.lti.v1.ltilink", "*/*"],
    ),
    ("homework_submission", false, &["file", "ltiResourceLink"], false, &["iframe"], &["*/*"]),
    ("link_selection", true, &["ltiResourceLink"], false, &["iframe", "window"], &["application/vnd.ims.lti.v1.ltilink"]),
    (
        "migration_selection",
        false,
        &["file"],
        false,
        &["iframe"],
        &["application/vnd.ims.imsccv1p1", "application/vnd.ims.imsccv1p2", "application/vnd.ims.imsccv1p3", "application/zip", "application/xml"],
    ),
    ("module_index_menu_modal", true, &["ltiResourceLink"], true, &["iframe", "window"], &["application/vnd.ims.lti.v1.ltilink"]),
    ("module_menu_modal", true, &["ltiResourceLink"], true, &["iframe", "window"], &["application/vnd.ims.lti.v1.ltilink"]),
    ("submission_type_selection", false, &["ltiResourceLink"], false, &["iframe", "window"], &["application/vnd.ims.lti.v1.ltilink"]),
];

/// `DeepLinkingRequest::MODAL_PLACEMENTS`
const MODAL_PLACEMENTS: &[&str] = &[
    "editor_button",
    "assignment_selection",
    "link_selection",
    "migration_selection",
    "course_assignments_menu",
    "module_index_menu_modal",
    "module_menu_modal",
];

/// Whether a 1.3 deep linking launch can take this placement here.
pub(super) fn supported_placement(placement: &str) -> bool {
    DETAILS.iter().any(|d| d.0 == placement)
}

/// `launch_presentation`'s height or width: the placement's setting, else
/// the tool's, `to_i` when present.
fn launch_size(tool: &ExternalToolRow, settings: &Map<String, Value>, placement: &str, key: &str) -> Result<Option<i64>, Fallback> {
    let mut v = extension_setting_prop(tool, settings, placement, key);
    if v.is_null() {
        v = settings.get(key).cloned().unwrap_or(Value::Null);
    }
    Ok(match v {
        Value::Null | Value::Bool(false) => None,
        Value::Number(n) => Some(n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)).unwrap_or(0)),
        Value::String(s) if s.trim().is_empty() => None,
        Value::String(s) => {
            let t = s.trim_start();
            let digits: String = t.chars().take_while(char::is_ascii_digit).collect();
            if digits.is_empty() || t.starts_with(['-', '+']) {
                return Err(Fallback("lti 1.3 launch size string"));
            }
            Some(digits.parse().map_err(|_| Fallback("lti 1.3 launch size"))?)
        }
        _ => return Err(Fallback("lti 1.3 launch size type")),
    })
}

/// `set_custom_fields(placement)` with `custom_` sliced off each key, expanded.
fn custom_claim(settings: &Map<String, Value>, placement: &str, user_id: i64) -> Result<Map<String, Value>, Fallback> {
    let mut custom = Map::new();
    tool_custom_fields(settings, &mut custom, user_id)?;
    if let Some(fields) = settings.get(placement).and_then(|p| p.get("custom_fields")).filter(|v| !v.is_null()) {
        let fields = fields.as_object().ok_or(Fallback("lti 1.3 non-hash placement custom_fields"))?;
        for (k, v) in fields {
            let mut key: String = k
                .chars()
                .map(|ch| if ch.is_alphanumeric() || ch == '_' { ch } else { '_' })
                .collect::<String>()
                .to_lowercase();
            if !key.starts_with("custom_") {
                key = format!("custom_{key}");
            }
            custom.insert(key.replacen("custom_", "", 1), expand_custom_value(v, user_id)?);
        }
    }
    Ok(custom)
}

/// The deep linking launch: everything read and checked before the first
/// write. Returns the login URL and the form params in Rails' order.
#[allow(clippy::too_many_arguments)]
pub(super) async fn resource_selection_login(
    req: &page::Req,
    shell: &Shell,
    course: &db::CourseRow,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    placement: &str,
    secure_params: Option<&str>,
) -> Result<(String, Vec<(String, String)>), Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let login = req.ctx.login.as_ref().ok_or(Fallback("lti 1.3 launch without a user"))?;
    let me = login.user.id;
    let Some(&(_, accept_multiple, accept_types, auto_create, targets, media)) = DETAILS.iter().find(|d| d.0 == placement) else {
        return Err(Fallback("lti 1.3 deep linking placement"));
    };
    // `lti_launch`: `Canvas::Security.decode_jwt(secure_params)`
    let lti_assignment_id = match secure_params.filter(|s| !s.is_empty()) {
        None => None,
        Some(token) => {
            let claims = decode_canvas_jwt(token, req.ctx.clock.now(), false).map_err(|_| Fallback("lti 1.3 invalid secure_params"))?;
            match claims.get("lti_assignment_id") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.clone()),
                Some(_) => return Err(Fallback("lti 1.3 non-string lti_assignment_id")),
            }
        }
    };
    // `Assignment.find_by(lti_context_id:)` for the claims, and
    // `assignment_from_assignment_id`'s `@context.assignments.active` lookup
    let assignment = match &lti_assignment_id {
        None => None,
        Some(lcid) => match rows::assignment_by_lti_context_id(pool, lcid).await? {
            None => None,
            Some((id, ctype, cid, ws, title)) => {
                if ctype != "Course" || cid != course.id || ws == "deleted" {
                    return Err(Fallback("lti 1.3 deep linking assignment elsewhere"));
                }
                if !assignment_readable(req, shell, course.id, id, me).await? {
                    return Err(Fallback("lti 1.3 deep linking assignment unauthorized"));
                }
                Some((id, title))
            }
        },
    };
    let dk_id = tool.developer_key_id.ok_or(Fallback("lti 1.3 tool without a developer key"))?;
    let dk = db::find_developer_key(pool, dk_id).await?.ok_or(Fallback("lti 1.3 developer key"))?;
    let services = super::resource_link::service_scopes(rows::developer_key_scopes(pool, dk_id).await?.as_deref())?;
    if settings.get("oidc_initiation_urls").is_some_and(|v| !v.is_object()) {
        return Err(Fallback("lti 1.3 launch non-hash oidc_initiation_urls"));
    }
    let custom = custom_claim(settings, placement, me)?;
    let height = launch_size(tool, settings, placement, "selection_height")?;
    let width = launch_size(tool, settings, placement, "selection_width")?;
    let file_assoc = page_flag_enabled(req, shell, canvas_db::feature_flags::ContextRef::Account(course.root_account_id), "file_association_access").await?;
    let privacy = super::resource_link::privacy_claims(pool, tool, me, course, &shell.default_host, file_assoc).await?;
    // `adapter.target_link_uri`: the placement's, defaulting to the tool's url
    let target_link_uri = extension_setting_prop(tool, settings, placement, "target_link_uri")
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or(Fallback("lti 1.3 launch no target_link_uri"))?;
    let login_url = match dk.oidc_initiation_url.clone().filter(|u| !u.is_empty()) {
        Some(u) => u,
        None => tool.url.clone().filter(|u| !u.is_empty()).ok_or(Fallback("lti 1.3 launch no tool url"))?,
    };
    let iss = lti_iss().ok_or(Fallback("lti 1.3 launch no lti_iss"))?;
    let jwt_key = crate::security_yml::jwt_encryption_key()?.to_string();
    let enc_key = req.ctx.app.encryption_keys.current().clone();
    let shard = canvas_db::default_shard_id(pool).await?;
    let roles = all_roles_lti13(pool, me, Some(course.id), course.account_id, course.root_account_id).await?;
    let root = db::find_account(pool, course.root_account_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let eula = page_flag_enabled(req, shell, canvas_db::feature_flags::ContextRef::Account(tool.root_account_id), "lti_asset_processor").await?;
    let contexts = super::super::tool_finder::course_contexts(pool, course.id, course.account_id).await?;
    let assoc = super::super::tool_finder::associated_1_1_tool(pool, tool, &contexts, Some(&target_link_uri)).await?;
    let tool_account = match (tool.context_type.as_deref(), tool.context_id) {
        (Some("Course"), Some(id)) if id == course.id => None,
        (Some("Account"), Some(id)) => Some(db::find_account(pool, id).await?.ok_or(Fallback::NOT_FOUND)?),
        _ => return Err(Fallback("lti 1.3 launch tool context")),
    };
    let (lti_id, user_ctx_id) = db::user_lti_ids(pool, me).await?;
    let past_sub = db::find_past_lti_user_id(pool, me, "Course", course.id).await?;
    let past_hint = db::find_past_lti_id(pool, me, "Course", course.id).await?;

    // writes from here on
    let now_naive = req.ctx.clock.now_naive();
    let course_ctx = LaunchCtx {
        kind: "Course",
        id: course.id,
        name: course.name.clone(),
        label: course.course_code.clone(),
        lti_context_id: course.lti_context_id.clone(),
        account_id: course.account_id,
        root_account_id: course.root_account_id,
    };
    let ctx_opaque_id = context_opaque_id(req, &course_ctx, shard).await?;
    let tool_ctx_opaque_id = match &tool_account {
        None => ctx_opaque_id.clone(),
        Some(a) => match &a.lti_context_id {
            Some(id) => id.clone(),
            None => {
                let id = hmac_sha1_hex(&format!("account_{}", shard * IDS_PER_SHARD + a.id), &enc_key);
                db::set_account_lti_context_id(pool, a.id, &id, now_naive).await?;
                id
            }
        },
    };
    let user_opaque = match user_ctx_id {
        Some(id) => id,
        None => {
            let id = hmac_sha1_hex(&format!("user_{}", shard * IDS_PER_SHARD + me), &enc_key);
            db::set_user_lti_context_id(pool, me, &id, now_naive).await?;
            id
        }
    };
    let now = req.ctx.clock.now().timestamp();
    let host = shell.default_host.clone();
    let base_url = req.base_url();
    let dk_global = (shard * IDS_PER_SHARD + dk_id).to_string();
    let deployment_id: String = format!("{}:{tool_ctx_opaque_id}", tool.id).chars().take(255).collect();

    // `deep_link_params`: `Lti::DeepLinkingData.jwt_from`, nils compacted
    let mut data = Map::new();
    data.insert("nonce".into(), json!(random_uuid_v4()));
    data.insert("modal".into(), json!(MODAL_PLACEMENTS.contains(&placement)));
    data.insert("placement".into(), json!(placement));
    if let Some((id, _)) = &assignment {
        data.insert("assignment_id".into(), json!(id));
    }
    let data_jwt = sign_jwt_hs256(&Value::Object(data), &jwt_key);
    let enc = |s: &str| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();

    let mut p = Map::new();
    p.insert(format!("{CLAIM}message_type"), json!("LtiDeepLinkingRequest"));
    p.insert(format!("{CLAIM}version"), json!("1.3.0"));
    p.insert(
        "https://purl.imsglobal.org/spec/lti-dl/claim/deep_linking_settings".into(),
        json!({
            "deep_link_return_url": format!("{base_url}/courses/{}/deep_linking_response?data={}", course.id, enc(&data_jwt)),
            "accept_types": accept_types,
            "accept_presentation_document_targets": targets,
            "accept_media_types": media.join(","),
            "auto_create": auto_create,
            "accept_multiple": accept_multiple,
        }),
    );
    // `add_asset_processor_request_claims!`
    if placement.starts_with("ActivityAssetProcessor") {
        match (&assignment, &lti_assignment_id) {
            (Some((_, title)), Some(lcid)) => {
                p.insert(format!("{CLAIM}activity"), json!({ "id": lcid, "title": title }));
            }
            (None, Some(lcid)) => {
                p.insert(format!("{CLAIM}activity"), json!({ "id": lcid }));
            }
            _ => {}
        }
    }
    p.insert("aud".into(), json!(dk_global));
    p.insert("azp".into(), json!(dk_global));
    p.insert(format!("{CLAIM}deployment_id"), json!(deployment_id));
    p.insert("exp".into(), json!(now + 3600));
    p.insert("iat".into(), json!(now));
    p.insert("iss".into(), json!(iss));
    p.insert("nonce".into(), json!(random_uuid_v4()));
    p.insert("sub".into(), json!(past_sub.or(lti_id.clone())));
    p.insert(format!("{CLAIM}target_link_uri"), json!(target_link_uri));
    for (k, v) in privacy {
        p.insert(k, v);
    }
    p.insert(
        format!("{CLAIM}context"),
        json!({
            "id": ctx_opaque_id,
            "label": course.course_code,
            "title": course.name,
            "type": ["http://purl.imsglobal.org/vocab/lis/v2/course#CourseOffering"],
        }),
    );
    p.insert(
        format!("{CLAIM}tool_platform"),
        json!({ "guid": root.lti_guid, "name": root.name, "version": "cloud", "product_family_code": "canvas" }),
    );
    // `deep_linking_cancel_url(include_host: true, placement:)`: the option
    // lands in the query string
    let mut lp = Map::new();
    lp.insert("document_target".into(), json!("iframe"));
    lp.insert(
        "return_url".into(),
        json!(format!("{base_url}/deep_linking_cancel?include_host=true&placement={}", enc(placement))),
    );
    lp.insert("locale".into(), json!("en"));
    if let Some(h) = height {
        lp.insert("height".into(), json!(h));
    }
    if let Some(w) = width {
        lp.insert("width".into(), json!(w));
    }
    p.insert(format!("{CLAIM}launch_presentation"), Value::Object(lp));
    if services.pns {
        let (k, v) = super::resource_link::notice_service_claim(&host, tool.id);
        p.insert(k, v);
    }
    p.insert("locale".into(), json!("en"));
    p.insert(format!("{CLAIM}roles"), json!(roles));
    p.insert(format!("{CLAIM}custom"), Value::Object(custom));
    services.service_claims(&mut p, &host, course.id);
    p.insert(format!("{CLAIM}lti11_legacy_user_id"), json!(user_opaque));
    // `include_lti1p1_claims?`: the saved `lti_context_id` never equals the uuid `lti_id`
    if lti_id.as_deref() != Some(user_opaque.as_str()) || assoc.is_some() {
        p.insert(format!("{CLAIM}lti1p1"), json!({ "user_id": user_opaque }));
    }
    if eula {
        p.insert(
            format!("{CLAIM}eulaservice"),
            json!({
                "url": format!("http://{host}/api/lti/asset_processor_eulas/{}", tool.id),
                "scope": [EULA_USER_SCOPE, EULA_DEPLOYMENT_SCOPE],
            }),
        );
    }
    p.insert("https://www.instructure.com/placement".into(), json!(placement));
    let cached = json!({
        "post_payload": Value::Object(p),
        "assoc_tool_data": {
            "shared_secret": assoc.as_ref().map(|t| t.shared_secret.clone()),
            "consumer_key": assoc.as_ref().map(|t| t.consumer_key.clone()),
        },
    });
    let verifier = random_hex(64);
    let mut redis = RedisClient::connect().ok_or_else(|| crate::routes::auth::redis_client::unreachable(req.ctx.app.test_mode))?;
    redis.setex(&format!("Course:{ID_TOKEN_PREFIX}{verifier}"), CACHE_TTL, &cached.to_string()).map_err(|err| err.raised(req.ctx.app.test_mode))?;
    let hint = sign_jwt_hs256(
        &json!({
            "verifier": verifier,
            "canvas_domain": host,
            "context_type": "Course",
            "context_id": shard * IDS_PER_SHARD + course.id,
            "canvas_locale": "en",
            "include_storage_target": true,
            "exp": now + HINT_LIFESPAN,
        }),
        &jwt_key,
    );
    let params = vec![
        ("iss".into(), iss),
        ("login_hint".into(), past_hint.unwrap_or_else(|| user_opaque.clone())),
        ("client_id".into(), dk_global),
        ("lti_deployment_id".into(), deployment_id),
        ("target_link_uri".into(), target_link_uri),
        ("lti_message_hint".into(), hint),
        ("canvas_environment".into(), "prod".into()),
        ("canvas_region".into(), "not_configured".into()),
        ("lti_storage_target".into(), "post_message_forwarding".into()),
    ];
    Ok((login_url, params))
}
