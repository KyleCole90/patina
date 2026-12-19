//! `Lti::IMS::NamesAndRolesController#course_index` (LTI Advantage Names
//! and Roles Provisioning): the Advantage checks, then
//! `CourseMembershipsProvider` paging users and `NamesAndRolesSerializer`.
//! Both providers support role and assignment filters and launch messages.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::{lti13_launch, lti_ags as rows};
use serde_json::{Map, Value, json};

use super::advantage::{self, all_of};
use super::crypto::hmac_sha1_hex;
use super::ags_line_items::{cache_headers, default_host, json_with};
use super::ims_services::{ServiceCall, serve_lti_service};
use crate::AppState;
use crate::api::{Fallback, Page, paginate::ruby_to_i};

const NRPS: &str = "https://purl.imsglobal.org/spec/lti-nrps/scope/contextmembership.readonly";
const MIME_TYPE: &str = "application/vnd.ims.lti-nrps.v2.membershipcontainer+json; charset=utf-8";
const MAX_PAGE_SIZE: i64 = 50;

pub async fn course_index(State(app): State<AppState>, Path(course_id): Path<String>, req: Request) -> Response {
    let host = default_host(&app, &req);
    cache_headers(serve_lti_service(app, req, move |call| async move { action(&call, &course_id, &host).await }).await)
}

pub async fn group_index(State(app): State<AppState>, Path(group_id): Path<String>, req: Request) -> Response {
    let host = default_host(&app, &req);
    cache_headers(serve_lti_service(app, req, move |call| async move { group_action(&call, &group_id, &host).await }).await)
}

/// `LIS_V2_LTI_ADVANTAGE_ROLE_MAP[enrollment.class]`
fn roles(kind: &str) -> &'static [&'static str] {
    match kind {
        "StudentEnrollment" => &["http://purl.imsglobal.org/vocab/lis/v2/membership#Learner"],
        "TeacherEnrollment" => &["http://purl.imsglobal.org/vocab/lis/v2/membership#Instructor"],
        "TaEnrollment" => &[
            "http://purl.imsglobal.org/vocab/lis/v2/membership/Instructor#TeachingAssistant",
            "http://purl.imsglobal.org/vocab/lis/v2/membership#Instructor",
        ],
        "DesignerEnrollment" => &["http://purl.imsglobal.org/vocab/lis/v2/membership#ContentDeveloper"],
        "ObserverEnrollment" => &["http://purl.imsglobal.org/vocab/lis/v2/membership#Mentor"],
        "StudentViewEnrollment" => &[
            "http://purl.imsglobal.org/vocab/lis/v2/membership#Learner",
            "http://purl.imsglobal.org/vocab/lti/system/person#TestUser",
        ],
        _ => &[],
    }
}

fn course_role_enrollment_types(role: &str) -> &'static [&'static str] {
    match role {
        "http://purl.imsglobal.org/vocab/lis/v2/membership#Learner" => &["StudentEnrollment", "StudentViewEnrollment"],
        "http://purl.imsglobal.org/vocab/lis/v2/membership#Instructor" => &["TaEnrollment", "TeacherEnrollment"],
        "http://purl.imsglobal.org/vocab/lis/v2/membership/Instructor#TeachingAssistant" => &["TaEnrollment"],
        "http://purl.imsglobal.org/vocab/lis/v2/membership#ContentDeveloper" => &["DesignerEnrollment"],
        "http://purl.imsglobal.org/vocab/lis/v2/membership#Mentor" => &["ObserverEnrollment"],
        "http://purl.imsglobal.org/vocab/lti/system/person#TestUser" => &["StudentViewEnrollment"],
        _ => &[],
    }
}

/// Both providers validate links before pagination or member serialization.
struct LinkFilter {
    assignment: Option<i64>,
    custom: Map<String, Value>,
}

struct InvalidLink {
    message: String,
    api_message: &'static str,
}

impl InvalidLink {
    async fn render(self, call: &ServiceCall) -> Result<Response, Fallback> {
        let class = "Lti::IMS::AdvantageErrors::InvalidResourceLinkIdFilter";
        if crate::dynamic_settings::rails_env(call.app.test_mode) != "production" {
            let message = if self.message.is_empty() { class } else { &self.message };
            advantage::log_exception(&call.pool, class, message, call.clock.now_naive()).await?;
        }
        Ok(advantage::render_error(StatusCode::BAD_REQUEST, "bad_request", self.api_message))
    }
}

fn invalid_link(message: &str, api_message: &'static str) -> Result<Result<Option<LinkFilter>, InvalidLink>, Fallback> {
    Ok(Err(InvalidLink { message: message.into(), api_message }))
}

async fn link_filter(
    call: &ServiceCall,
    course: Option<&canvas_db::lti_rows::CourseRow>,
    tool: &canvas_db::lti_rows::ExternalToolRow,
    shard: i64,
) -> Result<Result<Option<LinkFilter>, InvalidLink>, Fallback> {
    let Some(rlid) = call.params.get("rlid").filter(|s| !s.trim().is_empty()) else {
        return Ok(Ok(None));
    };
    let course = course.ok_or_else(|| Fallback::nil_method("lti_context_id"))?;
    let opaque = course.lti_context_id.clone().unwrap_or_else(||
        hmac_sha1_hex(&format!("course_{}", canvas_db::shards::global_id(shard, course.id)), call.app.encryption_keys.current()));
    let mut filter = LinkFilter { assignment: None, custom: Map::new() };
    if opaque == rlid {
        return Ok(Ok(Some(filter)));
    }
    let Some(uuid) = super::launches::canonical_uuid(rlid) else {
        return invalid_link("", "Invalid 'rlid' parameter");
    };
    let Some(rl) = rows::nrps_resource_link(&call.pool, course.id, &uuid).await? else {
        return invalid_link("", "Invalid 'rlid' parameter");
    };
    use super::tool_finder as finder;
    let contexts = finder::course_contexts(&call.pool, course.id, course.account_id).await?;
    let current_tool = async |url: Option<&str>, preferred: Option<i64>| {
        let mut candidates = finder::potential_matching_tools(&call.pool, &contexts, false, preferred, None).await?;
        candidates.retain(|r| r.tool.lti_version == "1.3" && r.tool.workflow_state != "deleted");
        Ok::<_, Fallback>(match finder::find_matching_tool(url.unwrap_or_default(), &candidates) {
            finder::Match::Tool(t) => Some(t),
            _ => None,
        })
    };
    let current = current_tool(rl.launch_url.as_deref(), Some(rl.context_external_tool_id)).await?;
    if !current.is_some_and(|t| t.id == tool.id || (tool.lti_version == "1.3" && tool.developer_key_id.is_some()
        && t.developer_key_id == tool.developer_key_id && t.root_account_id == tool.root_account_id)) {
        return invalid_link(&format!("Tool does not have access to rlid {rlid}"),
            "Tool does not have access to rlid or rlid does not exist");
    }
    if let Some(id) = rl.assignment_id && !rl.submission_types.as_deref().unwrap_or_default().split(',').any(|s| s == "external_tool") {
        return invalid_link(&format!("Assignment (id: {id}, rlid: {rlid}) is not configured for submissions via external tool"),
            "Requested assignment not configured for external tool launches");
    }
    if rl.tag_id.is_none() {
        return invalid_link(&format!("ContentTag (rlid: {rlid}) not found"), "Requested ResourceLink was not found");
    }
    if rl.tag_type.as_deref() != Some("ContextExternalTool") {
        return invalid_link(&format!("ResourceLink (rlid: {rlid}) needs content tag type 'ContextExternalTool' but found {}", rl.tag_type.as_deref().unwrap_or_default()),
            "Requested ResourceLink has an unexpected content type");
    }
    if rl.tag_tool != Some(tool.id) && !(tool.lti_version == "1.3" && tool.developer_key_id.is_some() &&
        current_tool(rl.tag_url.as_deref(), rl.tag_tool).await?.is_some_and(|t| t.developer_key_id == tool.developer_key_id)) {
        return invalid_link(&format!("ResourceLink (rlid: {rlid}) needs binding to external tool {} but found {}", tool.id, rl.tag_tool.map(|id| id.to_string()).unwrap_or_default()),
            "Requested ResourceLink bound to unexpected external tool");
    }
    filter.assignment = rl.assignment_id;
    if let Some(raw) = rl.custom {
        filter.custom = serde_json::from_str::<Option<Map<String, Value>>>(&raw).map_err(crate::api::raised::db_err)?.unwrap_or_default();
    }
    Ok(Ok(Some(filter)))
}

/// Only the public, i18n, custom and legacy id claims are in the NRPS message.
fn add_message(
    m: &mut Map<String, Value>,
    filter: Option<&LinkFilter>,
    tool: &canvas_db::lti_rows::ExternalToolRow,
    user: &rows::NrpsUser,
    course: Option<&canvas_db::lti_rows::CourseRow>,
    shard: i64,
) -> Result<(), Fallback> {
    let Some(filter) = filter else { return Ok(()) };
    let locale = user.locale.as_deref().unwrap_or("en");
    let custom = super::launches::membership_custom(tool, user, course, shard, &filter.custom, locale)?;
    m.insert("message".into(), json!([{
        "https://purl.imsglobal.org/spec/lti/claim/message_type": "LtiResourceLinkRequest",
        "locale": locale,
        "https://purl.imsglobal.org/spec/lti/claim/custom": custom,
        "https://purl.imsglobal.org/spec/lti/claim/lti11_legacy_user_id": user.lti_context_id,
        "https://purl.imsglobal.org/spec/lti/claim/lti1p1": { "user_id": user.lti_context_id }
    }]));
    Ok(())
}

fn set_opaque(member: &mut Value, id: &str) {
    member["lti11_legacy_user_id"] = json!(id);
    if let Some(messages) = member.get_mut("message") {
        messages[0]["https://purl.imsglobal.org/spec/lti/claim/lti11_legacy_user_id"] = json!(id);
        messages[0]["https://purl.imsglobal.org/spec/lti/claim/lti1p1"]["user_id"] = json!(id);
    }
}

async fn action(call: &ServiceCall, raw_course_id: &str, host: &str) -> Result<Response, Fallback> {
    let adv = match advantage::authorize(call, raw_course_id, all_of(&[NRPS])).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    let pool = &call.pool;
    let course = &adv.course;
    let shard = call.default_shard().await?;
    let filter = match link_filter(call, Some(course), &adv.tool, shard).await? {
        Ok(filter) => filter,
        Err(error) => return error.render(call).await,
    };
    let role_filter = call.params.get("role").map(str::trim).filter(|s| !s.is_empty());
    // `pagination_args`: `limit` overrides `per_page`, both capped at 50;
    // `limit` (and `per_page` when it applies) leave the Link params
    let mut link_params = call.params.clone();
    link_params.remove("limit");
    let limit = call.params.get("limit").map_or(0, ruby_to_i);
    let per_page = if limit > 0 {
        link_params.remove("per_page");
        limit.min(MAX_PAGE_SIZE)
    } else {
        call.params.get("per_page").map_or(MAX_PAGE_SIZE, ruby_to_i).clamp(1, MAX_PAGE_SIZE)
    };
    let types = role_filter.map(course_role_enrollment_types);
    let learners = course_role_enrollment_types("http://purl.imsglobal.org/vocab/lis/v2/membership#Learner");
    let assignment = filter.as_ref().and_then(|f| f.assignment).filter(|_| types.is_none_or(|t| t == learners));
    let mut user_ids = rows::nrps_user_ids(pool, course.id, types, assignment, learners).await?;
    // `order(:id)` / `order(:user_id)` run on the course's shard, over the
    // ids as it stores them
    let home = canvas_core::id::GlobalId(course.id).shard();
    let login = if home != 0 { canvas_db::default_shard_id(pool).await? } else { 0 };
    let stored = |u: i64| if home == 0 { u } else { canvas_db::shards::relative_to(u, login, home).unwrap_or(u) };
    user_ids.sort_by_key(|&u| stored(u));
    let Some(mut page) = Page::from_params(&link_params, user_ids.len()) else {
        return Ok(call.json(
            StatusCode::NOT_FOUND,
            json!({ "errors": [{ "message": "An error occurred.", "error_code": "not_found" }] }),
        ));
    };
    page.per_page = per_page;
    let ids = page.slice(&user_ids).to_vec();
    let mut enrollments = rows::nrps_enrollments(pool, course.id, &ids).await?;
    enrollments.sort_by_key(|(u, _)| stored(*u));
    let users = rows::nrps_users(pool, &ids).await?;
    let file_assoc = advantage::root_flag(call, course.root_account_id, "file_association_access").await?;

    let public = adv.tool.workflow_state == "public";
    let include_name = public || adv.tool.workflow_state == "name_only";
    let include_email = public || adv.tool.workflow_state == "email_only";
    let mut members = Vec::new();
    let mut unsaved: Vec<(usize, i64)> = Vec::new();
    // `group_by(&:user_id)` in enrollment order
    let mut order: Vec<i64> = Vec::new();
    for (uid, _) in &enrollments {
        if !order.contains(uid) {
            order.push(*uid);
        }
    }
    for uid in order {
        let Some(u) = users.iter().find(|u| u.id == uid) else { continue };
        let mut role_list: Vec<&str> = Vec::new();
        for (_, kind) in enrollments.iter().filter(|(id, _)| *id == uid) {
            for r in roles(kind) {
                if !role_list.contains(r) {
                    role_list.push(r);
                }
            }
        }
        let user_email = if public || include_email {
            lti13_launch::email(pool, uid).await?
        } else {
            None
        };
        let mut m = Map::new();
        m.insert("status".into(), json!("Active"));
        if include_name {
            m.insert("name".into(), json!(u.name));
        }
        if public {
            let pic = super::launches::lti_user_avatar_url(
                uid,
                u.avatar_image_url.as_deref(),
                u.avatar_image_source.as_deref(),
                user_email.as_deref(),
                host,
                file_assoc,
            );
            m.insert("picture".into(), json!(pic));
        }
        if include_name {
            let (first, last, _) = canvas_serializers::user::name_parts(u.sortable_name.as_deref(), true);
            m.insert("given_name".into(), json!(first.unwrap_or_default()));
            m.insert("family_name".into(), json!(last.unwrap_or_default()));
        }
        if include_email {
            if let Some(e) = user_email {
                m.insert("email".into(), json!(e));
            }
        }
        if include_name {
            if let Some(sis_uid) = lti13_launch::sis_pseudonym(pool, uid, Some(course.id), course.root_account_id)
                .await?
                .and_then(|sp| sp.sis_user_id)
            {
                m.insert("lis_person_sourcedid".into(), json!(sis_uid));
            }
        }
        let past = canvas_db::lti_rows::find_past_lti_user_id(pool, uid, "Course", course.id).await?;
        if let Some(id) = past.or_else(|| u.lti_id.clone()) {
            m.insert("user_id".into(), json!(id));
        }
        // `opaque_identifier_for(user)` saves a missing id; filled in below,
        // once nothing left can fall back
        m.insert("lti11_legacy_user_id".into(), json!(u.lti_context_id));
        m.insert("roles".into(), json!(role_list));
        add_message(&mut m, filter.as_ref(), &adv.tool, u, Some(course), shard)?;
        if u.lti_context_id.is_none() {
            unsaved.push((members.len(), uid));
        }
        members.push(Value::Object(m));
    }

    // `request.url` with the root account's domain (the default host) as host
    let url = format!("{}://{}{}", call.scheme, host, call.full_url.split_once(&call.host_with_port).map_or("", |(_, rest)| rest));
    let base = format!("{}/api/lti/courses/{}/names_and_roles", call.origin, crate::shard::to_param(course.id));
    // `origin` is a `to_str` header (visible ASCII, ims_services.rs:183) and
    // `link_header` CGI-escapes every param, so the value is always valid
    let link = HeaderValue::from_str(&page.link_header(&base, &link_params)).expect("an ASCII Link header");

    // `Lti::V1p1::Asset.opaque_identifier_for`: the context id first, then
    // each member's, saved when unset
    let key = call.app.encryption_keys.current();
    let now = call.clock.now_naive();
    let course_opaque = match &course.lti_context_id {
        Some(id) => id.clone(),
        None => {
            let id = hmac_sha1_hex(&format!("course_{}", canvas_db::shards::global_id(shard, course.id)), key);
            canvas_db::lti_rows::set_course_lti_context_id(pool, course.id, &id, now).await?;
            id
        }
    };
    for (i, uid) in unsaved {
        let id = hmac_sha1_hex(&format!("user_{}", canvas_db::shards::global_id(shard, uid)), key);
        canvas_db::lti_rows::set_user_lti_context_id(pool, uid, &id, now).await.map_err(Fallback::after_write)?;
        set_opaque(&mut members[i], &id);
    }

    let mut context = Map::new();
    context.insert("id".into(), json!(course_opaque));
    if let Some(l) = &course.course_code {
        context.insert("label".into(), json!(l));
    }
    context.insert("title".into(), json!(course.name));
    let body = json!({ "id": url, "context": context, "members": members });
    let mut res = json_with(StatusCode::OK, &body, MIME_TYPE);
    res.headers_mut().insert(header::LINK, link);
    Ok(res)
}

async fn group_action(call: &ServiceCall, raw_group_id: &str, host: &str) -> Result<Response, Fallback> {
    let pool = &call.pool;
    let key = match advantage::authenticate(call, all_of(&[NRPS])).await? {
        Ok(k) => k,
        Err(res) => return Ok(res),
    };
    let shard = call.default_shard().await?;
    let gid = call.local_id(raw_group_id, shard)?;
    let Some(group) = rows::find_nrps_group(pool, gid).await?.filter(|g| g.workflow_state != "deleted") else {
        return Ok(advantage::not_found());
    };
    let (course, account_id, root_id) = match group.context_type.as_str() {
        "Course" => {
            let Some(c) = canvas_db::lti_rows::find_course(pool, group.context_id).await? else {
                return Ok(advantage::not_found());
            };
            (Some(c.clone()), c.account_id, c.root_account_id)
        }
        "Account" => {
            let Some(a) = canvas_db::lti_rows::find_account(pool, group.context_id).await? else {
                return Ok(advantage::not_found());
            };
            (None, a.id, a.resolved_root_id())
        }
        _ => return Err(Fallback::nil_method("root_account")),
    };
    let course_id_opt = course.as_ref().map(|c| c.id);
    if !advantage::usable_in(call, &key.key, account_id, root_id).await? {
        return Ok(advantage::render_error(StatusCode::UNAUTHORIZED, "unauthorized", "Invalid Developer Key"));
    }
    let tool = match advantage::find_tool(call, key.key.id, course_id_opt, account_id, root_id).await? {
        Ok(t) => t,
        Err(res) => return Ok(res),
    };
    let filter = match link_filter(call, course.as_ref(), &tool, shard).await? {
        Ok(filter) => filter,
        Err(error) => return error.render(call).await,
    };
    let role_filter = call.params.get("role").map(str::trim).filter(|s| !s.is_empty());
    let mut link_params = call.params.clone();
    link_params.remove("limit");
    let limit = call.params.get("limit").map_or(0, ruby_to_i);
    let per_page = if limit > 0 {
        link_params.remove("per_page");
        limit.min(MAX_PAGE_SIZE)
    } else {
        call.params.get("per_page").map_or(MAX_PAGE_SIZE, ruby_to_i).clamp(1, MAX_PAGE_SIZE)
    };
    let mut user_ids = rows::nrps_group_user_ids(pool, group.id, filter.as_ref().and_then(|f| f.assignment)).await?;
    if let Some(role) = role_filter {
        match role {
            "http://purl.imsglobal.org/vocab/lis/v2/membership#Member" => {}
            "http://purl.imsglobal.org/vocab/lis/v2/membership#Manager" => {
                user_ids.retain(|uid| group.leader_id == Some(*uid));
            }
            _ => user_ids.clear(),
        }
    }
    let Some(mut page) = Page::from_params(&link_params, user_ids.len()) else {
        return Ok(call.json(
            StatusCode::NOT_FOUND,
            json!({ "errors": [{ "message": "An error occurred.", "error_code": "not_found" }] }),
        ));
    };
    page.per_page = per_page;
    let ids = page.slice(&user_ids).to_vec();
    let users = rows::nrps_users(pool, &ids).await?;
    let file_assoc = advantage::root_flag(call, root_id, "file_association_access").await?;

    let public = tool.workflow_state == "public";
    let include_name = public || tool.workflow_state == "name_only";
    let include_email = public || tool.workflow_state == "email_only";
    let mut members = Vec::new();
    let mut unsaved: Vec<(usize, i64)> = Vec::new();
    for uid in ids {
        let Some(u) = users.iter().find(|u| u.id == uid) else { continue };
        let role_list: &[&str] = if group.leader_id == Some(uid) {
            &[
                "http://purl.imsglobal.org/vocab/lis/v2/membership#Member",
                "http://purl.imsglobal.org/vocab/lis/v2/membership#Manager",
            ]
        } else {
            &["http://purl.imsglobal.org/vocab/lis/v2/membership#Member"]
        };
        let user_email = if public || include_email {
            lti13_launch::email(pool, uid).await?
        } else {
            None
        };
        let mut m = Map::new();
        m.insert("status".into(), json!("Active"));
        if include_name {
            m.insert("name".into(), json!(u.name));
        }
        if public {
            let pic = super::launches::lti_user_avatar_url(
                uid,
                u.avatar_image_url.as_deref(),
                u.avatar_image_source.as_deref(),
                user_email.as_deref(),
                host,
                file_assoc,
            );
            m.insert("picture".into(), json!(pic));
        }
        if include_name {
            let (first, last, _) = canvas_serializers::user::name_parts(u.sortable_name.as_deref(), true);
            m.insert("given_name".into(), json!(first.unwrap_or_default()));
            m.insert("family_name".into(), json!(last.unwrap_or_default()));
        }
        if include_email {
            if let Some(e) = user_email {
                m.insert("email".into(), json!(e));
            }
        }
        if include_name {
            if let Some(sis_uid) = lti13_launch::sis_pseudonym(pool, uid, course_id_opt, root_id)
                .await?
                .and_then(|sp| sp.sis_user_id)
            {
                m.insert("lis_person_sourcedid".into(), json!(sis_uid));
            }
        }
        let past = canvas_db::lti_rows::find_past_lti_user_id(pool, uid, "Group", group.id).await?;
        if let Some(id) = past.or_else(|| u.lti_id.clone()) {
            m.insert("user_id".into(), json!(id));
        }
        m.insert("lti11_legacy_user_id".into(), json!(u.lti_context_id));
        m.insert("roles".into(), json!(role_list));
        add_message(&mut m, filter.as_ref(), &tool, u, None, shard)?;
        if u.lti_context_id.is_none() {
            unsaved.push((members.len(), uid));
        }
        members.push(Value::Object(m));
    }

    let url = format!("{}://{}{}", call.scheme, host, call.full_url.split_once(&call.host_with_port).map_or("", |(_, rest)| rest));
    let base = format!("{}/api/lti/groups/{}/names_and_roles", call.origin, crate::shard::to_param(group.id));
    let link = HeaderValue::from_str(&page.link_header(&base, &link_params)).expect("an ASCII Link header");

    let enc_key = call.app.encryption_keys.current();
    let now = call.clock.now_naive();
    let group_opaque = match &group.lti_context_id {
        Some(id) => id.clone(),
        None => {
            let id = hmac_sha1_hex(&format!("group_{}", canvas_db::shards::global_id(shard, group.id)), enc_key);
            rows::set_group_lti_context_id(pool, group.id, &id, now).await?;
            id
        }
    };
    for (i, uid) in unsaved {
        let id = hmac_sha1_hex(&format!("user_{}", canvas_db::shards::global_id(shard, uid)), enc_key);
        canvas_db::lti_rows::set_user_lti_context_id(pool, uid, &id, now)
            .await
            .map_err(Fallback::after_write)?;
        set_opaque(&mut members[i], &id);
    }

    let mut context = Map::new();
    context.insert("id".into(), json!(group_opaque));
    context.insert("title".into(), json!(group.name));
    let body = json!({ "id": url, "context": context, "members": members });
    let mut res = json_with(StatusCode::OK, &body, MIME_TYPE);
    res.headers_mut().insert(header::LINK, link);
    Ok(res)
}
