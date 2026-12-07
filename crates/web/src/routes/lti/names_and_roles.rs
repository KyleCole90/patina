//! `Lti::IMS::NamesAndRolesController#course_index` (LTI Advantage Names
//! and Roles Provisioning): the Advantage checks, then
//! `CourseMembershipsProvider` paging users and `NamesAndRolesSerializer`.
//! `rlid` and `role` filters fall back (the `rlid` member carries a launch
//! message); so do groups, which the Advantage checks don't model.

use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use canvas_db::{lti13_launch, lti_ags as rows};
use serde_json::{Map, Value, json};

use super::advantage::{self, all_of};
use super::crypto::hmac_sha1_hex;
use canvas_core::id::IDS_PER_SHARD;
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

/// `LIS_V2_LTI_ADVANTAGE_ROLE_MAP[enrollment.class]`
fn roles(kind: &str) -> Result<&'static [&'static str], Fallback> {
    Ok(match kind {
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
        _ => return Err(Fallback("NRPS unknown enrollment type")),
    })
}

async fn action(call: &ServiceCall, raw_course_id: &str, host: &str) -> Result<Response, Fallback> {
    let adv = match advantage::authorize(call, raw_course_id, all_of(&[NRPS])).await? {
        Ok(a) => a,
        Err(res) => return Ok(res),
    };
    if call.params.get("rlid").is_some_and(|s| !s.trim().is_empty()) {
        return Err(Fallback("NRPS rlid filter (launch messages)"));
    }
    if call.params.get("role").is_some_and(|s| !s.trim().is_empty()) {
        return Err(Fallback("NRPS role filter"));
    }
    let pool = &call.pool;
    let course = &adv.course;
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
    let user_ids = rows::nrps_user_ids(pool, course.id).await?;
    let Some(mut page) = Page::from_params(&link_params, user_ids.len()) else {
        return Err(Fallback("NRPS invalid page"));
    };
    page.per_page = per_page;
    let ids = page.slice(&user_ids).to_vec();
    let enrollments = rows::nrps_enrollments(pool, course.id, &ids).await?;
    let users = rows::nrps_users(pool, &ids).await?;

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
        if public && (u.avatar_image_url.is_some() || u.avatar_image_source.as_deref() == Some("gravatar")) {
            return Err(Fallback("NRPS member avatar"));
        }
        if include_name && lti13_launch::has_sis_pseudonym(pool, uid).await? {
            return Err(Fallback("NRPS member SIS sourcedid"));
        }
        let mut role_list: Vec<&str> = Vec::new();
        for (_, kind) in enrollments.iter().filter(|(id, _)| *id == uid) {
            for r in roles(kind)? {
                if !role_list.contains(r) {
                    role_list.push(r);
                }
            }
        }
        let mut m = Map::new();
        m.insert("status".into(), json!("Active"));
        if include_name {
            m.insert("name".into(), json!(u.name));
        }
        if public {
            m.insert("picture".into(), json!(format!("http://{host}/images/messages/avatar-50.png")));
        }
        if include_name {
            let (first, last, _) = canvas_serializers::user::name_parts(u.sortable_name.as_deref(), true);
            m.insert("given_name".into(), json!(first.unwrap_or_default()));
            m.insert("family_name".into(), json!(last.unwrap_or_default()));
        }
        if include_email {
            if let Some(e) = lti13_launch::email(pool, uid).await? {
                m.insert("email".into(), json!(e));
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
        if u.lti_context_id.is_none() {
            unsaved.push((members.len(), uid));
        }
        members.push(Value::Object(m));
    }

    // `request.url` with the root account's domain (the default host) as host
    let url = format!("{}://{}{}", call.scheme, host, call.full_url.split_once(&call.host_with_port).map_or("", |(_, rest)| rest));
    let base = format!("{}/api/lti/courses/{}/names_and_roles", call.origin, course.id);
    // `origin` is a `to_str` header (visible ASCII, ims_services.rs:183) and
    // `link_header` CGI-escapes every param, so the value is always valid
    let link = HeaderValue::from_str(&page.link_header(&base, &link_params)).expect("an ASCII Link header");

    // `Lti::V1p1::Asset.opaque_identifier_for`: the context id first, then
    // each member's, saved when unset
    let key = call.app.encryption_keys.current();
    let shard = canvas_db::default_shard_id(pool).await?;
    let now = call.clock.now_naive();
    let course_opaque = match &course.lti_context_id {
        Some(id) => id.clone(),
        None => {
            let id = hmac_sha1_hex(&format!("course_{}", shard * IDS_PER_SHARD + course.id), key);
            canvas_db::lti_rows::set_course_lti_context_id(pool, course.id, &id, now).await?;
            id
        }
    };
    for (i, uid) in unsaved {
        let id = hmac_sha1_hex(&format!("user_{}", shard * IDS_PER_SHARD + uid), key);
        canvas_db::lti_rows::set_user_lti_context_id(pool, uid, &id, now).await?;
        members[i]["lti11_legacy_user_id"] = json!(id);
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
