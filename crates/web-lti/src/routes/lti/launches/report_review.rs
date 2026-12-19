//! `Lti::AssetProcessorLaunchController`:
//! - `GET /asset_processors/:asset_processor_id/reports/:report_id/launch`
//!   (`#launch_report`, `LtiReportReviewRequest`)
//! - `GET /asset_processors/:asset_processor_id/launch`
//!   (`#launch_settings`, `LtiAssetProcessorSettingsRequest`)
//! Both render the LTI 1.3 login-initiation form with id_token claims cached
//! in Redis as `Lti::RedisMessageClient#cache_launch` does.

use canvas_db::lti13_launch as rows;
use canvas_policy::Policy;
use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_policy::load::{Scope, load as load_facts};
use serde_json::{Map, Value, json};

use super::super::crypto::{RedisClient, hmac_sha1_hex, random_hex, random_uuid_v4, sign_jwt_hs256};
use super::eula::{
    CACHE_TTL, CLAIM, CtxShell, EULA_DEPLOYMENT_SCOPE, EULA_USER_SCOPE, HINT_LIFESPAN, ID_TOKEN_PREFIX, LaunchCtx,
    all_roles_lti13, context_opaque_id, render_launch_page, tool_custom_fields,
};
use super::*;
use crate::page::Req;
use crate::policy_flags::PolicyFlags;

pub async fn launch_report(
    State(app): State<AppState>,
    Path((ap_id, report_id)): Path<(String, String)>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| async move { processor_launch(req, ap_id, Some(report_id)).await }).await
}

pub async fn launch_settings(
    State(app): State<AppState>,
    Path(ap_id): Path<String>,
    req: Request,
) -> Response {
    page::serve(app, req, move |req| async move { processor_launch(req, ap_id, None).await }).await
}

async fn can_update_assignment(req: &Req, shell: &Shell, course_id: i64, assignment_id: i64, me: i64) -> Result<bool, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let scope = Scope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(shell.site_admin)],
        courses: vec![CourseId(course_id)],
    };
    let mut facts = load_facts(pool, &scope).await?;
    let cw_scope = CourseworkScope {
        assignments: vec![assignment_id],
        ..CourseworkScope::default()
    };
    load_coursework(pool, &mut facts, &cw_scope).await?;
    let Some(asg) = facts.coursework.assignments.get(&assignment_id) else {
        return Ok(false);
    };
    let fenv = canvas_flags::Env {
        pool,
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let now = req.ctx.clock.now_naive();
    let mut pf = PolicyFlags::new(&req.ctx.app.flags);
    Ok(pf.settle(&fenv, |fl| Policy::new(&facts, fl, now).grants(asg, Some(UserId(me)), "update")).await?)
}

async fn processor_launch(req: Req, raw_ap: String, raw_report: Option<String>) -> Result<Response, Fallback> {
    // `ApplicationController`'s `require_user` runs first
    let Some(login) = req.ctx.login.as_ref() else {
        return Err(Fallback::LOGIN_REQUIRED);
    };
    let pool = req.ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let ap_id = parse_local_id(&raw_ap, shard)?;
    let report_id = match &raw_report {
        Some(r) => Some(parse_local_id(r, shard)?),
        None => None,
    };
    // before_actions, in order
    let Some(ap) = rows::asset_processor(pool, ap_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let course_id = ap.course_id.ok_or(Fallback::NOT_FOUND)?;
    let Some(course) = db::find_course(pool, course_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    crate::after_write::note_context("Course", course_id);
    crate::after_write::note_error_at(crate::page::error_pages::ErrorAt {
        no_badge: true,
        ..crate::page::error_pages::ErrorAt::new("Course", course_id, None)
    });
    let shell = Shell::load(&req).await?;
    let root_ref = canvas_db::feature_flags::ContextRef::Account(course.root_account_id);
    if !page_flag_enabled(&req, &shell, root_ref, "lti_asset_processor").await? {
        // `require_feature_enabled`: `not_found` in the assignment's course
        return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course_id, None)));
    }
    let cshell = CourseShell::load(&req, &shell, course_id, &["read", "manage_grades", "view_all_grades"]).await?;
    if !cshell.can("read") {
        return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
            page_no_cache: true,
            no_badge: true,
            ..crate::page::error_pages::ErrorAt::new("Course", course_id, None)
        }));
    }
    let me = login.user.id;
    let report = match report_id {
        Some(rid) => {
            let Some(report) = rows::asset_report(pool, rid).await? else {
                return Err(Fallback::not_found_at(crate::page::error_pages::ErrorAt::new("Course", course_id, None)));
            };
            if report.asset_processor_id != ap_id {
                let mut res = (StatusCode::BAD_REQUEST, "invalid_request").into_response();
                res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
                return Ok(res);
            }
            // `asset_report.visible_to_user?`
            let visible = report.submission_id.is_some()
                && ((report.visible_to_owner == Some(true) && report.submission_user_id == Some(me))
                    || cshell.can("manage_grades")
                    || cshell.can("view_all_grades"));
            if !visible {
                return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
                    page_no_cache: true, no_badge: true,
                    ..crate::page::error_pages::ErrorAt::new("Course", course_id, None)
                }));
            }
            Some(report)
        }
        None => {
            if !can_update_assignment(&req, &shell, course_id, ap.assignment_id, me).await? {
                return Err(Fallback::unauthorized_at(crate::page::error_pages::ErrorAt {
                    page_no_cache: true,
                    no_badge: true,
                    ..crate::page::error_pages::ErrorAt::new("Course", course_id, None)
                }));
            }
            None
        }
    };

    // `ReportReviewRequest` / `AssetProcessorSettingsRequest`, everything read before the first write
    let Some(tool) = db::find_external_tool(pool, ap.context_external_tool_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let file_assoc = page_flag_enabled(&req, &shell, canvas_db::feature_flags::ContextRef::Account(course.root_account_id), "file_association_access").await?;
    let privacy = super::resource_link::privacy_claims(pool, &tool, me, &course, &shell.default_host, file_assoc).await?;
    let settings = parse_settings(tool.settings.as_deref())?;
    let report_settings: Value = if report.is_some() {
        match ap.report.as_deref() {
            Some(t) => serde_json::from_str(t).map_err(|err| Fallback::raised("JSON::ParserError", err.to_string()))?,
            None => Value::Null,
        }
    } else {
        Value::Null
    };
    // `unexpanded_custom_parameters`: the tool's custom fields merged with
    // `ap.custom` (and `report["custom"]` for `ReportReviewRequest`)
    let mut custom = Map::new();
    let course_ctx = LaunchCtx {
        kind: "Course",
        id: course.id,
        name: course.name.clone(),
        label: course.course_code.clone(),
        lti_context_id: course.lti_context_id.clone(),
        account_id: course.account_id,
        root_account_id: course.root_account_id,
    };
    let ap_custom: Value = match ap.custom.as_deref() {
        Some(t) => serde_json::from_str(t).map_err(|err| Fallback::raised("JSON::ParserError", err.to_string()))?,
        None => Value::Null,
    };
    let extra_fields = [&ap_custom, report_settings.get("custom").unwrap_or(&Value::Null)];
    let inputs = super::variables::variable_inputs(&settings, &extra_fields);
    let vars = super::variables::Vars13::load(&req.ctx, &req.params, Some(&shell), &shell.default_host, &course_ctx, me, &tool, &inputs, &req.base_url(), Some(ap.assignment_id), None).await?;
    tool_custom_fields(&settings, &mut custom, &vars)?;
    for extra in extra_fields {
        super::resource_link::merge_resource_custom(&mut custom, &vars, extra)?;
    }
    let mut legacy_sourcedid: Option<Value> = None;
    let report_claim_data = if let Some(report) = &report {
        if let Some(ext_raw) = report.extensions.as_deref() {
            if let Ok(Value::Object(ext_map)) = serde_json::from_str::<Value>(ext_raw) {
                if let Some(v) = ext_map.get("https://www.instructure.com/legacy_custom_sourcedid") {
                    legacy_sourcedid = Some(v.clone());
                }
            }
        }
        let claim = submission_claim_id(pool, report).await?;
        Some((claim, report.report_type.clone(), report.asset_uuid.clone()))
    } else {
        None
    };
    let super::eula::LoginKey { dk_id, login_url, iss } = super::eula::login_key(pool, &tool, &settings, super::eula::LaunchUrl::Placement(None), None).await?;
    let services = super::resource_link::service_scopes(rows::developer_key_scopes(pool, dk_id).await?.as_deref())?;
    let supplied_url = if report.is_some() {
        report_settings.get("url").filter(|v| !matches!(v, Value::Null | Value::Bool(false)))
            .map(super::super::reg_services::ruby_to_s)
    } else {
        ap.url.clone()
    };
    let target_link_uri = match supplied_url {
        Some(url) => url,
        None => super::eula::launch_url_13(&tool, &settings, None)?,
    };
    let jwt_key = crate::security_yml::jwt_encryption_key()?.to_string();
    let enc_key = req.ctx.app.encryption_keys.current().clone();
    let roles = all_roles_lti13(pool, me, Some(course.id), course.account_id, course.root_account_id).await?;
    let root = db::find_account(pool, course.root_account_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let contexts = super::super::tool_finder::course_contexts(pool, course.id, course.account_id).await?;
    let assoc = super::super::tool_finder::associated_1_1_tool(pool, &tool, &contexts, Some(&target_link_uri)).await?;
    let installation = super::eula::Installation::load(pool, &tool, "Course", course.id).await?;
    let (lti_id, user_ctx_id) = db::user_lti_ids(pool, me).await?;
    let past_sub = db::find_past_lti_user_id(pool, me, "Course", course.id).await?;
    let past_hint = db::find_past_lti_id(pool, me, "Course", course.id).await?;

    // writes from here on
    let now_naive = req.ctx.clock.now_naive();
    let ctx_opaque_id = context_opaque_id(&req.ctx, &course_ctx, shard).await?;
    let user_opaque = match user_ctx_id {
        Some(id) => id,
        None => {
            let id = hmac_sha1_hex(&format!("user_{}", canvas_db::shards::global_id(shard, me)), &enc_key);
            db::set_user_lti_context_id(pool, me, &id, now_naive).await?;
            id
        }
    };
    let now = req.ctx.clock.now().timestamp();
    let host = shell.default_host.clone();
    let dk_global = (canvas_db::shards::global_id(shard, dk_id)).to_string();
    let deployment_id = installation.deployment_id(&req.ctx, tool.id, shard, &ctx_opaque_id).await?;
    super::eula::validate_message(&iss, &target_link_uri)?;

    let mut p = Map::new();
    let msg_type = if report_claim_data.is_some() {
        "LtiReportReviewRequest"
    } else {
        "LtiAssetProcessorSettingsRequest"
    };
    p.insert(format!("{CLAIM}message_type"), json!(msg_type));
    p.insert(format!("{CLAIM}version"), json!("1.3.0"));
    p.insert(format!("{CLAIM}activity"), json!({ "id": ap.assignment_lti_context_id, "title": ap.assignment_title }));
    if let Some((claim, report_type, asset_uuid)) = report_claim_data {
        p.insert(format!("{CLAIM}submission"), json!({ "id": claim }));
        p.insert(format!("{CLAIM}assetreport_type"), json!(report_type));
        p.insert(format!("{CLAIM}for_user"), json!({ "user_id": lti_id }));
        p.insert(format!("{CLAIM}asset"), json!({ "id": asset_uuid }));
    }
    p.insert("aud".into(), json!(dk_global));
    p.insert("azp".into(), json!(dk_global));
    p.insert(format!("{CLAIM}deployment_id"), json!(deployment_id));
    p.insert("exp".into(), json!(now + 3600));
    p.insert("iat".into(), json!(now));
    p.insert("iss".into(), json!(iss));
    p.insert("nonce".into(), json!(random_uuid_v4()));
    p.insert("sub".into(), json!(past_sub.or(lti_id)));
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
    // `assignment.direct_link`
    let return_url = format!("http://{host}/courses/{}/assignments/{}", course.id, ap.assignment_id);
    p.insert(
        format!("{CLAIM}launch_presentation"),
        json!({ "document_target": "iframe", "return_url": return_url, "locale": "en" }),
    );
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
    p.insert(format!("{CLAIM}lti1p1"), json!({ "user_id": user_opaque }));
    // the controller requires `lti_asset_processor`, so `include_eulaservice_claims?` holds
    p.insert(
        format!("{CLAIM}eulaservice"),
        json!({
            "url": format!("http://{host}/api/lti/asset_processor_eulas/{}", tool.id),
            "scope": [EULA_USER_SCOPE, EULA_DEPLOYMENT_SCOPE],
        }),
    );
    if let Some(ls) = legacy_sourcedid {
        p.insert("https://www.instructure.com/legacy_custom_sourcedid".into(), ls);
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
    let mut redis = RedisClient::connect().ok_or_else(|| crate::routes::auth::redis_client::unreachable(req.ctx.app.test_mode))?;
    redis.setex(&format!("Course:{ID_TOKEN_PREFIX}{verifier}"), CACHE_TTL, &cached.to_string()).map_err(|err| err.raised(req.ctx.app.test_mode))?;
    let hint = sign_jwt_hs256(
        &json!({
            "verifier": verifier,
            "canvas_domain": host,
            "context_type": "Course",
            "context_id": canvas_db::shards::global_id(shard, course.id),
            "canvas_locale": "en",
            "include_storage_target": true,
            "exp": now + HINT_LIFESPAN,
        }),
        &jwt_key,
    );
    let params: Vec<(String, String)> = vec![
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
    render_launch_page(&req, &shell, CtxShell::Course(cshell), &tool, &settings, &login_url, &params, "Course", course.id).await
}

/// Lti::Asset#submission_lti_claim_id. A discussion entry is identified
/// by its version and attachment, other submissions by the attempt.
async fn submission_claim_id(pool: &canvas_db::PgPool, report: &rows::ReportRow) -> Result<Option<String>, Fallback> {
    let Some(submission) = report.submission_id else { return Ok(None) };
    let lti = report.submission_lti_id.as_deref().unwrap_or_default();
    if report.asset_entry_version_id.is_some()
        || (report.asset_attachment_id.is_some() && report.submission_type.as_deref() == Some("discussion_topic"))
    {
        let version = canvas_db::lti_gates_rows::discussion_claim_version(
            pool, report.asset_entry_version_id, submission, report.asset_attachment_id,
        ).await?;
        return Ok(version.map(|(id, attachment)| {
            let attachment = attachment.map(|v| v.to_string()).unwrap_or_default();
            format!("{lti}:{id}:{attachment}")
        }));
    }
    let attempt = match (report.asset_attempt, report.asset_attachment_id) {
        (None, Some(id)) => {
            let yamls = canvas_db::lti_ags::submission_version_yamls(pool, submission).await?;
            super::submission_history_attempt_for_attachment(&yamls, id, report.submission_attempt)
        }
        (attempt, _) => attempt.or(report.submission_attempt),
    };
    let attempt = attempt.map(|v| v.to_string()).unwrap_or_default();
    Ok(Some(format!("{lti}:{attempt}")))
}
