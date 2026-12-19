//! The part of `routes::lti::launches` other areas use; the rest is in
//! rust/crates/web-lti/src/routes/lti/launches.rs.

use std::collections::BTreeMap;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use canvas_db::lti_rows::{self as db, ExternalToolRow};
use serde_json::{Map, Value, json};

use super::crypto::{RedisClient, hmac_sha1_hex, random_hex, random_uuid_v4, sign_lti1_post_params};
use super::settings::{extension_setting_prop, label_for, parse_settings, tool_matches_domain, tool_matches_host, tool_matches_url};

pub mod content_item;
pub mod deep_linking;
pub mod eula;
pub use eula::eula_launch_urls;
pub mod resource_link;
pub mod variables;
use crate::AppState;
use crate::api;
use crate::api::Fallback;
use crate::page::nav::esc;
use crate::page;
use crate::page::{AccountShell, CourseShell, Page, Shell};
pub const IFRAME_ALLOWANCES: &str = "geolocation *; microphone *; camera *; midi *; encrypted-media *; autoplay *; clipboard-write *; display-capture *; fullscreen *";

// ============================================================================
// `GET /courses/{course_id}/external_tools/{id}` (HTML via shared `page::render`)
// ============================================================================

/// The student card is the only placement that passes a selected user
/// through to the adapter. Both versions require the same visibility and
/// enrollment checks.
pub struct CardStudent {
    pub global_id: i64,
    pub lti_id: Option<String>,
}

/// `ToolFinder.from_url` with either an existing resource link's tool
/// preference or the client and LTI version requested by `retrieve`.
/// URL lookups follow Lti::ToolFinder's deployment priority. The
/// tool index's alphabetical order can pick an unrelated deployment.
pub async fn launch_candidates(
    pool: &canvas_db::PgPool,
    course: Option<i64>,
    accounts: &[i64],
) -> Result<Vec<ExternalToolRow>, Fallback> {
    use super::tool_finder::{self, ToolContext};
    let contexts: Vec<_> = course.into_iter().map(ToolContext::Course)
        .chain(accounts.iter().copied().map(ToolContext::Account)).collect();
    Ok(tool_finder::potential_matching_tools(pool, &contexts, false, None, None).await?
        .into_iter().map(|r| r.tool)
        .filter(|t| !matches!(t.workflow_state.as_str(), "deleted" | "disabled"))
        .collect())
}

pub fn selection_unauthorized(course_id: i64) -> Fallback {
    Fallback::unauthorized_at(crate::page::error_pages::ErrorAt::new("Course", course_id, None))
}

/// `generate_params_deprecated`'s body order: the OAuth header params, the
/// rest sorted, then the signature.
pub fn oauth_body_order(signed: &BTreeMap<String, String>) -> Vec<(&str, &str)> {
    const HEAD: [&str; 5] = ["oauth_consumer_key", "oauth_signature_method", "oauth_timestamp", "oauth_nonce", "oauth_version"];
    let mut ordered: Vec<(&str, &str)> = HEAD.iter().filter_map(|k| signed.get(*k).map(|v| (*k, v.as_str()))).collect();
    ordered.extend(
        signed
            .iter()
            .filter(|(k, _)| !HEAD.contains(&k.as_str()) && k.as_str() != "oauth_signature")
            .map(|(k, v)| (k.as_str(), v.as_str())),
    );
    if let Some(sig) = signed.get("oauth_signature") {
        ordered.push(("oauth_signature", sig.as_str()));
    }
    ordered
}

/// Ruby's `CGI.escape` (what `Hash#to_query` uses).
pub fn cgi_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `Lti::ToolFinder.from_url`: the exact, then query-tolerant, then domain
/// match; the preferred tool wins when it `matches_host?` the url, unless it
/// is 1.1 and the match is 1.3.
pub fn find_tool_from_url(
    tools: &[ExternalToolRow],
    url: &str,
    preferred_tool_id: Option<i64>,
) -> Option<ExternalToolRow> {
    let matched = tools
        .iter()
        .find(|t| tool_matches_url(t, url, true))
        .or_else(|| tools.iter().find(|t| tool_matches_url(t, url, false)))
        .or_else(|| tools.iter().find(|t| tool_matches_domain(t, url)));
    let preferred = preferred_tool_id.and_then(|pid| {
        tools
            .iter()
            .find(|t| t.id == pid && tool_matches_host(t, url))
    });
    match preferred {
        Some(p) if !(matched.is_some_and(|m| m.lti_version == "1.3") && p.lti_version != "1.3") => Some(p.clone()),
        _ => matched.cloned(),
    }
}

pub async fn preflight_custom_fields_ctx(
    ctx: &crate::ctx::Ctx,
    settings: &Map<String, Value>,
    placement: Option<&str>,
    allow_logout_service: bool,
) -> Result<String, Fallback> {
    let pool = ctx.app.db.default_pool();
    let uid = ctx.login.as_ref().map_or(0, |l| l.user.id);
    let (user_tz, root_tz) =
        canvas_db::gradebook_rows::user_and_root_time_zones(pool, uid, ctx.domain_root_account.id).await?;
    variables::preflight_custom_fields(settings, placement, allow_logout_service, user_tz.as_deref(), root_tz.as_deref())
}

/// What a 1.1 launch reads from the request: the context, and
/// `request.host_with_port` and its scheme.
pub struct LaunchReq<'a> {
    pub shell: Option<&'a Shell>,
    pub params: &'a crate::api::Params,
    pub ctx: &'a crate::ctx::Ctx,
    pub host: &'a str,
    pub scheme: &'a str,
    pub assignment_id: Option<i64>,
    pub tag_id: Option<i64>,
    pub selection: Option<&'a str>,
    pub content: Option<&'a content_item::Message>,
    pub student: Option<&'a CardStudent>,
}

impl<'a> LaunchReq<'a> {
    pub fn of(req: &'a page::Req, shell: &'a Shell) -> LaunchReq<'a> {
        LaunchReq { shell: Some(shell), params: &req.params, assignment_id: None, tag_id: None, ctx: &req.ctx, host: &req.host, scheme: &req.scheme, student: None, content: None, selection: req.params.get("selection") }
    }

    pub fn with_content(mut self, content: Option<&'a content_item::Message>, student: Option<&'a CardStudent>) -> Self {
        self.content = content;
        self.student = student;
        self
    }

    pub fn unselected(req: &'a page::Req, shell: &'a Shell) -> LaunchReq<'a> {
        LaunchReq { selection: None, ..Self::of(req, shell) }
    }

    pub fn base_url(&self) -> String {
        format!("{}://{}", self.scheme, self.host)
    }
}

/// What `LtiOutbound::ToolLaunch#generate` takes from its caller: the
/// resource link and, for a placement launch, its `resource_type`.
pub struct LaunchShape<'a> {
    pub resource_link_id: &'a str,
    pub resource_link_title: &'a str,
    pub resource_type: Option<&'a str>,
}

/// The context `LtiContextCreator#convert` describes to a 1.1 launch.
#[derive(Clone, Copy)]
pub enum LtiContext<'a> {
    Course(&'a db::CourseRow),
    Account(&'a LtiAccount),
    Group(&'a db::GroupRow),
}

/// An account as `Lti::LtiAccountCreator` reads it.
pub struct LtiAccount {
    pub id: i64,
    pub name: String,
    pub root_account_id: i64,
    pub sis_source_id: Option<String>,
}

impl LtiContext<'_> {
    pub fn id(self) -> i64 {
        match self {
            LtiContext::Course(c) => c.id,
            LtiContext::Group(g) => g.id,
            LtiContext::Account(a) => a.id,
        }
    }
    pub fn db_type(self) -> &'static str {
        match self {
            LtiContext::Course(_) => "Course",
            LtiContext::Group(_) => "Group",
            LtiContext::Account(_) => "Account",
        }
    }
    pub fn name(&self) -> &str {
        match self {
            LtiContext::Course(c) => &c.name,
            LtiContext::Group(g) => g.name.as_deref().unwrap_or_default(),
            LtiContext::Account(a) => &a.name,
        }
    }
    pub fn course_id(self) -> Option<i64> {
        match self {
            LtiContext::Course(c) => Some(c.id),
            LtiContext::Group(g) => (g.context_type == "Course").then_some(g.context_id),
            LtiContext::Account(_) => None,
        }
    }
    /// the account whose chain the roles read
    pub fn account_id(self) -> i64 {
        match self {
            LtiContext::Course(c) => c.account_id,
            LtiContext::Group(g) => g.account_id,
            LtiContext::Account(a) => a.id,
        }
    }
    pub fn root_account_id(self) -> i64 {
        match self {
            LtiContext::Course(c) => c.root_account_id,
            LtiContext::Group(g) => g.root_account_id,
            LtiContext::Account(a) => a.root_account_id,
        }
    }
}

/// `Lti::V1p1::Asset.opaque_identifier_for(user, context: course)`
/// (`Lti::LtiUserCreator`): the user's past id in the course or the stored
/// `lti_context_id`; with none stored, `computed` is saved and used.
pub async fn user_opaque_identifier(
    pool: &canvas_db::PgPool,
    user_id: i64,
    context_type: &str,
    context_id: i64,
    computed: String,
    now: chrono::NaiveDateTime,
) -> Result<String, Fallback> {
    match db::user_lti_ids(pool, user_id).await?.1 {
        Some(stored) => Ok(db::find_past_lti_id(pool, user_id, context_type, context_id).await?.unwrap_or(stored)),
        None => {
            db::set_user_lti_context_id(pool, user_id, &computed, now).await?;
            Ok(computed)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn lti1_html_params(
    req: &LaunchReq<'_>,
    lctx: LtiContext<'_>,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    effective_url: &str,
    context_id: &str,
    return_url: &str,
    shape: &LaunchShape<'_>,
    shard: i64,
    tz_iana: &str,
) -> Result<BTreeMap<String, String>, Fallback> {
    launch_fields(req, lctx, tool, settings, effective_url, context_id, return_url, shape, shard, tz_iana, false).await
}

/// `BasicLTI::Sourcedid#to_s` runs under the tool's shard: its ids are
/// relative to that shard, not to the login one.
pub fn sourcedid_payload(login: i64, tool_id: i64, course_id: i64, assignment_id: i64, user_id: i64) -> String {
    let home = canvas_core::id::GlobalId(tool_id).shard();
    let rel = |id: i64| if home == 0 { id } else { canvas_db::shards::relative_to(id, login, home).unwrap_or(id) };
    format!("{}-{}-{}-{}", rel(tool_id), rel(course_id), rel(assignment_id), rel(user_id))
}

#[allow(clippy::too_many_arguments)]
pub fn add_assignment_outcomes(
    params: &mut BTreeMap<String, String>, login: i64, tool_id: i64, course_id: i64, assignment_id: i64,
    submission_types: &str, me: i64, key: &str, base_url: &str,
) {
    // `ToolLaunch#for_assignment!`
    let learner = params
        .get("roles")
        .is_some_and(|r| r.split(',').any(|x| x == "Learner" || x == "urn:lti:role:ims/lis/Learner"));
    if learner {
        let payload = sourcedid_payload(login, tool_id, course_id, assignment_id, me);
        let sig = hmac_sha1_hex(&payload, key);
        params.insert("lis_result_sourcedid".into(), format!("{payload}-{sig}"));
    }
    params.insert(
        "lis_outcome_service_url".into(),
        format!("{base_url}/api/lti/v1/tools/{}/grade_passback", crate::shard::to_param(tool_id)),
    );
    params.insert(
        "ext_ims_lis_basic_outcome_url".into(),
        format!("{base_url}/api/lti/v1/tools/{}/ext_grade_passback", crate::shard::to_param(tool_id)),
    );
    // `LtiAssignmentCreator::SUBMISSION_TYPES_MAP`
    let return_types: Vec<&str> = submission_types
        .split(',')
        .flat_map(|t| match t.trim() {
            "online_upload" => &["file"][..],
            "online_url" | "basic_lti_launch" => &["url"][..],
            "external_tool" => &["url", "text"][..],
            _ => &[][..],
        })
        .copied()
        .collect();
    params.insert("ext_outcome_data_values_accepted".into(), return_types.join(","));
    for k in [
        "ext_outcome_result_total_score_accepted",
        "ext_outcome_submission_submitted_at_accepted",
        "ext_outcome_submission_needs_additional_review_accepted",
        "ext_outcome_submission_prioritize_non_tool_grade_accepted",
    ] {
        params.insert(k.into(), "true".into());
    }
    params.insert(
        "ext_outcomes_tool_placement_url".into(),
        format!("{base_url}/api/lti/v1/turnitin/outcomes_placement/{}", tool_id),
    );
}

/// NewQuizzes::LaunchDataBuilder requests a subset of VariableExpander's
/// fields. It does not create a user identifier or an OAuth launch.
pub async fn new_quiz_fields(
    req: &page::Req,
    tool: &ExternalToolRow,
    course: Option<&db::CourseRow>,
    account_id: i64,
    assignment: Option<(&db::AssignmentLookupRow, i64)>,
    return_url: &str,
) -> Result<BTreeMap<String, String>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let shard = canvas_db::default_shard_id(pool).await?;
    let me = req.ctx.login.as_ref().ok_or(Fallback::LOGIN_REQUIRED)?.user.id;
    let account;
    let (lctx, stored) = if let Some(course) = course {
        (LtiContext::Course(course), course.lti_context_id.clone())
    } else {
        let row = db::find_account(pool, account_id).await?.ok_or(Fallback::NOT_FOUND)?;
        account = LtiAccount {
            id: row.id,
            root_account_id: row.resolved_root_id(),
            sis_source_id: db::account_sis_source_id(pool, account_id).await?,
            name: row.name,
        };
        (LtiContext::Account(&account), row.lti_context_id)
    };
    let placement = if assignment.is_some() {
        None
    } else if course.is_some() {
        Some("course_navigation")
    } else {
        Some("account_navigation")
    };
    let settings = parse_settings(tool.settings.as_deref())?;
    let tz = preflight_custom_fields_ctx(&req.ctx, &settings, placement, true).await?;
    let ctx = eula::LaunchCtx {
        kind: lctx.db_type(), id: lctx.id(), name: lctx.name().into(),
        label: course.and_then(|c| c.course_code.clone()), lti_context_id: stored,
        account_id: lctx.account_id(), root_account_id: lctx.root_account_id(),
    };
    let key = req.ctx.app.encryption_keys.current();
    let context_id = eula::context_opaque_id(&req.ctx, &ctx, shard).await?;
    let resource = match assignment {
        Some((_, tag)) => hmac_sha1_hex(&format!("content_tag_{}", canvas_core::id::GlobalId(tag).local()), key),
        None => context_id.clone(),
    };
    let shape = LaunchShape {
        resource_link_id: &resource,
        resource_link_title: assignment.and_then(|(a, _)| a.title.as_deref()).unwrap_or(&tool.name),
        resource_type: placement,
    };
    let mut fields = launch_fields(
        &LaunchReq {
            shell: None, params: &req.params, ctx: &req.ctx, host: &req.host, scheme: &req.scheme,
            assignment_id: None, tag_id: None, selection: None, content: None, student: None,
        },
        lctx, tool, &settings, tool.url.as_deref().unwrap_or_default(),
        &context_id, return_url, &shape, shard, &tz, true,
    ).await.map_err(Fallback::after_write)?;
    if let Some((a, _)) = assignment
        && req.params.get("participant_session_id").is_none_or(|s| s.trim().is_empty())
    {
        add_assignment_outcomes(&mut fields, shard, tool.id, a.context_id, a.id, a.submission_types.as_deref().unwrap_or(""),
                                me, key, &req.base_url());
    }
    Ok(fields)
}

pub async fn launch_fields(
    req: &LaunchReq<'_>,
    lctx: LtiContext<'_>,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    effective_url: &str,
    context_id: &str,
    return_url: &str,
    shape: &LaunchShape<'_>,
    shard: i64,
    tz_iana: &str,
    native: bool,
) -> Result<BTreeMap<String, String>, Fallback> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    // LtiOutbound::ToolLaunch#generate escapes the selected HTML before signing.
    if let Some(html) = req.selection {
        out.insert("text".into(), cgi_escape(html));
    }
    let pool = req.ctx.app.db.default_pool();
    let root = db::find_account(pool, lctx.root_account_id())
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let key = req
        .ctx
        .app
        .encryption_keys.current();

    out.insert("lti_message_type".into(), "basic-lti-launch-request".into());
    out.insert("lti_version".into(), "LTI-1p0".into());
    out.insert("resource_link_id".into(), shape.resource_link_id.to_string());
    out.insert("resource_link_title".into(), shape.resource_link_title.to_string());
    out.insert("context_id".into(), context_id.to_string());
    out.insert("context_title".into(), lctx.name().to_string());
    if let LtiContext::Course(course) = lctx
        && let Some(code) = &course.course_code
    {
        out.insert("context_label".into(), code.clone());
    }
    // `HostUrl.outgoing_email_address` with no `outgoing_mail.yml`
    out.insert(
        "tool_consumer_instance_contact_email".into(),
        "notifications@unknowndomain.example.com".into(),
    );

    let privacy = tool.workflow_state.as_str();
    let is_public = native || privacy == "public";
    let include_name = is_public || privacy == "name_only";
    let include_email = is_public || privacy == "email_only";

    if let Some(ref login) = req.ctx.login {
        let user = &login.user;
        let uname = user.name.as_deref().unwrap_or("");
        if !native {
            let computed = hmac_sha1_hex(&format!("user_{}", canvas_db::shards::global_id(shard, user.id)), key);
            let user_opaque = user_opaque_identifier(pool, user.id, lctx.db_type(), lctx.id(), computed, req.ctx.clock.now_naive()).await?;
            if privacy != "anonymous" || !effective_url.contains("edu-apps.org") {
                out.insert("user_id".into(), user_opaque);
            }
        }
        if include_name {
            out.insert("lis_person_name_full".into(), uname.to_string());
            let (first, last) = uname.split_once(' ').unwrap_or((uname, ""));
            out.insert("lis_person_name_given".into(), first.to_string());
            out.insert("lis_person_name_family".into(), last.to_string());
        }
        let prefer_sis_email = |v: Option<&Value>| match v {
            Some(Value::Bool(true)) => true,
            Some(Value::String(s)) => s.eq_ignore_ascii_case("true"),
            _ => false,
        };
        let wants_sis_email = prefer_sis_email(settings.get("prefer_sis_email"))
            || prefer_sis_email(settings.get("tool_configuration").and_then(|tc| tc.get("prefer_sis_email")));
        let sis_ps = if is_public || (include_email && wants_sis_email) {
            canvas_db::lti13_launch::sis_pseudonym(pool, user.id, lctx.course_id(), lctx.root_account_id()).await?
        } else {
            None
        };
        let user_email = if include_email || is_public {
            canvas_db::lti13_launch::email(pool, user.id).await?
        } else {
            None
        };
        if include_email {
            let sis_em = if wants_sis_email {
                match &sis_ps {
                    Some(sp) => canvas_db::lti13_launch::sis_email_for_pseudonym(pool, sp.id, sp.sis_communication_channel_id).await?,
                    None => None,
                }
            } else {
                None
            };
            if let Some(em) = sis_em.or_else(|| user_email.clone()) {
                out.insert("lis_person_contact_email_primary".into(), em);
            }
        }
        if is_public {
            let (avatar_url, avatar_source, _) =
                db::user_public_launch_facts(pool, user.id, login.pseudonym.as_ref().map(|p| p.id)).await?;
            let host = req.ctx.test_host.clone().unwrap_or_else(|| "localhost".into());
            let file_assoc = account_flag_enabled(req.ctx, lctx.root_account_id(), "file_association_access").await?;
            let avatar = lti_user_avatar_url(
                user.id,
                avatar_url.as_deref(),
                avatar_source.as_deref(),
                user_email.as_deref(),
                &host,
                file_assoc,
            );
            out.insert("user_image".into(), avatar);
            if let Some(sis_uid) = sis_ps.as_ref().and_then(|sp| sp.sis_user_id.as_deref()) {
                out.insert("lis_person_sourcedid".into(), sis_uid.to_string());
            } else if matches!(req.content, Some(content_item::Message::Request(..))) {
                out.insert("lis_person_sourcedid".into(), String::new());
            }
            if let LtiContext::Course(course) = lctx {
                if let Some(csis) = canvas_db::lti13_launch::course_sis_source_id(pool, course.id).await? {
                    out.insert("lis_course_offering_sourcedid".into(), csis);
                }
            }
            out.insert("custom_canvas_user_id".into(), user.id.to_string());
            if let Some(ref p) = login.pseudonym {
                out.insert("custom_canvas_user_login_id".into(), p.unique_id.clone());
            }
            match lctx {
                LtiContext::Course(course) => {
                    out.insert("custom_canvas_course_id".into(), course.id.to_string());
                    out.insert("custom_canvas_workflow_state".into(), course.workflow_state.clone());
                }
                LtiContext::Group(_) => {}
                LtiContext::Account(a) => {
                    out.insert("custom_canvas_account_id".into(), a.id.to_string());
                    // `$Canvas.account.sisSourceId` stays as written when nil
                    out.insert(
                        "custom_canvas_account_sis_id".into(),
                        a.sis_source_id.clone().unwrap_or_else(|| "$Canvas.account.sisSourceId".into()),
                    );
                }
            }
            // `$Canvas.api.domain`: `HostUrl.context_host`, the default host
            out.insert("custom_canvas_api_domain".into(), host);
        }
        let computed = compute_lti_roles(
            pool,
            user.id,
            lctx.course_id(),
            lctx.account_id(),
            lctx.root_account_id(),
        )
        .await?;
        if !native && is_public && computed.roles.contains("Mentor") {
            if let Some(cid) = lctx.course_id() {
                let obs = canvas_db::lti13_launch::current_observee_ids(pool, user.id, cid).await?;
                let mut mentor_ids = Vec::with_capacity(obs.len());
                for (obs_id, _, obs_ctx_id) in obs {
                    let oid = match obs_ctx_id {
                        Some(s) => s,
                        None => {
                            let c = hmac_sha1_hex(&format!("user_{}", canvas_db::shards::global_id(shard, obs_id)), key);
                            user_opaque_identifier(pool, obs_id, lctx.db_type(), lctx.id(), c, req.ctx.clock.now_naive()).await?
                        }
                    };
                    if !mentor_ids.contains(&oid) {
                        mentor_ids.push(oid);
                    }
                }
                if !mentor_ids.is_empty() {
                    out.insert("role_scope_mentor".into(), mentor_ids.join(","));
                }
            }
        }
        out.insert("roles".into(), computed.roles);
        out.insert("ext_roles".into(), computed.ext_roles);
        // an account context fails `COURSE_GUARD`: the variable stays as written
        let state = computed.enrollment_state.unwrap_or_else(|| "$Canvas.enrollment.enrollmentState".into());
        out.insert("custom_canvas_enrollment_state".into(), state);
    }

    if let Some(placement) = shape.resource_type {
        let dim_param = |key: &str, default: &str| -> String {
            match extension_setting_prop(tool, settings, placement, key) {
                Value::Number(n) if n.as_i64().unwrap_or(0) > 0 => n.to_string(),
                Value::String(s) if !s.is_empty() && s != "0" => s,
                _ => default.to_string(),
            }
        };
        out.insert("launch_presentation_width".into(), dim_param("selection_width", "800"));
        out.insert("launch_presentation_height".into(), dim_param("selection_height", "400"));
    }
    let locale = req.shell.map_or("en", |s| s.locale.as_str());
    out.insert("launch_presentation_locale".into(), locale.into());
    out.insert("launch_presentation_document_target".into(), "iframe".into());
    out.insert("launch_presentation_return_url".into(), return_url.to_string());
    if let Some(guid) = root.lti_guid {
        out.insert("tool_consumer_instance_guid".into(), guid);
    }
    out.insert("tool_consumer_instance_name".into(), root.name);
    out.insert("tool_consumer_info_product_family_code".into(), "canvas".into());
    out.insert("tool_consumer_info_version".into(), "cloud".into());
    out.insert("oauth_callback".into(), "about:blank".into());

    let api_domain = req.ctx.test_host.as_deref().unwrap_or("localhost");
    let base_url = req.base_url();
    let (course_id, course_name, course_wf) = match lctx {
        LtiContext::Course(c) => (Some(c.id), Some(c.name.as_str()), Some(c.workflow_state.as_str())),
        LtiContext::Account(_) | LtiContext::Group(_) => (None, None, None),
    };
    let enroll_state_ref = out
        .get("custom_canvas_enrollment_state")
        .filter(|s| s.as_str() != "$Canvas.enrollment.enrollmentState")
        .cloned();
    let root_guid_ref = out.get("tool_consumer_instance_guid").cloned();
    let launch_ctx = eula::LaunchCtx {
        kind: lctx.db_type(), id: lctx.id(), name: lctx.name().to_owned(), label: match lctx {
            LtiContext::Course(c) => c.course_code.clone(), _ => None,
        },
        lti_context_id: Some(context_id.to_owned()), account_id: lctx.account_id(), root_account_id: lctx.root_account_id(),
    };
    let extra = variables::Vars13::for_legacy(req.ctx, req.params, req.shell, api_domain, &base_url, &launch_ctx, tool, settings, req.assignment_id, req.tag_id).await?;
    let ectx = variables::ExpandCtx {
        extra: extra.as_ref(),
        shard,
        tool_id: tool.id,
        context_opaque_id: context_id,
        context_name: lctx.name(),
        course_id,
        course_name,
        course_workflow_state: course_wf,
        account_id: lctx.account_id(),
        root_account_id: lctx.root_account_id(),
        root_lti_guid: root_guid_ref.as_deref(),
        user_id: req.ctx.login.as_ref().map(|l| l.user.id),
        user_name: req.ctx.login.as_ref().and_then(|l| l.user.name.as_deref()),
        time_zone_iana: tz_iana,
        pseudonym_id: req.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()).map(|p| p.id),
        pseudonym_unique_id: req.ctx.login.as_ref().and_then(|l| l.pseudonym.as_ref()).map(|p| p.unique_id.as_str()),
        enrollment_state: enroll_state_ref.as_deref(),
        resource_link_id: shape.resource_link_id,
        resource_link_title: shape.resource_link_title,
        api_domain,
        base_url: &base_url,
        scheme: req.scheme,
        locale,
        allow_logout_service: true,
        encryption_key: key,
        now_ts: req.ctx.clock.now().timestamp(),
    };
    let mut expanded = BTreeMap::new();
    variables::append_and_expand_custom_fields(&mut expanded, settings, shape.resource_type, &ectx);
    if native {
        out.retain(|k, _| matches!(k.as_str(),
            "roles" | "ext_roles" | "resource_link_id" | "resource_link_title" |
            "context_id" | "context_title" | "context_label" | "user_image" |
            "lis_person_name_full" | "lis_person_name_given" | "lis_person_name_family" |
            "lis_person_contact_email_primary" | "launch_presentation_locale" |
            "launch_presentation_return_url" | "tool_consumer_instance_guid" |
            "tool_consumer_instance_name" | "tool_consumer_info_product_family_code" |
            "tool_consumer_info_version" | "custom_canvas_workflow_state" |
            "custom_canvas_account_id" | "custom_canvas_account_sis_id"
        ));
    }
    if let Some(student) = req.student {
        out.insert("ext_lti_student_id".into(), student.global_id.to_string());
    }
    if let Some(message) = req.content {
        message.apply(&mut out, effective_url);
    }
    out.extend(expanded);
    Ok(out)
}

/// An `external_tool` assignment, as `content_tag_redirect` launches it.
pub struct AssignmentLaunchArgs<'a> {
    pub course_id: i64,
    pub assignment_id: i64,
    pub title: &'a str,
    pub points_possible: Option<f64>,
    pub lti_context_id: Option<&'a str>,
    pub submission_types: &'a str,
    /// `@assignment.quiz_lti?`: the tag's own tool is the Quizzes 2 tool
    pub quiz_lti: bool,
    /// `set_return_url`'s answer for a `quiz_lti?` assignment, from the
    /// referer; `None` keeps the `external_tool_redirect` success url
    pub quiz_return_url: Option<String>,
}

/// What the assignment page needs from the launch.
pub struct AssignmentLaunch {
    pub tool_id: i64,
    pub tool_name: String,
    pub selection_width: Value,
    pub selection_height: Value,
    /// `tag.new_tab`: a window launch, with no `redirect_return_*` ENV
    pub new_tab: bool,
    pub success_url: String,
    pub tool_form_id: String,
    pub form_submit_delay: Option<String>,
    /// The insecure-content notice and `lti/_launch_iframe`
    pub html: String,
    /// The `Lti::AppUtil::TOOL_DISPLAY_TEMPLATES` key rendered
    pub display_type: String,
}

/// How `content_tag_redirect` renders a tag launch.
#[derive(Clone, Copy)]
pub enum TagFrame<'a> {
    /// `lti/framed_launch`
    Framed,
    /// `lti/unframed_launch` (`assignments#tool_launch` with `display=borderless`)
    Borderless,
    /// A module item: `params[:display]` when present, else the tool's
    /// `assignment_selection` display_type
    Display(Option<&'a str>),
}

/// `Lti::AppUtil::TOOL_DISPLAY_TEMPLATES`' keys
pub const TOOL_DISPLAY_TYPES: &[&str] =
    &["borderless", "in_rce", "full_width", "in_context", "in_nav_context", "default", "full_width_in_context", "full_width_with_nav"];

/// `ApplicationController#content_tag_redirect` for an assignment's LTI 1.1
/// tool tag: `LtiOutboundAdapter#generate_post_payload_for_assignment`.
pub async fn assignment_launch(
    req: &page::Req,
    shell: &Shell,
    a: &AssignmentLaunchArgs<'_>,
) -> Result<Result<AssignmentLaunch, Response>, Fallback> {
    assignment_launch_inner(req, shell, a, TagFrame::Framed).await
}

/// Like [`assignment_launch`], rendered with `lti/unframed_launch` for
/// `display=borderless` (`assignments#tool_launch`).
pub async fn assignment_launch_borderless(
    req: &page::Req,
    shell: &Shell,
    a: &AssignmentLaunchArgs<'_>,
) -> Result<Result<AssignmentLaunch, Response>, Fallback> {
    assignment_launch_inner(req, shell, a, TagFrame::Borderless).await
}

pub async fn assignment_launch_inner(
    req: &page::Req,
    shell: &Shell,
    a: &AssignmentLaunchArgs<'_>,
    frame: TagFrame<'_>,
) -> Result<Result<AssignmentLaunch, Response>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let Some(tag) = db::find_assignment_external_tool_tag(pool, a.assignment_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    if tag.content_type.as_deref() == Some("Lti::MessageHandler") {
        let handler = tag.content_id.ok_or(Fallback::NOT_FOUND)?;
        let module = req.params.get("module_item_id")
            .map(|id| format!("module_item_id={}&", cgi_escape(id))).unwrap_or_default();
        return Ok(Err(crate::redirect::found(&format!(
            "{}/courses/{}/lti/basic_lti_launch_request/{handler}?{module}resource_link_fragment=ContentTag%3A{}",
            req.base_url(), a.course_id, tag.id
        ))));
    }
    let url = tag.url.unwrap_or_default();
    let new_tab = db::content_tag_new_tab(pool, tag.id).await?;
    let tag = TagLaunch {
        course_id: a.course_id,
        tag_id: tag.id,
        url: &url,
        content_id: tag.content_id,
        new_tab,
        title: a.title,
        tab: if req.params.get("module_item_id").is_some_and(|id| !id.trim().is_empty()) { "modules" } else { "assignments" },
    };
    let frame = match frame {
        TagFrame::Framed => {
            let display = req.params.get("display").filter(|d| !d.trim().is_empty());
            let quiz_module = a.quiz_lti && display.is_none()
                && (tag.tab == "modules" || canvas_db::lti13_launch::assignment_first_module_tag_id(pool, a.assignment_id).await?.is_some());
            TagFrame::Display(if quiz_module { Some("in_nav_context") } else { display })
        }
        other => other,
    };
    tag_launch_inner(req, shell, &tag, Some(a), frame).await
}

/// A content tag `content_tag_redirect` launches: an assignment's tool tag,
/// or a `ContextExternalTool` module item.
pub struct TagLaunch<'a> {
    pub course_id: i64,
    pub tag_id: i64,
    pub url: &'a str,
    pub content_id: Option<i64>,
    pub new_tab: bool,
    /// `@resource_title`
    pub title: &'a str,
    /// `success_url`'s page: `assignments` or `modules`
    pub tab: &'a str,
}

/// `content_tag_redirect`'s LTI 1.1 launch for `tag`; with an assignment,
/// `generate_post_payload_for_assignment`, else `generate_post_payload`.
pub async fn tag_launch(
    req: &page::Req,
    shell: &Shell,
    tag: &TagLaunch<'_>,
    assignment: Option<&AssignmentLaunchArgs<'_>>,
    frame: TagFrame<'_>,
) -> Result<Result<AssignmentLaunch, Response>, Fallback> {
    tag_launch_inner(req, shell, tag, assignment, frame).await
}

pub async fn tag_launch_inner(
    req: &page::Req,
    shell: &Shell,
    tag: &TagLaunch<'_>,
    assignment: Option<&AssignmentLaunchArgs<'_>>,
    frame: TagFrame<'_>,
) -> Result<Result<AssignmentLaunch, Response>, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let (url, new_tab) = (tag.url.to_string(), tag.new_tab);
    let Some(course) = db::find_course(pool, tag.course_id).await? else {
        return Err(Fallback::NOT_FOUND);
    };
    let chain = db::account_chain(pool, course.account_id).await?;
    let account_ids: Vec<i64> = chain.iter().map(|x| x.id).collect();
    let tools = launch_candidates(pool, Some(course.id), &account_ids).await?;
    // `ToolFinder.from_content_tag`: a 1.1 tool never short-circuits, so
    // the tag's url is matched with its content as the preferred tool
    let Some(tool) = find_tool_from_url(&tools, &url, tag.content_id) else {
        let msg = crate::i18n::t(&shell.locale, "application.errors.invalid_external_tool", "Couldn't find valid settings for this link", &[]);
        let suffix = if assignment.is_some() { "" } else { "/modules" };
        let to = format!("{}/courses/{}{suffix}", req.base_url(), crate::shard::to_param(course.id));
        return crate::routes::auth::session_cookie::flash_redirect(&req.ctx, &to, "error", &msg, true).map(Err);
    };
    if tool.tool_id.as_deref() == Some("Quizzes 2")
        && page_flag_enabled(req, shell, canvas_db::feature_flags::ContextRef::Course(course.id), "new_quizzes_native_experience").await?
    {
        let a = assignment.ok_or(Fallback::NOT_FOUND)?;
        let mut to = format!("{}/courses/{}/assignments/{}/launch", req.base_url(), course.id, a.assignment_id);
        let query = req.params.to_query(&[]);
        if !query.is_empty() {
            to.push('?');
            to.push_str(&query);
        }
        return Ok(Err(crate::redirect::found(&to)));
    }
    if tool.lti_version == "1.3" {
        return lti13_tag_launch(req, shell, &course, &tool, tag, assignment, frame).await.map(Ok);
    }
    let settings = parse_settings(tool.settings.as_deref())?;
    let tz_iana = preflight_custom_fields_ctx(&req.ctx, &settings, None, true).await?;
    let root = canvas_db::feature_flags::ContextRef::Account(shell.root.id);
    let me = shell.user.id;
    let module_item = if let Some(a) = assignment.filter(|_| tool.workflow_state == "public") {
        let id = match req.params.get("module_item_id") {
            Some(raw) => Some(api::find::find_id(raw)?.ok_or(Fallback::NOT_FOUND)?),
            None => canvas_db::lti13_launch::assignment_first_module_tag_id(pool, a.assignment_id).await?,
        };
        match id {
            Some(id) => {
                let row = canvas_db::modules_rows::content_tags_by_ids(pool, &[id]).await?
                    .into_iter().find(|t| t.context_id == course.id && t.context_type == "Course"
                        && t.tag_type.as_deref() == Some("context_module") && !t.deleted())
                    .ok_or(Fallback::NOT_FOUND)?;
                Some((id, row.context_module_id))
            }
            None => Some((tag.tag_id, None)),
        }
    } else {
        None
    };
    let shard = canvas_db::default_shard_id(pool).await?;
    let key = req
        .ctx
        .app
        .encryption_keys.current();
    let base_url = req.base_url();
    let context_id = match course.lti_context_id.clone() {
        Some(id) => id,
        None => {
            let computed = hmac_sha1_hex(&format!("course_{}", canvas_db::shards::global_id(shard, course.id)), key);
            db::set_course_lti_context_id(pool, course.id, &computed, req.ctx.clock.now_naive()).await?;
            computed
        }
    };
    // `opaque_identifier_for(@tag)`: content tags have no `lti_context_id`
    let resource_link_id = hmac_sha1_hex(&format!("content_tag_{}", canvas_core::id::GlobalId(tag.tag_id).local()), key);
    let success_url = format!("{base_url}/courses/{}/{}", course.id, tag.tab);
    let quiz_return_url = assignment.filter(|a| a.quiz_lti).and_then(|a| a.quiz_return_url.clone());
    let return_url = if new_tab {
        success_url.clone()
    } else if let Some(url) = quiz_return_url {
        url
    } else {
        format!("{base_url}/courses/{}/external_content/success/external_tool_redirect", crate::shard::to_param(course.id))
    };
    let shape = LaunchShape {
        resource_link_id: &resource_link_id,
        resource_link_title: tag.title,
        resource_type: None,
    };
    let mut params =
        lti1_html_params(&LaunchReq { assignment_id: assignment.map(|a| a.assignment_id), tag_id: Some(tag.tag_id), ..LaunchReq::unselected(req, shell) }, LtiContext::Course(&course), &tool, &settings, &url, &context_id, &return_url, &shape, shard, &tz_iana).await?;

    if let Some(a) = assignment {
        // `ToolLaunch#for_assignment!`
        let learner = params
            .get("roles")
            .is_some_and(|r| r.split(',').any(|x| x == "Learner" || x == "urn:lti:role:ims/lis/Learner"));
        if learner {
            let sourcedid = if page_flag_enabled(req, shell, root, "encrypted_sourcedids").await? {
                encrypted_sourcedid(req, tool.id, course.id, a.assignment_id, me)?
            } else {
                let payload = sourcedid_payload(shard, tool.id, course.id, a.assignment_id, me);
                let sig = hmac_sha1_hex(&payload, key);
                format!("{payload}-{sig}")
            };
            params.insert("lis_result_sourcedid".into(), sourcedid);
        }
        if let Some((item, module)) = module_item {
            params.insert("custom_canvas_assignment_id".into(), a.assignment_id.to_string());
            params.insert("custom_canvas_module_item_id".into(), item.to_string());
            params.insert("custom_canvas_module_id".into(), module.map(|id| id.to_string()).unwrap_or_else(|| "$Canvas.module.id".into()));
        }
        params.insert(
            "lis_outcome_service_url".into(),
            format!("{base_url}/api/lti/v1/tools/{}/grade_passback", crate::shard::to_param(tool.id)),
        );
        params.insert(
            "ext_ims_lis_basic_outcome_url".into(),
            format!("{base_url}/api/lti/v1/tools/{}/ext_grade_passback", crate::shard::to_param(tool.id)),
        );
        // `LtiAssignmentCreator::SUBMISSION_TYPES_MAP`
        let return_types: Vec<&str> = a
            .submission_types
            .split(',')
            .flat_map(|t| match t.trim() {
                "online_upload" => &["file"][..],
                "online_url" | "basic_lti_launch" => &["url"][..],
                "external_tool" => &["url", "text"][..],
                _ => &[][..],
            })
            .copied()
            .collect();
        params.insert("ext_outcome_data_values_accepted".into(), return_types.join(","));
        for k in [
            "ext_outcome_result_total_score_accepted",
            "ext_outcome_submission_submitted_at_accepted",
            "ext_outcome_submission_needs_additional_review_accepted",
            "ext_outcome_submission_prioritize_non_tool_grade_accepted",
        ] {
            params.insert(k.into(), "true".into());
        }
        params.insert(
            "ext_outcomes_tool_placement_url".into(),
            format!("{base_url}/api/lti/v1/turnitin/outcomes_placement/{}", tool.id),
        );
        params.insert("custom_canvas_assignment_title".into(), a.title.to_string());
        // `$Canvas.assignment.pointsPossible`: `round_if_whole`, or the literal when nil
        let points = match a.points_possible {
            Some(p) if p.is_finite() && p.trunc() == p => format!("{}", p as i64),
            Some(p) => format!("{p:?}"),
            None => "$Canvas.assignment.pointsPossible".into(),
        };
        params.insert("custom_canvas_assignment_points_possible".into(), points);
        if let Some(lcid) = a.lti_context_id.filter(|s| !s.is_empty()) {
            params.insert("ext_lti_assignment_id".into(), lcid.to_string());
        }
    }

    let disable_post_only = page_flag_enabled(req, shell, root, "disable_lti_post_only").await?
        || settings.get("oauth_compliant").and_then(Value::as_bool).unwrap_or(false);
    let now = req.ctx.clock.now().timestamp();
    let nonce = random_hex(24);
    let signed = sign_lti1_post_params(params, &url, &tool.consumer_key, &tool.shared_secret, disable_post_only, now, &nonce)
        .ok_or_else(|| invalid_launch_url(&url))?;
    let url = if !disable_post_only && settings.get("post_only").is_some_and(|v| !v.is_null() && *v != Value::Bool(false)) {
        url.split('?').next().unwrap_or(&url).to_owned()
    } else {
        url
    };

    tag_form(req, shell, tag, &tool, &settings, success_url, &url, oauth_body_order(&signed), frame).await.map(Ok)
}

pub fn encrypted_sourcedid(req: &page::Req, tool: i64, course: i64, assignment: i64, user: i64) -> Result<String, Fallback> {
    let creds = crate::inst_access::credentials_section("lti", req.ctx.app.test_mode);
    let secret = |name: &str| creds.as_ref().and_then(|c| c[name].as_str())
        .and_then(|v| STANDARD.decode(v.trim()).ok());
    let invalid = || Fallback::raised("CanvasSecurity::InvalidJwtKey", "CanvasSecurity::InvalidJwtKey".into());
    let signing = secret("signing_secret").ok_or_else(invalid)?;
    let encryption: [u8; 32] = secret("encryption_secret").and_then(|s| s.try_into().ok()).ok_or_else(invalid)?;
    let payload = json!({
        "iss": "Canvas", "aud": ["Instructure"], "iat": req.ctx.clock.now().timestamp(),
        "tool_id": tool, "course_id": course, "assignment_id": assignment, "user_id": user
    });
    let env = req.ctx.app.test_mode.then_some("test");
    Ok(page::services_jwt::encode_services_jwt(&payload, &signing, &encryption, env))
}

pub fn invalid_launch_url(url: &str) -> Fallback {
    Fallback::raised("Lti::Errors::InvalidLaunchUrlError",
        format!("Invalid launch url: {url} caused by bad URI (is not URI?): {url:?}"))
}

pub async fn tag_form<'a>(
    req: &page::Req,
    shell: &Shell,
    tag: &TagLaunch<'_>,
    tool: &ExternalToolRow,
    settings: &Map<String, Value>,
    success_url: String,
    url: &str,
    ordered: impl IntoIterator<Item = (&'a str, &'a str)>,
    frame: TagFrame<'_>,
) -> Result<AssignmentLaunch, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let new_tab = tag.new_tab;
    let tool_form_id = (u32::from_str_radix(&random_hex(4), 16).unwrap_or(0) % 1000).to_string();
    let analytics_id = tool
        .tool_id
        .clone()
        .unwrap_or_else(|| host_of_url(&url).unwrap_or_else(|| "unknown".into()));
    // `external_tool_redirect_display_type`, then `Lti::AppUtil.display_template`
    let display_type = match frame {
        TagFrame::Framed => "default".to_string(),
        TagFrame::Borderless => "borderless".to_string(),
        TagFrame::Display(param) => param
            .filter(|d| !d.trim().is_empty())
            .map(str::to_string)
            .or_else(|| {
                settings
                    .get("assignment_selection")
                    .and_then(|p| p.get("display_type"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_default(),
    };
    let display_type = if TOOL_DISPLAY_TYPES.contains(&display_type.as_str()) { display_type } else { "default".into() };
    let launch_type_attr = if new_tab {
        "window"
    } else if display_type == "borderless" {
        "self"
    } else {
        ""
    };
    // The assignment and module views append their own rubric and
    // sequence footer after the iframe in both layouts; `in_rce_launch`
    // renders the iframe alone.
    let html = render_launch_iframe_inner(
        &url,
        ordered,
        Some(&tool_form_id),
        &random_uuid_v4(),
        launch_type_attr,
        &analytics_id,
        &path_of_url(&url),
        "tool_launch",
        tag.title,
        "100%",
        "100%",
        display_type != "in_rce",
        &shell.locale,
    );
    let delay_key = format!("interop_8200_delay_form_submit_{}", shell.global_id(shell.root.id));
    let form_submit_delay = canvas_db::settings::get(pool, &delay_key).await?.filter(|s| !s.is_empty());
    Ok(AssignmentLaunch {
        tool_id: tool.id,
        tool_name: tool.name.clone(),
        selection_width: settings.get("selection_width").cloned().unwrap_or(Value::Null),
        selection_height: settings.get("selection_height").cloned().unwrap_or(Value::Null),
        new_tab,
        success_url,
        tool_form_id,
        form_submit_delay,
        html,
        display_type,
    })
}

/// [`tag_launch`] for a 1.3 tool: `generate_post_payload_for_assignment`'s
/// login-initiation form in the same iframe page.
pub async fn lti13_tag_launch(
    req: &page::Req,
    shell: &Shell,
    course: &db::CourseRow,
    tool: &ExternalToolRow,
    tag: &TagLaunch<'_>,
    assignment: Option<&AssignmentLaunchArgs<'_>>,
    frame: TagFrame<'_>,
) -> Result<AssignmentLaunch, Fallback> {
    let pool = req.ctx.app.db.default_pool();
    let settings = parse_settings(tool.settings.as_deref())?;
    let base_url = req.base_url();
    let success_url = format!("{base_url}/courses/{}/{}", course.id, tag.tab);
    let return_url = if tag.new_tab {
        success_url.clone()
    } else if let Some(url) = assignment.filter(|a| a.quiz_lti).and_then(|a| a.quiz_return_url.clone()) {
        url
    } else {
        format!("{base_url}/courses/{}/external_content/success/external_tool_redirect", crate::shard::to_param(course.id))
    };
    // a module item: `tag.migrate_to_1_3_if_needed!(@tool)`, then the
    // tag's `associated_asset_lti_resource_link`
    let mut migrated = false;
    let (resource_link, link_tag_title) = match assignment {
        Some(_) => (None, None),
        None => {
            let mut found = canvas_db::lti13_launch::tag_resource_link(pool, tag.tag_id).await?;
            let has_1_1_id = found.as_ref().is_some_and(|(l, _)| l.lti_1_1_id.as_deref().is_some_and(|s| !s.is_empty()));
            if !has_1_1_id {
                let content_13 = match tag.content_id {
                    Some(id) => canvas_db::lti13_launch::tool_lti_version(pool, id).await?.as_deref() == Some("1.3"),
                    None => false,
                };
                if !content_13 {
                    let code = hmac_sha1_hex(&format!("content_tag_{}", canvas_core::id::GlobalId(tag.tag_id).local()),
                        req.ctx.app.encryption_keys.current());
                    canvas_db::lti_gates_rows::migrate_module_launch(
                        pool, tag.tag_id, tool.id, &code, req.ctx.clock.now_naive(),
                    ).await?;
                    migrated = true;
                    found = canvas_db::lti13_launch::tag_resource_link(pool, tag.tag_id).await.map_err(Fallback::after_write)?;
                }
            }
            match found {
                Some((link, title)) => (Some(link), title),
                None => (None, None),
            }
        }
    };
    let spec = resource_link::CourseLaunch {
        student: None,
        parent_frame_context: None,
        placement: None,
        target_link_uri: tag.url.to_string(),
        return_url: &return_url,
        tag_id: Some(tag.tag_id),
        assignment,
        resource_link,
        link_tag_title,
    };
    let form = resource_link::course_login(req, shell, course, tool, &settings, spec).await
        .map_err(|err| if migrated { Fallback::after_write(err) } else { err })?;
    tag_form(req, shell, tag, tool, &settings, success_url, &form.action,
        form.params.iter().map(|(k, v)| (k.as_str(), v.as_str())), frame).await
}

pub struct ComputedLtiRoles {
    pub roles: String,
    pub ext_roles: String,
    pub enrollment_state: Option<String>,
}

/// Ports `Lti::SubstitutionsHelper#current_lis_roles` (`roles`) and `#all_roles("lis1")` (`ext_roles`)
/// from `lib/lti/substitutions_helper.rb`.
pub async fn compute_lti_roles(
    pool: &canvas_db::PgPool,
    user_id: i64,
    course_id: Option<i64>,
    context_account_id: i64,
    root_account_id: i64,
) -> Result<ComputedLtiRoles, Fallback> {
    let chain = db::account_chain(pool, context_account_id).await?;
    let chain_ids: Vec<i64> = chain.iter().map(|a| a.id).collect();
    let facts = db::user_lti_role_facts(pool, user_id, course_id, &chain_ids, root_account_id).await?;

    // 1. `current_lis_roles` (`Lti::LtiUserCreator::ENROLLMENT_MAP`)
    let mut lis_roles: Vec<&'static str> = Vec::new();
    let push_uniq = |vec: &mut Vec<&'static str>, val: &'static str| {
        if !vec.contains(&val) {
            vec.push(val);
        }
    };
    for etype in &facts.course_enrollment_types {
        if let Some(mapped) = match etype.as_str() {
            "StudentEnrollment" | "StudentViewEnrollment" => Some("Learner"),
            "TeacherEnrollment" => Some("Instructor"),
            "TaEnrollment" => Some("urn:lti:role:ims/lis/TeachingAssistant"),
            "DesignerEnrollment" => Some("ContentDeveloper"),
            "ObserverEnrollment" => Some("urn:lti:instrole:ims/lis/Observer,urn:lti:role:ims/lis/Mentor"),
            _ => None,
        } {
            push_uniq(&mut lis_roles, mapped);
        }
    }
    if facts.has_context_account_admin {
        push_uniq(&mut lis_roles, "urn:lti:instrole:ims/lis/Administrator");
    }
    if facts.is_site_admin {
        push_uniq(&mut lis_roles, "urn:lti:sysrole:ims/lis/SysAdmin");
    }
    let roles = if lis_roles.is_empty() {
        "urn:lti:sysrole:ims/lis/None".to_string()
    } else {
        lis_roles.join(",")
    };

    // 2. `all_roles("lis1")` (`Lti::SubstitutionsHelper::LIS_ROLE_MAP`)
    let mut all: Vec<&'static str> = Vec::new();
    for etype in &facts.course_enrollment_types {
        if let Some(mapped) = match etype.as_str() {
            "StudentEnrollment" | "StudentViewEnrollment" => Some("urn:lti:role:ims/lis/Learner"),
            "TeacherEnrollment" => Some("urn:lti:role:ims/lis/Instructor"),
            "TaEnrollment" => Some("urn:lti:role:ims/lis/TeachingAssistant"),
            "DesignerEnrollment" => Some("urn:lti:role:ims/lis/ContentDeveloper"),
            "ObserverEnrollment" => {
                Some("urn:lti:role:ims/lis/Learner/NonCreditLearner,urn:lti:role:ims/lis/Mentor")
            }
            _ => None,
        } {
            all.push(mapped);
        }
    }
    // Institution roles (`user.roles(root_account, true)`)
    all.push("urn:lti:sysrole:ims/lis/User");
    let has_student = facts
        .root_active_enrollment_types
        .iter()
        .any(|t| t == "StudentEnrollment" || t == "StudentViewEnrollment");
    let has_observer = facts
        .root_active_enrollment_types
        .iter()
        .any(|t| t == "ObserverEnrollment");
    let has_teacher = facts
        .root_active_enrollment_types
        .iter()
        .any(|t| t == "TeacherEnrollment" || t == "TaEnrollment" || t == "DesignerEnrollment");
    if has_student {
        all.push("urn:lti:instrole:ims/lis/Student");
    }
    if has_observer {
        all.push("urn:lti:role:ims/lis/Learner/NonCreditLearner,urn:lti:role:ims/lis/Mentor");
    }
    if has_teacher {
        all.push("urn:lti:instrole:ims/lis/Instructor");
    }
    if facts.has_root_account_admin {
        all.push("urn:lti:instrole:ims/lis/Administrator");
    }
    if facts.is_site_admin {
        all.push("urn:lti:sysrole:ims/lis/SysAdmin");
    }
    all.sort_unstable();
    all.dedup();
    let ext_roles = all.join(",");

    let enrollment_state = if course_id.is_some() {
        if facts.course_enrollment_types.is_empty() {
            Some(String::new())
        } else {
            Some("active".to_string())
        }
    } else {
        None
    };

    Ok(ComputedLtiRoles {
        roles,
        ext_roles,
        enrollment_state,
    })
}

pub fn host_of_url(raw: &str) -> Option<String> {
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))?;
    let authority = rest.split('/').next()?;
    let host = authority.split(':').next()?;
    (!host.is_empty()).then(|| host.to_string())
}

pub fn path_of_url(raw: &str) -> String {
    let rest = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .unwrap_or(raw);
    match rest.find('/') {
        Some(idx) => {
            let p = rest[idx..].split('?').next().unwrap_or("/");
            if p.is_empty() { "/".into() } else { p.to_string() }
        }
        None => "/".into(),
    }
}

pub async fn assignment_allowed(
    ctx: &crate::ctx::Ctx, site_admin: i64, course_id: i64, assignment_id: i64, me: i64, submit: bool,
) -> Result<bool, Fallback> {
    use canvas_policy::coursework_facts::{CourseworkScope, load as load_coursework};
    use canvas_policy::enrollment_facts::{GroupScope, load_groups};
    use canvas_policy::ids::{AccountId, CourseId, UserId};
    let pool = ctx.app.db.default_pool();
    let now = ctx.clock.now_naive();
    let fenv = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(site_admin),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let gscope = GroupScope {
        users: vec![UserId(me)],
        accounts: vec![AccountId(site_admin), AccountId(ctx.domain_root_account.id)],
        courses: vec![CourseId(course_id)],
        ..Default::default()
    };
    let mut facts = load_groups(pool, &gscope).await?;
    load_coursework(pool, &mut facts, &CourseworkScope { assignments: vec![assignment_id], ..Default::default() }).await?;
    let mut pflags = crate::policy_flags::PolicyFlags::new(&ctx.app.flags);
    Ok(pflags
        .settle(&fenv, |features| {
            let p = canvas_policy::Policy::new(&facts, features, now);
            facts.coursework.assignments.get(&assignment_id).is_some_and(|a| {
                p.grants(a, Some(UserId(me)), "read") && (!submit || p.grants(a, Some(UserId(me)), "submit"))
            })
        })
        .await?)
}

pub async fn page_flag_enabled(
    req: &page::Req,
    shell: &Shell,
    target_ref: canvas_db::feature_flags::ContextRef,
    flag: &str,
) -> Result<bool, Fallback> {
    let fenv = canvas_flags::Env {
        pool: req.ctx.app.db.default_pool(),
        registry: &req.ctx.app.flags,
        site_admin_id: Some(shell.site_admin),
        domain_root_account_id: Some(shell.root.id),
        local: req.ctx.app.test_mode,
    };
    let Some(t) = canvas_flags::Target::load(&fenv, target_ref)
        .await
        .map_err(crate::api::raised::db_err)?
    else {
        return Ok(false);
    };
    fenv.feature_enabled(&t, flag)
        .await
        .map_err(crate::api::raised::db_err)
}

#[allow(clippy::too_many_arguments)]
pub fn render_launch_iframe_inner<K: AsRef<str>, V: AsRef<str>>(
    resource_url: &str,
    params: impl IntoIterator<Item = (K, V)>,
    tool_form_id: Option<&str>,
    post_message_token: &str,
    launch_type_attr: &str,
    analytics_id: &str,
    resource_path: &str,
    message_type: &str,
    label: &str,
    selection_width: &str,
    selection_height: &str,
    include_insecure_notice: bool,
    locale: &str,
) -> String {
    // Lti::Launch#analytics_message_type uses the actual form field
    // when the adapter has not supplied an explicit analytics type.
    let params: Vec<_> = params.into_iter().collect();
    let message_type = if message_type == "tool_launch" {
        params.iter().find(|(k, _)| k.as_ref() == "lti_message_type")
            .map(|(_,v)| v.as_ref()).filter(|s| !matches!(*s, "basic-lti-launch-request" | "ToolProxyUpdateRequest"))
            .unwrap_or(message_type)
    } else {
        message_type
    };
    let mut html = String::with_capacity(4096);
    if include_insecure_notice && resource_url.starts_with("http://") {
        html.push_str(&format!(
            r#"<div class="alert alert-error" id="insecure_content_msg">
    <p>{insecure}</p>
    <p id="load_failure" class="hide">{failure}</p>
</div>
"#,
            insecure = esc(&crate::i18n::t_inferred(locale, "You are trying to launch insecure content from within a secure site (canvas).  Some web browsers may prevent this content from loading.", &[])),
            failure = esc(&crate::i18n::t_inferred(locale, "It looks like your content might not load.  You can use this button to try launching it in a new tab.", &[])),
        ));
    }
    let full_height = selection_height == "100%";
    let custom_cls = if full_height { "" } else { "custom_height" };
    let height_attr = if full_height {
        ""
    } else {
        " data-height_overridden=\"true\""
    };
    let (target_name, form_id) = match tool_form_id {
        Some(fid) => (format!("tool_content_{fid}"), format!("tool_form_{fid}")),
        None => ("tool_content".to_string(), "tool_form".to_string()),
    };
    html.push_str(&format!(
        r#"<div class="tool_content_wrapper {cls}" data-tool-wrapper-id="{pmt}"{hattr} >
  <form action="{action}" class="hide" method="POST" target="{target}" id="{fid}" data-tool-launch-type="{ltype}" data-tool-id="{aid}" data-tool-path="{rpath}" data-message-type="{mtype}">
"#,
        cls = custom_cls,
        pmt = esc(post_message_token),
        hattr = height_attr,
        action = esc(resource_url),
        target = esc(&target_name),
        fid = esc(&form_id),
        ltype = esc(launch_type_attr),
        aid = esc(analytics_id),
        rpath = esc(resource_path),
        mtype = esc(message_type),
    ));
    for (k, v) in params {
        let (k, v) = (k.as_ref(), v.as_ref());
        html.push_str(&format!(
            "      <input type=\"hidden\" name=\"{}\" id=\"{}\" value=\"{}\" autocomplete=\"off\" />\n",
            esc(k),
            esc(k),
            esc(v),
        ));
    }
    html.push_str(&format!(
        r#"  <div style="margin-bottom: 20px;">
      <div class="load_tab">
          {new_tab}
          <div style="margin: 10px 0;">
              <button class="btn" type="submit" data-expired_message="{new_tab_expired}">
                  {load_tool_new_tab_button}
              </button>
          </div>
      </div>
      <div class="tab_loaded" style="display: none;">
          {new_tab_loaded}
      </div>
  </div>
  </form>
"#,
        new_tab = esc(&crate::i18n::t(locale, "lti.launch_iframe.new_tab", "This tool needs to be loaded in a new browser window", &[])),
        new_tab_expired = esc(&crate::i18n::t(locale, "lti.launch_iframe.new_tab_expired", "The session for this tool has expired. Please reload the page to access the tool again", &[])),
        load_tool_new_tab_button = esc(&crate::i18n::t(locale, "lti.launch_iframe.load_tool_new_tab_button", "Load %{tool} in a new window", &[("tool", label)])),
        new_tab_loaded = esc(&crate::i18n::t(locale, "lti.launch_iframe.new_tab_loaded", "This tool was successfully loaded in a new browser window. Reload the page to access the tool again.", &[])),
    ));
    if launch_type_attr != "window" {
        html.push_str(&format!(
            r#"  <iframe src="about:blank" name="{target}" id="{target}" class="tool_launch" allowfullscreen="allowfullscreen" webkitallowfullscreen="true" mozallowfullscreen="true" tabindex="0" title="{title}" style="height:{h};width:{w};" allow="{allow}" data-lti-launch="true"></iframe>
"#,
            target = esc(&target_name),
            title = esc(label),
            h = esc(selection_height),
            w = esc(selection_width),
            allow = IFRAME_ALLOWANCES,
        ));
    }
    html.push_str("</div>\n");
    html
}

pub async fn account_flag_enabled(ctx: &crate::ctx::Ctx, account_id: i64, flag: &str) -> Result<bool, Fallback> {
    let pool = ctx.app.db.default_pool();
    let site_admin = Some(crate::site_admin::id(ctx).await?);
    let fenv = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: site_admin,
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let target = canvas_flags::Target::account(&fenv, account_id).await?;
    Ok(fenv.feature_enabled(&target, flag).await?)
}

/// `User#avatar_url` (no args: size=50, avatar_setting="enabled", use_fallback=true).
pub fn lti_user_avatar_url(
    user_id: i64,
    avatar_image_url: Option<&str>,
    avatar_image_source: Option<&str>,
    email: Option<&str>,
    host: &str,
    file_association_access: bool,
) -> String {
    let fallback = format!("http://{host}/images/messages/avatar-50.png");
    if let Some(url) = avatar_image_url.filter(|u| !u.is_empty()) {
        if file_association_access
            && matches!(avatar_image_source, Some("attachment" | "external"))
        {
            if let Some(rewritten) = avatar_location_url(url, user_id) {
                return rewritten;
            }
        }
        return url.to_string();
    }
    if avatar_image_source == Some("no_pic") {
        return fallback;
    }
    if avatar_image_source == Some("gravatar") {
        if let Some(em) = email {
            let digest = super::crypto::md5_digest(em.as_bytes());
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            let esc_fb = cgi_escape(&fallback);
            return format!("https://secure.gravatar.com/avatar/{hex}?s=50&d={esc_fb}");
        }
    }
    fallback
}

pub fn avatar_location_url(url: &str, user_id: i64) -> Option<String> {
    let (without_frag, frag) = match url.split_once('#') {
        Some((a, b)) => (a, Some(b)),
        None => (url, None),
    };
    let (base, query) = match without_frag.split_once('?') {
        Some((a, b)) => (a, Some(b)),
        None => (without_frag, None),
    };
    let path = if let Some((_, rest)) = base.split_once("://") {
        match rest.find('/') {
            Some(i) => &rest[i..],
            None => "",
        }
    } else {
        base
    };
    let is_id = |s: &str| {
        !s.is_empty()
            && match s.split_once('~') {
                Some((a, b)) => {
                    !a.is_empty()
                        && !b.is_empty()
                        && a.bytes().all(|c| c.is_ascii_digit())
                        && b.bytes().all(|c| c.is_ascii_digit())
                }
                None => s.bytes().all(|c| c.is_ascii_digit()),
            }
    };
    let matched = path
        .rsplit_once("/images/thumbnails/")
        .is_some_and(|(_, tail)| is_id(tail))
        || path
            .strip_suffix("/download")
            .and_then(|p| p.rsplit_once("/files/"))
            .is_some_and(|(_, tail)| is_id(tail));
    if !matched {
        return None;
    }
    let mut out = base.to_string();
    out.push('?');
    if let Some(q) = query.filter(|q| !q.is_empty()) {
        out.push_str(q);
        out.push('&');
    }
    out.push_str(&format!("location=avatar_{user_id}"));
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    Some(out)
}

/// `Schemas::Lti::PublicJwk.simple_validation_errors(jwk)`.
pub fn public_jwk_validation_errors(jwk: &Map<String, Value>) -> Vec<String> {
    let mut errs = Vec::new();
    let missing: Vec<&str> = ["kty", "e", "n", "kid", "alg", "use"]
        .into_iter()
        .filter(|k| !jwk.contains_key(*k))
        .collect();
    if !missing.is_empty() {
        errs.push(format!(
            "The following fields are required: object at root is missing required properties: {}",
            missing.join(", ")
        ));
    }
    let fmt_val = |v: &Value| -> String {
        match v {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        }
    };
    for (k, expected) in [("kty", Some("RSA")), ("alg", Some("RS256")), ("e", None), ("n", None), ("kid", None), ("use", None)] {
        let Some(v) = jwk.get(k) else { continue };
        let schema_str = match expected {
            Some(c) => format!(r#"{{"type" => "string", "const" => "{c}"}}"#),
            None => r#"{"type" => "string"}"#.to_string(),
        };
        let ok = match (v.as_str(), expected) {
            (Some(s), Some(c)) => s == c,
            (Some(_), None) => true,
            _ => false,
        };
        if !ok {
            errs.push(format!("{} /{k}. Schema: {schema_str}", fmt_val(v)));
        }
    }
    errs
}

/// PNS has a user and a course but no controller or current login.
pub async fn notice_fields(
    pool: &canvas_db::PgPool, tool: &ExternalToolRow, course: &db::CourseRow,
    user_id: i64, shard: i64, host: &str, extra: Option<&str>,
    claims: &mut Map<String, Value>,
) -> Result<(), Fallback> {
    let user = canvas_db::lti13_launch::user(pool, user_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let vars = variables::Vars13::launch(
        user_id, user.name.as_deref(), user.sortable_name.as_deref(),
        Some((course.id, &course.name, course.course_code.as_deref())),
        &course.name, course.account_id, course.root_account_id, shard, host,
    );
    let settings = parse_settings(tool.settings.as_deref())?;
    let mut custom = deep_linking::custom_claim(&settings, None, &vars)?;
    if let Some(extra) = extra.and_then(|s| serde_json::from_str::<Map<String,Value>>(s).ok()) {
        for (k, v) in extra { custom.insert(k, vars.expand(&v)?); }
    }
    claims.insert(format!("{}custom", eula::CLAIM), Value::Object(custom));
    if let Some(key) = tool.developer_key_id {
        let scopes = canvas_db::lti13_launch::developer_key_scopes(pool, key).await?;
        let services = resource_link::service_scopes(scopes.as_deref())?;
        let mut fields = Map::new();
        services.service_claims(&mut fields, host, course.id);
        claims.extend(fields.into_iter().filter(|(k, _)| k.ends_with("/endpoint")));
    }
    Ok(())
}
