//! The LTI 1.3 `LtiResourceLinkRequest` an assignment's tool tag launches
//! (`Lti::LtiAdvantageAdapter#generate_post_payload_for_assignment`): the
//! id_token claims are cached in Redis under a random verifier, as
//! `Lti::RedisMessageClient#cache_launch` does, and the page posts the
//! login-initiation params to the tool.

use canvas_db::lti13_launch as rows;
use serde_json::{Map, Value, json};

use super::super::crypto::{RedisClient, hmac_sha1_hex, jwt_encryption_keys, random_hex, random_uuid_v4, sign_jwt_hs256};
use super::eula::{
    CACHE_TTL, CLAIM, EULA_DEPLOYMENT_SCOPE, EULA_USER_SCOPE, HINT_LIFESPAN, ID_TOKEN_PREFIX, LaunchCtx, all_roles_lti13,
    context_opaque_id, lti_iss,
};
use super::*;

/// The form the assignment page posts: its action and params in Rails' order.
pub(super) struct LoginForm {
    pub action: String,
    pub params: Vec<(String, String)>,
}

/// `User.name_parts(sortable_name, likely_already_surname_first: true)`: the
/// given and family names.
fn given_family(sortable: &str) -> (String, String) {
    let (first, last, _) = canvas_serializers::user::name_parts(Some(sortable), true);
    (first.unwrap_or_default(), last.unwrap_or_default())
}

/// The developer key's scopes that decide the service claims:
/// `include_platform_notification_service_claims?`,
/// `include_assignment_and_grade_service_claims?` and
/// `include_names_and_roles_service_claims?` (a course context).
pub(super) struct ServiceScopes {
    pub pns: bool,
    /// `developer_key.scopes & TokenScopes::LTI_AGS_SCOPES`
    ags: Vec<String>,
    nrps: bool,
}

const AGS_SCOPES: &[&str] = &[
    "https://purl.imsglobal.org/spec/lti-ags/scope/lineitem",
    "https://purl.imsglobal.org/spec/lti-ags/scope/lineitem.readonly",
    "https://purl.imsglobal.org/spec/lti-ags/scope/result.readonly",
    "https://purl.imsglobal.org/spec/lti-ags/scope/score",
    "https://canvas.instructure.com/lti-ags/progress/scope/show",
];
const NRPS_SCOPE: &str = "https://purl.imsglobal.org/spec/lti-nrps/scope/contextmembership.readonly";
const AGS_CLAIM: &str = "https://purl.imsglobal.org/spec/lti-ags/claim/endpoint";
const NRPS_CLAIM: &str = "https://purl.imsglobal.org/spec/lti-nrps/claim/namesroleservice";

pub(super) fn service_scopes(scopes_yaml: Option<&str>) -> Result<ServiceScopes, Fallback> {
    let scopes: Vec<String> = match scopes_yaml.map(str::trim).filter(|t| !t.is_empty()) {
        None => Vec::new(),
        Some(text) => match crate::api::raised::yaml(text)? {
            canvas_core::yaml::Value::Array(a) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
            canvas_core::yaml::Value::Nil => Vec::new(),
            _ => return Err(Fallback("lti 1.3 scopes yaml")),
        },
    };
    let mut ags: Vec<String> = Vec::new();
    for s in &scopes {
        if AGS_SCOPES.contains(&s.as_str()) && !ags.contains(s) {
            ags.push(s.clone());
        }
    }
    Ok(ServiceScopes { pns: scopes.iter().any(|s| s == PNS_SCOPE), ags, nrps: scopes.iter().any(|s| s == NRPS_SCOPE) })
}

impl ServiceScopes {
    /// `ResourceLinkRequest#add_line_item_url_to_ags_claim!`, which runs
    /// before the standard claims: the claim object starts with `lineitem`.
    pub(super) fn line_item_claim(&self, p: &mut Map<String, Value>, host: &str, course_id: i64, line_item: Option<i64>) {
        if let (false, Some(li)) = (self.ags.is_empty(), line_item) {
            let url = format!("http://{host}/api/lti/courses/{course_id}/line_items/{li}");
            p.insert(AGS_CLAIM.into(), json!({ "lineitem": url }));
        }
    }

    /// `add_assignment_and_grade_service_claims!` and
    /// `add_names_and_roles_service_claims!`, after the custom claim.
    pub(super) fn service_claims(&self, p: &mut Map<String, Value>, host: &str, course_id: i64) {
        if !self.ags.is_empty() {
            let claim = p.entry(AGS_CLAIM).or_insert_with(|| json!({}));
            if let Value::Object(m) = claim {
                m.insert("scope".into(), json!(self.ags));
                m.insert("lineitems".into(), json!(format!("http://{host}/api/lti/courses/{course_id}/line_items")));
            }
        }
        if self.nrps {
            p.insert(
                NRPS_CLAIM.into(),
                json!({
                    "context_memberships_url": format!("http://{host}/api/lti/courses/{course_id}/names_and_roles"),
                    "service_versions": ["2.0"],
                }),
            );
        }
    }
}

const PNS_SCOPE: &str = "https://purl.imsglobal.org/spec/lti/scope/noticehandlers";

/// `add_platform_notification_service_claims!`
pub(super) fn notice_service_claim(host: &str, tool_id: i64) -> (String, Value) {
    (
        format!("{CLAIM}platformnotificationservice"),
        json!({
            "service_versions": ["1.0"],
            "platform_notification_service_url": format!("http://{host}/api/lti/notice-handlers/{tool_id}"),
            "scope": [PNS_SCOPE],
            "notice_types_supported": [
                "LtiHelloWorldNotice",
                "LtiAssetProcessorSubmissionNotice",
                "LtiContextCopyNotice",
                "LtiAssetProcessorContributionNotice",
            ],
        }),
    )
}

/// The claims `add_public_claims!`, `add_include_email_claims!` and
/// `add_include_name_claims!` add for a tool's privacy level, read and checked
/// before any write.
pub(super) async fn privacy_claims(
    pool: &canvas_db::PgPool,
    tool: &ExternalToolRow,
    user_id: i64,
    course: &db::CourseRow,
    host: &str,
) -> Result<Vec<(String, Value)>, Fallback> {
    let user = rows::user(pool, user_id).await?.ok_or(Fallback("lti 1.3 launch user row"))?;
    let public = tool.workflow_state == "public";
    let include_name = public || tool.workflow_state == "name_only";
    let include_email = public || tool.workflow_state == "email_only";
    // `avatar_url` with no arguments: the fallback image unless one is set
    if public && (user.avatar_image_url.is_some() || user.avatar_image_source.as_deref() == Some("gravatar")) {
        return Err(Fallback("lti 1.3 launch user avatar"));
    }
    if public && rows::observes_in_course(pool, user_id, course.id).await? {
        return Err(Fallback("lti 1.3 launch mentorship claims"));
    }
    if include_name && (rows::has_sis_pseudonym(pool, user_id).await? || rows::course_sis_source_id(pool, course.id).await?.is_some()) {
        return Err(Fallback("lti 1.3 launch SIS sourcedids"));
    }
    let mut out = Vec::new();
    if public {
        out.push(("picture".to_string(), json!(format!("http://{host}/images/messages/avatar-50.png"))));
    }
    if include_email {
        if let Some(e) = rows::email(pool, user_id).await? {
            out.push(("email".to_string(), json!(e)));
        }
    }
    if include_name {
        let (given, family) = given_family(user.sortable_name.as_deref().unwrap_or_default());
        out.push(("name".to_string(), json!(user.name)));
        out.push(("given_name".to_string(), json!(given)));
        out.push(("family_name".to_string(), json!(family)));
        out.push((format!("{CLAIM}lis"), json!({ "person_sourcedid": null, "course_offering_sourcedid": null })));
    }
    Ok(out)
}

/// Everything is read and checked before the first write (an unset
/// `lti_context_id`, the Redis entry).
pub(super) async fn assignment_login(
    req: &page::Req,
    shell: &Shell,
    course: &db::CourseRow,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    tag: &TagLaunch<'_>,
    assignment: &AssignmentLaunchArgs<'_>,
    return_url: &str,
) -> Result<LoginForm, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let login = req.ctx.login.as_ref().ok_or(Fallback("lti 1.3 launch without a user"))?;
    let user_id = login.user.id;
    let dk_id = tool.developer_key_id.ok_or(Fallback("lti 1.3 tool without a developer key"))?;
    let dk = db::find_developer_key(pool, dk_id).await?.ok_or(Fallback("lti 1.3 developer key"))?;
    // AGS, NRPS and PNS claims follow the key's scopes
    let services = service_scopes(rows::developer_key_scopes(pool, dk_id).await?.as_deref())?;
    // `settings.dig("oidc_initiation_urls", region)`: unset region, so a hash never matches
    if settings.get("oidc_initiation_urls").is_some_and(|v| !v.is_object()) {
        return Err(Fallback("lti 1.3 launch non-hash oidc_initiation_urls"));
    }
    if settings.get("custom_fields").is_some_and(|v| !v.as_object().is_some_and(|m| m.is_empty())) {
        return Err(Fallback("lti 1.3 launch custom fields"));
    }
    if ["selection_width", "selection_height"].iter().any(|k| settings.get(*k).is_some_and(|v| !v.is_null())) {
        return Err(Fallback("lti 1.3 launch selection size"));
    }
    if rows::tag_link_settings(pool, tag.tag_id).await?.is_some_and(|s| !matches!(s.as_str(), "{}" | "null")) {
        return Err(Fallback("lti 1.3 launch tag link_settings"));
    }
    let mut link = rows::assignment_resource_link(pool, assignment.assignment_id).await?;
    // `@assignment.migrate_to_1_3_if_needed!(@tool)`: `update_line_items`
    // with the tag's opaque id as the primary link's `lti_1_1_id`
    let (active_items, any_links, primary) = rows::migration_state(pool, assignment.assignment_id).await?;
    let migrate = match (&primary, active_items) {
        (Some((_, Some(id))), true) if !id.is_empty() => None,
        _ if !active_items => return Err(Fallback("lti 1.3 launch creates a line item")),
        (Some((id, _)), _) => Some(*id),
        (None, _) if any_links => return Err(Fallback("lti 1.3 launch without a primary resource link")),
        (None, _) => None,
    };
    if link.as_ref().is_some_and(|l| l.custom.as_deref().is_some_and(|c| !matches!(c, "{}" | "null"))) {
        return Err(Fallback("lti 1.3 launch resource link custom params"));
    }
    // `line_item_for_assignment`: `assignment_line_item?` is the first by created_at
    let line_item = canvas_db::lti_ags::first_line_item_id(pool, assignment.assignment_id).await?;
    let description = rows::assignment_description(pool, assignment.assignment_id).await?;
    let privacy = privacy_claims(pool, tool, user_id, course, &shell.default_host).await?;
    let iss = lti_iss().ok_or(Fallback("lti 1.3 launch no lti_iss"))?;
    let jwt_key = jwt_encryption_keys().first().ok_or(Fallback("lti 1.3 launch no jwt key"))?.clone();
    let enc_key = req.ctx.app.encryption_keys.first().ok_or(Fallback("missing encryption key"))?.clone();
    let shard = canvas_db::default_shard_id(pool).await?;
    let target_link_uri = tag.url.to_string();
    // `adapter.launch_url`: `tool.login_or_launch_url`
    let login_url = match dk.oidc_initiation_url.clone().filter(|u| !u.is_empty()) {
        Some(u) => u,
        None => tool.url.clone().filter(|u| !u.is_empty()).ok_or(Fallback("lti 1.3 launch no tool url"))?,
    };
    let roles = all_roles_lti13(pool, user_id, Some(course.id), course.account_id, course.root_account_id).await?;
    let root = db::find_account(pool, course.root_account_id).await?.ok_or(Fallback("lti 1.3 launch root account"))?;
    let eula = page_flag_enabled(req, shell, canvas_db::feature_flags::ContextRef::Account(tool.root_account_id), "lti_asset_processor").await?;
    let contexts = super::super::tool_finder::course_contexts(pool, course.id, course.account_id).await?;
    let assoc = super::super::tool_finder::associated_1_1_tool(pool, tool, &contexts, Some(&target_link_uri)).await?;
    // `tool.deployment_id`: the tool's own context's opaque id
    let tool_ctx = match (tool.context_type.as_deref(), tool.context_id) {
        (Some("Course"), Some(id)) if id == course.id => None,
        (Some("Account"), Some(id)) => Some(db::find_account(pool, id).await?.ok_or(Fallback("lti 1.3 tool account"))?),
        _ => return Err(Fallback("lti 1.3 launch tool context")),
    };
    let (lti_id, user_ctx_id) = db::user_lti_ids(pool, user_id).await?;
    let past_sub = db::find_past_lti_user_id(pool, user_id, "Course", course.id).await?;
    let past_hint = db::find_past_lti_id(pool, user_id, "Course", course.id).await?;

    // writes from here on
    let now_naive = req.ctx.clock.now_naive();
    if let Some(primary_id) = migrate {
        let rl_1_1 = hmac_sha1_hex(&format!("content_tag_{}", shard * IDS_PER_SHARD + tag.tag_id), &enc_key);
        rows::set_lti_1_1_id(pool, primary_id, &rl_1_1, now_naive).await?;
        // the launch reads the link after the save
        if let Some(l) = link.as_mut().filter(|l| l.id == primary_id) {
            l.lti_1_1_id = Some(rl_1_1);
        }
    }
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
    let tool_ctx_opaque_id = match &tool_ctx {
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
    // `Lti::V1p1::Asset.opaque_identifier_for(user)`, saved if unset
    let user_opaque = match user_ctx_id.clone() {
        Some(id) => id,
        None => {
            let id = hmac_sha1_hex(&format!("user_{}", shard * IDS_PER_SHARD + user_id), &enc_key);
            db::set_user_lti_context_id(pool, user_id, &id, now_naive).await?;
            id
        }
    };
    let now = req.ctx.clock.now().timestamp();
    let dk_global = (shard * IDS_PER_SHARD + dk_id).to_string();
    let deployment_id: String = format!("{}:{tool_ctx_opaque_id}", tool.id).chars().take(255).collect();
    let host = &shell.default_host;
    let launch_rl_id = link.as_ref().map(|l| l.resource_link_uuid.clone()).unwrap_or_else(|| ctx_opaque_id.clone());
    let lti_1_1_id = link.as_ref().and_then(|l| l.lti_1_1_id.clone()).filter(|s| !s.is_empty());
    let migrated_rl = lti_1_1_id.as_ref().filter(|id| **id != launch_rl_id).cloned();
    let title = Some(assignment.title)
        .filter(|t| !t.trim().is_empty())
        .map(str::to_string)
        .or_else(|| link.as_ref().and_then(|l| l.title.clone()).filter(|t| !t.trim().is_empty()))
        .unwrap_or_else(|| course.name.clone());

    let mut p = Map::new();
    p.insert(format!("{CLAIM}message_type"), json!("LtiResourceLinkRequest"));
    p.insert(format!("{CLAIM}version"), json!("1.3.0"));
    p.insert(
        format!("{CLAIM}resource_link"),
        json!({ "id": launch_rl_id, "description": description, "title": title }),
    );
    services.line_item_claim(&mut p, host, course.id, line_item);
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
    p.insert(
        format!("{CLAIM}launch_presentation"),
        json!({ "document_target": "iframe", "return_url": return_url, "locale": "en" }),
    );
    if services.pns {
        let (k, v) = notice_service_claim(&shell.default_host, tool.id);
        p.insert(k, v);
    }
    p.insert("locale".into(), json!("en"));
    p.insert(format!("{CLAIM}roles"), json!(roles));
    p.insert(format!("{CLAIM}custom"), json!({}));
    services.service_claims(&mut p, host, course.id);
    p.insert(format!("{CLAIM}lti11_legacy_user_id"), json!(user_opaque));
    // `include_lti1p1_claims?`: the legacy claim above saved `lti_context_id`,
    // which never equals the uuid `lti_id`
    let ids_differ = lti_id.as_deref() != Some(user_opaque.as_str());
    if ids_differ || assoc.is_some() || migrated_rl.is_some() {
        let mut c = Map::new();
        if let Some(rl) = migrated_rl {
            c.insert("resource_link_id".into(), json!(rl));
        }
        c.insert("user_id".into(), json!(user_opaque));
        p.insert(format!("{CLAIM}lti1p1"), Value::Object(c));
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
    p.insert("https://www.instructure.com/placement".into(), Value::Null);
    let cached = json!({
        "post_payload": Value::Object(p),
        "assoc_tool_data": {
            "shared_secret": assoc.as_ref().map(|t| t.shared_secret.clone()),
            "consumer_key": assoc.as_ref().map(|t| t.consumer_key.clone()),
        },
    });

    let verifier = random_hex(64);
    let mut redis = RedisClient::connect().ok_or(Fallback("redis unavailable"))?;
    if !redis.setex(&format!("Course:{ID_TOKEN_PREFIX}{verifier}"), CACHE_TTL, &cached.to_string()) {
        return Err(Fallback("redis setex failed"));
    }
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
    let login_hint = past_hint.unwrap_or_else(|| user_opaque.clone());
    let params = vec![
        ("iss".into(), iss),
        ("login_hint".into(), login_hint),
        ("client_id".into(), dk_global),
        ("lti_deployment_id".into(), deployment_id),
        ("target_link_uri".into(), target_link_uri),
        ("lti_message_hint".into(), hint),
        ("canvas_environment".into(), "prod".into()),
        ("canvas_region".into(), "not_configured".into()),
        ("lti_storage_target".into(), "post_message_forwarding".into()),
    ];
    Ok(LoginForm { action: login_url, params })
}
