//! The legacy LIS membership page for a course or group, including the
//! course-group collator and the OAuth-only tool access path.
use axum::extract::{Path, Request, State};
use axum::response::Response;
use canvas_core::id::IDS_PER_SHARD;
use canvas_db::{groups_collab_store as groups, lti_ags as rows, lti_rows as db, serializer_rows as roster};
use serde_json::json;
use canvas_policy::enrollment_facts::GroupScope;
use canvas_policy::ids::{CourseId, UserId};
use crate::routes::courses::Perm;

use super::super::{Env, Outcome, crypto, ims_services, lti_apps, path_id};
use super::{head_unauthorized, param};
use crate::AppState;
use crate::api::{self, ApiError, Fallback, paginate};

const GROUP: &str = "urn:lti:context-type:ims/lis/Group";
const CONTAINER: &str = "http://purl.imsglobal.org/ctx/lis/v2/MembershipContainer";

enum Subject {
    Course(db::CourseRow),
    Group(db::GroupRow),
}

impl Subject {
    fn id(&self) -> i64 {
        match self { Self::Course(c) => c.id, Self::Group(g) => g.id }
    }
    fn db_type(&self) -> &'static str {
        match self { Self::Course(_) => "Course", Self::Group(_) => "Group" }
    }
    fn root_account_id(&self) -> i64 {
        match self { Self::Course(c) => c.root_account_id, Self::Group(g) => g.root_account_id }
    }
}

pub async fn membership_service(State(app): State<AppState>, Path(p): Path<Vec<(String, String)>>, req: Request) -> Response {
    let course = param(&p, "course_id");
    let group = param(&p, "group_id");
    let auth = req.headers().get("authorization").and_then(|h| h.to_str().ok()).unwrap_or_default().to_owned();
    let path = req.uri().path_and_query().map(|p| p.as_str()).unwrap_or_default().to_owned();
    api::serve(app, req, move |call| async move {
        let e = Env::new(&call).await?;
        let context = if let Some(raw) = course {
            let Some(id) = api::find::course_id(&call, path_id(&raw)?).await? else {
                return e.render(ApiError::NotFound);
            };
            let Some(c) = db::find_course(e.pool, id).await?.filter(|c| c.workflow_state != "deleted") else {
                return e.render(ApiError::NotFound);
            };
            Subject::Course(c)
        } else {
            let Some(id) = api::find::group_id(&call.ctx, path_id(&group.unwrap_or_default())?).await? else {
                return e.render(ApiError::NotFound);
            };
            let Some(g) = db::find_group(e.pool, id).await?.filter(|g| g.workflow_state != "deleted") else {
                return e.render(ApiError::NotFound);
            };
            Subject::Group(g)
        };
        if let Some(me) = e.user_id() {
            let allowed = match &context {
                Subject::Course(c) => e.grants_course(c.id, "read").await?,
                Subject::Group(g) => {
                    let scope = GroupScope { users: vec![UserId(me)], groups: vec![g.id], ..Default::default() };
                    Perm::load(&call, &scope).await?.ask(|p| p.facts.group_facts.groups.get(&g.id)
                        .is_some_and(|group| p.grants(group, Some(UserId(me)), "read"))).await?
                }
            };
            if !allowed {
                return e.render(ApiError::Unauthorized);
            }
        } else if !tool_allowed(&e, &context, &auth, &format!("{}{path}", call.origin)).await? {
            return Ok(head_unauthorized());
        }
        present(&e, &context).await
    }).await
}

async fn tool_allowed(e: &Env<'_>, ctx: &Subject, auth: &str, url: &str) -> Result<bool, Fallback> {
    if !e.account_flag(ctx.root_account_id(), "membership_service_for_lti_tools").await? {
        return Ok(false);
    }
    let Some(oauth) = crypto::parse_oauth_header(auth) else { return Ok(false) };
    let now = e.call.ctx.clock.now().timestamp();
    let key = format!("lti_nonce_{}_{}", oauth.consumer_key, oauth.nonce);
    if !ims_services::check_and_store_nonce_redis(&key, oauth.timestamp, 600, now)? {
        return Ok(false);
    }
    let (course, account) = match ctx {
        Subject::Course(c) => (Some(c.id), c.account_id),
        Subject::Group(g) if g.context_type == "Course" => {
            let Some(c) = db::find_course(e.pool, g.context_id).await? else { return Ok(false) };
            (Some(c.id), c.account_id)
        }
        Subject::Group(g) => (None, g.account_id),
    };
    let accounts: Vec<_> = db::account_chain(e.pool, account).await?.into_iter().map(|a| a.id).collect();
    let mut tools = db::list_active_tools_for_contexts(e.pool, course.as_slice(), &accounts, &[]).await?;
    tools.retain(|t| t.consumer_key == oauth.consumer_key);
    if e.account_flag(ctx.root_account_id(), "lti_registrations_next").await? {
        let paths = lti_apps::context_control_paths(&accounts, course);
        let available = db::context_control_available_deployment_ids(e.pool, &paths).await?;
        tools.retain(|t| t.lti_version == "1.1" || available.contains(&t.id));
    }
    let Some(tool) = tools.first().filter(|t| t.allow_membership_service_access) else { return Ok(false) };
    Ok(crypto::verify_oauth_request("GET", url, auth, None, &[], &tool.shared_secret, now, false).is_ok())
}

/// UserSearch restricts a session user's roster to their visible sections
/// and roles. The tool branch uses current_users in primary-key order.
async fn course_ids(e: &Env<'_>, id: i64, limit: i64, offset: i64) -> Result<Vec<i64>, Fallback> {
    use roster::{Roster, RosterQuery, Visibility};
    let Some(me) = e.user_id() else {
        return Ok(rows::membership_course_ids(e.pool, id, limit, offset).await?);
    };
    let scope = GroupScope { users: vec![UserId(me)], courses: vec![CourseId(id)], ..Default::default() };
    let (read, admin) = Perm::load(e.call, &scope).await?.ask(|p| {
        let Some(c) = p.facts.courses.get(&CourseId(id)) else { return (false, false) };
        let granted = |right: &str| p.grants(c, Some(UserId(me)), right);
        (granted("read_roster"), ["read_as_admin", "view_all_grades", "manage_grades",
            "manage_students", "allow_course_admin_actions"].into_iter().any(granted))
    }).await?;
    let mut vis = roster::visibilities(e.pool, id, me).await?;
    vis.retain(|v| !v.4 || v.5.as_deref() == Some("active"));
    let visibility = if !admin && !read {
        Visibility::Restricted(vis.iter().filter_map(|v| v.3).chain([me]).collect())
    } else if !vis.is_empty() && vis.iter().all(|v| v.1) {
        let ids = vis.iter().map(|v| v.0).collect();
        if admin { Visibility::Sections(ids) } else { Visibility::SectionsLimited(ids) }
    } else if admin {
        Visibility::Full
    } else {
        Visibility::Limited
    };
    let types = ["TeacherEnrollment", "TaEnrollment", "DesignerEnrollment", "ObserverEnrollment", "StudentEnrollment"].map(String::from);
    Ok(roster::roster_page(e.pool, &RosterQuery {
        course_id: id, roster: Roster::Current, visibility: &visibility, states: None,
        types: Some(&types), user_ids: None, limit, offset,
    }).await?)
}

async fn group_ids(e: &Env<'_>, g: &db::GroupRow) -> Result<Vec<i64>, Fallback> {
    let Some(me) = e.user_id() else {
        return Ok(db::group_participating_users(e.pool, g.id).await?.into_iter().map(|u| u.id).collect());
    };
    let course = (g.context_type == "Course").then_some(g.context_id);
    let visible = match course {
        Some(id) if groups::count_active_course_sections(e.pool, id).await? > 1
            && groups::user_has_section_restrictions(e.pool, id, me).await? =>
            Some(groups::get_visible_student_ids_in_course(e.pool, id, me).await?),
        _ => None,
    };
    Ok(groups::list_group_user_ids(e.pool, g.id, course, true, visible.as_deref()).await?)
}

fn course_roles(enrollments: &[(i64, String)], user: i64) -> Vec<&'static str> {
    let mut roles = vec![];
    for (_, kind) in enrollments.iter().filter(|(id, _)| *id == user) {
        let role = match kind.as_str() {
            "TeacherEnrollment" => "urn:lti:role:ims/lis/Instructor",
            "TaEnrollment" => "urn:lti:role:ims/lis/TeachingAssistant",
            "DesignerEnrollment" => "urn:lti:role:ims/lis/ContentDeveloper",
            "StudentEnrollment" => "urn:lti:role:ims/lis/Learner",
            "ObserverEnrollment" => "urn:lti:role:ims/lis/Learner/NonCreditLearner",
            _ => continue,
        };
        if !roles.contains(&role) { roles.push(role); }
    }
    roles
}

async fn present(e: &Env<'_>, ctx: &Subject) -> Outcome {
    let params = &e.call.params;
    let role = params.get("role");
    let page = params.get("page").map_or(1, paginate::ruby_to_i).max(1);
    let per_page = params.get("per_page").map(paginate::ruby_to_i).filter(|&n| n > 0)
        .unwrap_or(paginate::PER_PAGE).min(paginate::MAX_PER_PAGE);
    let offset = (page - 1).saturating_mul(per_page);
    let mut pending = Vec::new();
    let mut opaque = |kind: &'static str, id: i64, value: Option<String>| value.unwrap_or_else(|| {
        let gid = e.shard * IDS_PER_SHARD + id;
        let token = crypto::hmac_sha1_hex(&format!("{kind}_{gid}"), e.call.ctx.app.encryption_keys.current());
        pending.push((kind, id, token.clone()));
        token
    });
    let mut members = Vec::new();
    let (name, context_id, kind, has_next) = match ctx {
        Subject::Course(c) if role.is_some_and(|s| s.contains(GROUP)) => {
            let groups = rows::membership_groups(e.pool, c.id, per_page + 1, offset).await?;
            let next = groups.len() > per_page as usize;
            for group in groups.into_iter().take(per_page as usize) {
                let id = opaque("group", group.id, group.lti_context_id);
                members.push(json!({"@id": null, "status": "Active", "role": [GROUP],
                    "member": {"@id": null, "name": group.name, "@type": "Context", "contextId": id, "membership": null}}));
            }
            (c.name.clone(), opaque("course", c.id, c.lti_context_id.clone()), "courses", next)
        }
        _ => {
            let (name, context_id, kind, mut ids, leader) = match ctx {
                Subject::Course(c) => (c.name.clone(), opaque("course", c.id, c.lti_context_id.clone()), "courses",
                    course_ids(e, c.id, per_page + 1, offset).await?, None),
                Subject::Group(g) => {
                    let group = rows::find_nrps_group(e.pool, g.id).await?.ok_or(Fallback::NOT_FOUND)?;
                    let ids = group_ids(e, g).await?.into_iter().skip(offset as usize).take(per_page as usize + 1).collect();
                    (group.name, opaque("group", g.id, group.lti_context_id), "groups", ids, group.leader_id)
                }
            };
            let next = ids.len() > per_page as usize;
            ids.truncate(per_page as usize);
            let users = rows::nrps_users(e.pool, &ids).await?;
            let pseuds = roster::pseudonyms(e.pool, &ids).await?;
            let enrollments = if let Subject::Course(c) = ctx {
                rows::membership_enrollments(e.pool, c.id, &ids).await?
            } else { Vec::new() };
            for id in ids {
                let Some(user) = users.iter().find(|u| u.id == id) else { continue };
                let roles = match ctx {
                    Subject::Course(_) => course_roles(&enrollments, id),
                    _ if leader == Some(id) => vec!["urn:lti:role:ims/lis/Member", "urn:lti:role:ims/lis/Manager"],
                    _ => vec!["urn:lti:role:ims/lis/Member"],
                };
                let past = db::find_past_lti_id(e.pool, id, ctx.db_type(), ctx.id()).await?;
                let user_id = opaque("user", id, past.or_else(|| user.lti_context_id.clone()));
                let email = canvas_db::lti13_launch::email(e.pool, id).await?;
                let sis = pseuds.iter().find(|p| p.user_id == id && p.workflow_state != "deleted").and_then(|p| p.sis_user_id.as_deref());
                let (first, last, _) = canvas_serializers::user::name_parts(user.sortable_name.as_deref(), true);
                members.push(json!({"@id": null, "status": "Active", "role": roles, "member": {
                    "@id": null, "name": user.name, "img": user.avatar_image_url, "email": email,
                    "familyName": last.unwrap_or_default(), "givenName": first.unwrap_or_default(),
                    "resultSourcedId": null, "sourcedId": sis, "userId": user_id
                }}));
            }
            (name, context_id, kind, next)
        }
    };
    let next = has_next.then(|| {
        let mut query = form_urlencoded::Serializer::new(String::new());
        query.append_pair("page", &page.saturating_add(1).to_string()).append_pair("per_page", &per_page.to_string());
        if let Some(role) = role { query.append_pair("role", role); }
        format!("{}/api/lti/{kind}/{}/membership_service?{}", e.call.origin, ctx.id(), query.finish())
    });
    let now = e.call.ctx.clock.now_naive();
    for (kind, id, token) in pending {
        match kind {
            "course" => db::set_course_lti_context_id(e.pool, id, &token, now).await,
            "group" => rows::set_group_lti_context_id(e.pool, id, &token, now).await,
            _ => db::set_user_lti_context_id(e.pool, id, &token, now).await,
        }.map_err(Fallback::after_write)?;
    }
    Ok(e.call.json(json!({"@id": null, "@type": "Page", "@context": CONTAINER, "differences": null, "nextPage": next,
        "pageOf": {"membershipPredicate": "http://www.w3.org/ns/org#membership", "membershipSubject": {
            "@id": null, "name": name, "@type": "Context", "contextId": context_id, "membership": members
        }, "@id": null, "@context": CONTAINER, "@type": "LISMembershipContainer"}})))
}
