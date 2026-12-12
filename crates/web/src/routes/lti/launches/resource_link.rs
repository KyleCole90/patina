//! The LTI 1.3 `LtiResourceLinkRequest` an assignment's tool tag launches
//! (`Lti::LtiAdvantageAdapter#generate_post_payload_for_assignment`): the
//! id_token claims are cached in Redis under a random verifier, as
//! `Lti::RedisMessageClient#cache_launch` does, and the page posts the
//! login-initiation params to the tool.

use canvas_db::lti13_launch as rows;
use serde_json::{Map, Value, json};

use super::super::crypto::{RedisClient, hmac_sha1_hex, random_hex, random_uuid_v4, sign_jwt_hs256};
use super::eula::{
    CACHE_TTL, CLAIM, EULA_DEPLOYMENT_SCOPE, EULA_USER_SCOPE, HINT_LIFESPAN, ID_TOKEN_PREFIX, LaunchCtx, all_roles_lti13,
    context_opaque_id,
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
    file_association_access: bool,
) -> Result<Vec<(String, Value)>, Fallback> {
    privacy_claims_in(pool, tool, user_id, Some(course.id), course.root_account_id, host, file_association_access, false).await
}

/// [`privacy_claims`] in a course or (`course_id` None) an account, where
/// `$CourseSection.sourcedId` stays unexpanded (nil when the root account
/// has `lti_suppress_unresolved_variable_names_in_claims`).
#[allow(clippy::too_many_arguments)]
pub(super) async fn privacy_claims_in(
    pool: &canvas_db::PgPool,
    tool: &ExternalToolRow,
    user_id: i64,
    course_id: Option<i64>,
    root_account_id: i64,
    host: &str,
    file_association_access: bool,
    suppress_unresolved: bool,
) -> Result<Vec<(String, Value)>, Fallback> {
    let user = rows::user(pool, user_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let public = tool.workflow_state == "public";
    let include_name = public || tool.workflow_state == "name_only";
    let include_email = public || tool.workflow_state == "email_only";
    let user_email = if public || include_email {
        rows::email(pool, user_id).await?
    } else {
        None
    };
    let mut out = Vec::new();
    if public {
        let pic = super::lti_user_avatar_url(
            user_id,
            user.avatar_image_url.as_deref(),
            user.avatar_image_source.as_deref(),
            user_email.as_deref(),
            host,
            file_association_access,
        );
        out.push(("picture".to_string(), json!(pic)));
        let obs = match course_id {
            Some(cid) => rows::current_observee_ids(pool, user_id, cid).await?,
            None => Vec::new(),
        };
        let mut mentor_ids: Vec<String> = Vec::new();
        for (_, lti_id, _) in obs {
            if let Some(id) = lti_id.filter(|s| !s.is_empty()) {
                if !mentor_ids.contains(&id) {
                    mentor_ids.push(id);
                }
            }
        }
        if !mentor_ids.is_empty() {
            out.push((format!("{CLAIM}role_scope_mentor"), json!(mentor_ids)));
        }
    }
    if include_email {
        if let Some(e) = user_email {
            out.push(("email".to_string(), json!(e)));
        }
    }
    if include_name {
        let (given, family) = given_family(user.sortable_name.as_deref().unwrap_or_default());
        let person_sis = rows::sis_pseudonym(pool, user_id, course_id, root_account_id)
            .await?
            .and_then(|sp| sp.sis_user_id);
        let course_sis = match course_id {
            Some(cid) => json!(rows::course_sis_source_id(pool, cid).await?),
            None if suppress_unresolved => Value::Null,
            None => json!("$CourseSection.sourcedId"),
        };
        out.push(("name".to_string(), json!(user.name)));
        out.push(("given_name".to_string(), json!(given)));
        out.push(("family_name".to_string(), json!(family)));
        out.push((
            format!("{CLAIM}lis"),
            json!({ "person_sourcedid": person_sis, "course_offering_sourcedid": course_sis }),
        ));
    }
    Ok(out)
}

/// What a course `LtiResourceLinkRequest` launches: an assignment's tag, a
/// module item's tag, or a tool placement.
pub(super) struct CourseLaunch<'a> {
    /// `opts[:resource_type]`: the placement claim and its custom fields
    pub placement: Option<&'a str>,
    pub target_link_uri: String,
    pub return_url: &'a str,
    /// the content tag whose `link_settings` size the frame
    pub tag_id: Option<i64>,
    pub assignment: Option<&'a AssignmentLaunchArgs<'a>>,
    /// `opts[:resource_link]` for a launch without an assignment
    pub resource_link: Option<rows::ResourceLink>,
    /// `tag_from_resource_link&.title`
    pub link_tag_title: Option<String>,
}

/// `Lti::LtiAdvantageAdapter#generate_post_payload` (or
/// `_for_assignment`) in a course. Everything is read and checked before the
/// first write (an unset `lti_context_id`, the Redis entry).
pub(super) async fn course_login(
    req: &page::Req,
    shell: &Shell,
    course: &db::CourseRow,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    spec: CourseLaunch<'_>,
) -> Result<LoginForm, Fallback> {
    let c = LaunchCtx {
        kind: "Course",
        id: course.id,
        name: course.name.clone(),
        label: course.course_code.clone(),
        lti_context_id: course.lti_context_id.clone(),
        account_id: course.account_id,
        root_account_id: course.root_account_id,
    };
    context_login(req, shell, &c, tool, settings, spec).await
}

/// [`course_login`] in a course or an account (`kind` "Account": no AGS,
/// NRPS or mentor claims, and no course label).
pub(super) async fn context_login(
    req: &page::Req,
    shell: &Shell,
    c: &LaunchCtx,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    spec: CourseLaunch<'_>,
) -> Result<LoginForm, Fallback> {
    let in_course = c.kind == "Course";
    let course_id = in_course.then_some(c.id);
    let return_url = spec.return_url;
    let pool = req.ctx.app.db.default_pool();
    let login = req.ctx.login.as_ref().ok_or(Fallback("lti 1.3 launch without a user"))?;
    let user_id = login.user.id;
    // a content tag launch posts to `login_or_launch_url(preferred_launch_url:
    // @resource_url)`; the others to the adapter's `launch_url`
    let launch = match spec.tag_id {
        Some(_) => super::eula::LaunchUrl::Preferred(&spec.target_link_uri),
        None => super::eula::LaunchUrl::Placement(spec.placement),
    };
    let super::eula::LoginKey { dk_id, login_url, iss } = super::eula::login_key(pool, tool, settings, launch).await?;
    // AGS, NRPS and PNS claims follow the key's scopes
    let services = service_scopes(rows::developer_key_scopes(pool, dk_id).await?.as_deref())?;
    let vars = {
        let u = rows::user(pool, user_id).await?.ok_or(Fallback::NOT_FOUND)?;
        let shard = canvas_db::default_shard_id(pool).await?;
        let course = in_course.then(|| (c.id, c.name.as_str(), c.label.as_deref()));
        super::variables::Vars13::launch(
            user_id,
            u.name.as_deref(),
            u.sortable_name.as_deref(),
            course,
            &c.name,
            c.account_id,
            shell.root.id,
            shard,
            &shell.default_host,
        )
    };
    let mut custom = super::deep_linking::custom_claim(settings, spec.placement, &vars)?;
    let parse_dim = |v: Option<&Value>| -> Option<i64> {
        match v {
            Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)),
            Some(Value::String(s)) => {
                let t = s.trim().strip_suffix("px").unwrap_or(s.trim()).trim();
                t.parse::<i64>().ok()
            }
            _ => None,
        }
    };
    let tag_ls: Map<String, Value> = match spec.tag_id {
        None => Map::new(),
        Some(tag_id) => match rows::tag_link_settings(pool, tag_id).await? {
            Some(raw) if !matches!(raw.as_str(), "{}" | "null") => {
                serde_json::from_str::<Map<String, Value>>(&raw).map_err(|_| Fallback("lti 1.3 launch tag link_settings"))?
            }
            _ => Map::new(),
        },
    };
    // `extension_setting(resource_type, :selection_height) || settings[:selection_height]`
    let tool_dim = |key: &str| -> Result<Option<i64>, Fallback> {
        match spec.placement {
            Some(pl) => super::deep_linking::launch_size(tool, settings, pl, key),
            None => Ok(parse_dim(settings.get(key))),
        }
    };
    let pres_height = match parse_dim(tag_ls.get("selection_height")) {
        Some(h) => Some(h),
        None => tool_dim("selection_height")?,
    };
    let pres_width = match parse_dim(tag_ls.get("selection_width")) {
        Some(w) => Some(w),
        None => tool_dim("selection_width")?,
    };
    let mut link = match spec.assignment {
        Some(a) => rows::assignment_resource_link(pool, a.assignment_id).await?,
        None => spec.resource_link,
    };
    // `@assignment.migrate_to_1_3_if_needed!(@tool)`: `update_line_items`
    // with the tag's opaque id as the primary link's `lti_1_1_id`
    let migrate = match spec.assignment {
        // a module item's `tag.migrate_to_1_3_if_needed!`: its 1.3 link
        // gets the tag's opaque id (the caller checked the content is 1.3)
        None => link.as_ref().filter(|l| l.lti_1_1_id.as_deref().is_none_or(str::is_empty)).map(|l| l.id),
        Some(a) => {
            let (active_items, any_links, primary) = rows::migration_state(pool, a.assignment_id).await?;
            match (&primary, active_items) {
                (Some((_, Some(id))), true) if !id.is_empty() => None,
                _ if !active_items => return Err(Fallback("lti 1.3 launch creates a line item")),
                (Some((id, _)), _) => Some(*id),
                (None, _) if any_links => return Err(Fallback("lti 1.3 launch without a primary resource link")),
                (None, _) => None,
            }
        }
    };
    if let Some(raw) = link.as_ref().and_then(|l| l.custom.as_deref()).filter(|c| !matches!(*c, "{}" | "null")) {
        let map: Map<String, Value> = serde_json::from_str(raw).map_err(|_| Fallback("lti 1.3 launch resource link custom params"))?;
        for (k, v) in map {
            custom.insert(k, vars.expand(&v)?);
        }
    }
    // `line_item_for_assignment`: `assignment_line_item?` is the first by created_at
    let (line_item, description) = match spec.assignment {
        Some(a) => (
            canvas_db::lti_ags::first_line_item_id(pool, a.assignment_id).await?,
            rows::assignment_description(pool, a.assignment_id).await?,
        ),
        None => (None, None),
    };
    let root_ref = canvas_db::feature_flags::ContextRef::Account(c.root_account_id);
    let file_assoc = page_flag_enabled(req, shell, root_ref, "file_association_access").await?;
    let suppress = !in_course && page_flag_enabled(req, shell, root_ref, "lti_suppress_unresolved_variable_names_in_claims").await?;
    let privacy =
        privacy_claims_in(pool, tool, user_id, course_id, c.root_account_id, &shell.default_host, file_assoc, suppress).await?;
    let jwt_key = crate::security_yml::jwt_encryption_key()?.to_string();
    let enc_key = req.ctx.app.encryption_keys.current().clone();
    let shard = canvas_db::default_shard_id(pool).await?;
    let target_link_uri = spec.target_link_uri.clone();
    let roles = all_roles_lti13(pool, user_id, course_id, c.account_id, c.root_account_id).await?;
    let root = db::find_account(pool, c.root_account_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let eula = page_flag_enabled(req, shell, canvas_db::feature_flags::ContextRef::Account(tool.root_account_id), "lti_asset_processor").await?;
    let contexts = match course_id {
        Some(cid) => super::super::tool_finder::course_contexts(pool, cid, c.account_id).await?,
        None => super::super::tool_finder::account_contexts(pool, c.id).await?,
    };
    let assoc = super::super::tool_finder::associated_1_1_tool(pool, tool, &contexts, Some(&target_link_uri)).await?;
    // `tool.deployment_id`: the tool's own context's opaque id
    let tool_ctx = match (tool.context_type.as_deref(), tool.context_id) {
        (Some(kind), Some(id)) if kind == c.kind && id == c.id => None,
        (Some("Account"), Some(id)) => Some(db::find_account(pool, id).await?.ok_or(Fallback::NOT_FOUND)?),
        _ => return Err(Fallback("lti 1.3 launch tool context")),
    };
    let (lti_id, user_ctx_id) = db::user_lti_ids(pool, user_id).await?;
    let past_sub = db::find_past_lti_user_id(pool, user_id, c.kind, c.id).await?;
    let past_hint = db::find_past_lti_id(pool, user_id, c.kind, c.id).await?;

    // writes from here on
    let now_naive = req.ctx.clock.now_naive();
    if let (Some(primary_id), Some(tag_id)) = (migrate, spec.tag_id) {
        let rl_1_1 = hmac_sha1_hex(&format!("content_tag_{}", shard * IDS_PER_SHARD + tag_id), &enc_key);
        rows::set_lti_1_1_id(pool, primary_id, &rl_1_1, now_naive).await?;
        // the launch reads the link after the save
        if let Some(l) = link.as_mut().filter(|l| l.id == primary_id) {
            l.lti_1_1_id = Some(rl_1_1);
        }
    }
    let ctx_opaque_id = context_opaque_id(req, c, shard).await?;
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
    let title = spec
        .assignment
        .map(|a| a.title.to_string())
        .filter(|t| !t.trim().is_empty())
        .or_else(|| link.as_ref().and_then(|l| l.title.clone()).filter(|t| !t.trim().is_empty()))
        .or_else(|| spec.link_tag_title.clone().filter(|t| !t.trim().is_empty()))
        .unwrap_or_else(|| c.name.clone());

    let mut p = Map::new();
    p.insert(format!("{CLAIM}message_type"), json!("LtiResourceLinkRequest"));
    p.insert(format!("{CLAIM}version"), json!("1.3.0"));
    p.insert(
        format!("{CLAIM}resource_link"),
        json!({ "id": launch_rl_id, "description": description, "title": title }),
    );
    if let Some(cid) = course_id {
        services.line_item_claim(&mut p, host, cid, line_item);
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
    let mut context_claim = Map::new();
    context_claim.insert("id".into(), json!(ctx_opaque_id));
    if in_course {
        context_claim.insert("label".into(), json!(c.label));
    }
    context_claim.insert("title".into(), json!(c.name));
    let ctx_type = if in_course { "http://purl.imsglobal.org/vocab/lis/v2/course#CourseOffering" } else { "Account" };
    context_claim.insert("type".into(), json!([ctx_type]));
    p.insert(format!("{CLAIM}context"), Value::Object(context_claim));
    p.insert(
        format!("{CLAIM}tool_platform"),
        json!({ "guid": root.lti_guid, "name": root.name, "version": "cloud", "product_family_code": "canvas" }),
    );
    let mut lp = Map::new();
    lp.insert("document_target".into(), json!("iframe"));
    if let Some(h) = pres_height {
        lp.insert("height".into(), json!(h));
    }
    if let Some(w) = pres_width {
        lp.insert("width".into(), json!(w));
    }
    lp.insert("return_url".into(), json!(return_url));
    lp.insert("locale".into(), json!("en"));
    p.insert(format!("{CLAIM}launch_presentation"), Value::Object(lp));
    if services.pns {
        let (k, v) = notice_service_claim(&shell.default_host, tool.id);
        p.insert(k, v);
    }
    p.insert("locale".into(), json!("en"));
    p.insert(format!("{CLAIM}roles"), json!(roles));
    p.insert(format!("{CLAIM}custom"), Value::Object(custom));
    if let Some(cid) = course_id {
        services.service_claims(&mut p, host, cid);
    }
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
    p.insert("https://www.instructure.com/placement".into(), json!(spec.placement));
    let cached = json!({
        "post_payload": Value::Object(p),
        "assoc_tool_data": {
            "shared_secret": assoc.as_ref().map(|t| t.shared_secret.clone()),
            "consumer_key": assoc.as_ref().map(|t| t.consumer_key.clone()),
        },
    });

    let verifier = random_hex(64);
    let mut redis = RedisClient::connect().ok_or_else(|| crate::routes::auth::redis_client::unreachable(req.ctx.app.test_mode))?;
    redis.setex(&format!("{}:{ID_TOKEN_PREFIX}{verifier}", c.kind), CACHE_TTL, &cached.to_string()).map_err(|err| err.raised(req.ctx.app.test_mode))?;
    let hint = sign_jwt_hs256(
        &json!({
            "verifier": verifier,
            "canvas_domain": host,
            "context_type": c.kind,
            "context_id": shard * IDS_PER_SHARD + c.id,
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
