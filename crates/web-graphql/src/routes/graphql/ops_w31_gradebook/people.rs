//! The default gradebook's roster stores: `Gradebook__GetEnrollments`
//! (`Course#enrollmentsConnection`) and `Gradebook__GetUsers`
//! (`Course#usersConnection`).

use std::collections::{HashMap, HashSet};

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::graphql_people as gp;
use canvas_db::graphql_w31_gradebook::{self as db, RosterEnrollment};
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::facts::Settings;
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Value, json};

use super::super::helpers::{
    DEFAULT_MAX_PAGE_SIZE, EnrollmentVisibility, encode_cursor, iso8601, opt_iso8601, paginate_connection, parse_relay_or_legacy_id, var_i64,
    var_str,
};
use super::super::ops_grading::json_f64;
use super::super::ops_people::resolve_avatar_url;
use super::super::raised::db_err;
use super::super::variables::required_variable;
use super::super::{GqlRequest, Outcome, flag_env};
use super::gradebook::{bad_cursor, page_info, readable_course};
use super::answer;
use super::scheme::Scheme;
use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

const STUDENT_TYPES: &[&str] = &["StudentEnrollment", "StudentViewEnrollment"];
const STATES: &[&str] = &["active", "completed", "inactive", "invited"];

/// The course rights the roster fields read.
#[derive(Default)]
struct Rights {
    roster: bool,
    read_roster: bool,
    admin: bool,
    grades: bool,
    read_reports: bool,
    email: bool,
    sis: bool,
    logins: bool,
}

/// `$userIds`, legacy or relay ids; `None` when absent or empty
/// (`filter[:user_ids].present?`).
fn user_ids(req: &GqlRequest) -> Option<Vec<i64>> {
    let ids: Vec<i64> = match req.variables.get("userIds") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => parse_relay_or_legacy_id(s, "User").ok(),
                Value::Number(n) => n.as_i64(),
                _ => None,
            })
            .collect(),
        _ => return None,
    };
    (!ids.is_empty()).then_some(ids)
}

async fn rights(req: &GqlRequest, course_id: i64, groups: &[i64]) -> Result<(Rights, HashSet<i64>), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let root = req.call.ctx.domain_root_account.id;
    let me = UserId(req.user_id);
    let facts = load_groups(
        pool,
        &GroupScope {
            users: vec![me],
            courses: vec![CourseId(course_id)],
            accounts: vec![AccountId(root)],
            groups: groups.to_vec(),
            ..Default::default()
        },
    )
    .await
    .map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let now = req.call.ctx.clock.now_naive();
    PolicyFlags::new(&req.call.ctx.app.flags)
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let u = Some(me);
            let readable_groups = groups
                .iter()
                .copied()
                .filter(|g| facts.group_facts.groups.get(g).is_some_and(|g| p.grants(g, u, "read")))
                .collect();
            let Some(c) = facts.courses.get(&CourseId(course_id)) else {
                return (Rights::default(), readable_groups);
            };
            let any = |rights: &[&str]| rights.iter().any(|r| p.grants(c, u, r));
            let root_any =
                |rights: &[&str]| facts.accounts.get(&AccountId(root)).is_some_and(|a| rights.iter().any(|r| p.grants(a, u, r)));
            let rights = Rights {
                roster: any(&["read_roster", "view_all_grades", "manage_grades"]),
                read_roster: any(&["read_roster"]),
                admin: any(&["read_as_admin", "view_all_grades", "manage_grades", "manage_students", "allow_course_admin_actions"]),
                grades: any(&["manage_grades", "view_all_grades"]),
                read_reports: any(&["read_reports"]),
                email: root_any(&["read_email_addresses"]) || any(&["read_email_addresses"]),
                sis: root_any(&["read_sis", "manage_sis"]) || any(&["read_sis", "manage_sis"]),
                logins: any(&["view_user_logins"]),
            };
            (rights, readable_groups)
        })
        .await
        .map_err(db_err)
}

/// `Gradebook__GetEnrollments`: the course's visible student enrollments
/// with their course grades, 100 a page.
pub(super) async fn enrollments(req: &GqlRequest) -> Outcome {
    let (course, _) = match readable_course(req).await? {
        Ok(found) => found,
        Err(out) => return out,
    };
    let (rights, _) = rights(req, course.id, &[]).await?;
    if !rights.roster {
        return answer(req, json!({"course": {"__typename": "Course", "enrollmentsConnection": null}}), None);
    }
    if let Some(errors) = bad_cursor(req, &["course", "enrollmentsConnection", "pageInfo", "hasNextPage"]) {
        return answer(req, json!({"course": null}), Some(errors));
    }
    let pool = req.call.ctx.app.db.default_pool();
    let vis = EnrollmentVisibility::load(pool, course.id, req.user_id, rights.read_roster, rights.admin).await?;
    let filter_ids = user_ids(req);
    let mut rows = db::roster_enrollments(pool, course.id, STUDENT_TYPES, STATES, filter_ids.as_deref())
        .await
        .map_err(db_err)?;
    rows.retain(|e| vis.admits(e.course_section_id, &e.kind, e.limit_privileges_to_course_section, e.user_id));
    let mut page = paginate_connection(&rows, Some(100), var_str(&req.variables, "after"), None, None, DEFAULT_MAX_PAGE_SIZE);
    // Rails reads the page unordered, so its plan decides the order: ask with its SQL
    if let Some(&(start, _)) = page.edges.first() {
        let order = db::rails_enrollment_page(
            pool,
            course.id,
            !vis.sees_student_view(),
            STATES,
            filter_ids.as_deref(),
            STUDENT_TYPES,
            100,
            start - 1,
        )
        .await
        .map_err(db_err)?;
        let by_id: HashMap<i64, &RosterEnrollment> = rows.iter().map(|e| (e.id, e)).collect();
        page.edges = order
            .into_iter()
            .filter_map(|(id, ..)| by_id.get(&id).copied())
            .enumerate()
            .map(|(i, e)| (start + i, e))
            .collect();
        page.start_cursor = page.edges.first().map(|(i, _)| encode_cursor(*i));
        page.end_cursor = page.edges.last().map(|(i, _)| encode_cursor(*i));
    }

    let ids: Vec<i64> = page.edges.iter().map(|(_, e)| e.id).collect();
    let scores = db::enrollment_scores(pool, &ids).await.map_err(db_err)?;
    let scheme = Scheme::load(pool, course.id, course.account_id, &course.workflow_state).await?;
    let hide_final = Settings::parse(course.settings.as_deref()).truthy("hide_final_grades");
    let origin = &req.call.origin;
    let nodes: Vec<Value> = page
        .edges
        .iter()
        .map(|(_, e)| {
            // `Score#grants_right?(viewer, :read)`; observers never reach here
            let can_read = rights.grades || (e.user_id == req.user_id && !hide_final);
            let grades = can_read.then(|| {
                let s = scores.iter().find(|s| s.enrollment_id == e.id && s.course_score);
                let pick = |f: fn(&db::EnrollmentScore) -> Option<f64>| s.and_then(f);
                let (cur, fin) = (pick(|s| s.current_score), pick(|s| s.final_score));
                let (ucur, ufin) = (pick(|s| s.unposted_current_score), pick(|s| s.unposted_final_score));
                json!({"__typename": "Grades",
                    "currentScore": json_f64(cur), "currentGrade": scheme.grade(cur),
                    "finalScore": json_f64(fin), "finalGrade": scheme.grade(fin),
                    "unpostedCurrentScore": json_f64(ucur), "unpostedCurrentGrade": scheme.grade(ucur),
                    "unpostedFinalScore": json_f64(ufin), "unpostedFinalGrade": scheme.grade(ufin),
                    "htmlUrl": format!("{origin}/courses/{}/grades/{}", course.id, e.user_id)})
            });
            enrollment_node(req, &course, &rights, e, grades)
        })
        .collect();
    answer(
        req,
        json!({"course": {"__typename": "Course", "enrollmentsConnection": {
            "__typename": "EnrollmentConnection", "pageInfo": page_info(&page), "nodes": nodes}}}),
        None,
    )
}

fn enrollment_node(
    req: &GqlRequest,
    course: &canvas_db::graphql_rows::CourseRow,
    rights: &Rights,
    e: &RosterEnrollment,
    grades: Option<Value>,
) -> Value {
    let deleted = course.workflow_state == "deleted" || e.section_state.as_deref() == Some("deleted");
    json!({"__typename": "Enrollment", "_id": e.id.to_string(),
        "courseSectionId": e.course_section_id.to_string(),
        "createdAt": iso8601(e.created_at), "updatedAt": iso8601(e.updated_at),
        "startAt": opt_iso8601(e.start_at), "endAt": opt_iso8601(e.end_at),
        "enrollmentState": if deleted { "deleted" } else { e.workflow_state.as_str() },
        "state": e.workflow_state,
        "htmlUrl": format!("{}/courses/{}/users/{}", req.call.origin, course.id, e.user_id),
        "lastActivityAt": if e.user_id == req.user_id || rights.read_reports { opt_iso8601(e.last_activity_at) } else { Value::Null },
        "limitPrivilegesToCourseSection": e.limit_privileges_to_course_section,
        // `EnrollmentType#sis_section_id` returns the `nil` after its `if`
        "sisSectionId": null,
        "type": e.kind,
        "userId": e.user_id.to_string(),
        "associatedUser": e.associated_user_id.map(|id| json!({"__typename": "User", "_id": id.to_string()})),
        "course": {"__typename": "Course", "_id": course.id.to_string()},
        "grades": grades,
        "role": {"__typename": "EnrollmentRole", "_id": e.role_id.to_string(), "name": e.role_name}})
}

/// `Gradebook__GetUsers`: `UserSearch.scope_for(course, viewer,
/// enrollment_state:, enrollment_type:)` in sortable-name order.
pub(super) async fn users(req: &GqlRequest) -> Outcome {
    let (course, _) = match readable_course(req).await? {
        Ok(found) => found,
        Err(out) => return out,
    };
    let Some(first) = var_i64(&req.variables, "first") else {
        return required_variable(req, "first");
    };
    let filter_ids = user_ids(req);
    let pool = req.call.ctx.app.db.default_pool();
    let (rights, _) = rights(req, course.id, &[]).await?;
    let only_me = filter_ids.as_deref() == Some(&[req.user_id][..]);
    if !rights.roster && !only_me {
        return answer(req, json!({"course": {"__typename": "Course", "usersConnection": null}}), None);
    }
    if let Some(errors) = bad_cursor(req, &["course", "usersConnection", "pageInfo", "hasNextPage"]) {
        return answer(req, json!({"course": null}), Some(errors));
    }
    // `users_visible_to(include_priors: true, enrollment_state:)`
    let vis = EnrollmentVisibility::load(pool, course.id, req.user_id, rights.read_roster, rights.admin).await?;
    let mut ids: Vec<i64> = db::roster_enrollments(pool, course.id, STUDENT_TYPES, STATES, filter_ids.as_deref())
        .await
        .map_err(db_err)?
        .into_iter()
        .filter(|e| vis.internal_admits(e.course_section_id, &e.kind, e.user_id))
        .map(|e| e.user_id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let users = db::roster_users(pool, &ids).await.map_err(db_err)?;
    let page = paginate_connection(&users, Some(first), var_str(&req.variables, "after"), None, None, DEFAULT_MAX_PAGE_SIZE);
    let shown: Vec<&db::RosterUser> = page.edges.iter().map(|(_, u)| *u).collect();
    let shown_ids: Vec<i64> = shown.iter().map(|u| u.id).collect();

    let memberships = db::group_memberships(pool, &shown_ids, &["accepted", "invited", "rejected", "requested"], &["available"], &[course.id])
        .await
        .map_err(db_err)?;
    let mut group_ids: Vec<i64> = memberships.iter().map(|m| m.1).collect();
    group_ids.sort_unstable();
    group_ids.dedup();
    let (rights, readable_groups) = if group_ids.is_empty() { (rights, HashSet::new()) } else { self::rights(req, course.id, &group_ids).await? };
    let root = req.call.ctx.domain_root_account.id;
    let pseudonyms: HashMap<i64, db::ImplicitPseudonym> = if rights.sis || rights.logins {
        db::implicit_pseudonyms(pool, root, &shown_ids).await.map_err(db_err)?.into_iter().map(|p| (p.user_id, p)).collect()
    } else {
        HashMap::new()
    };
    let emails = if rights.email { gp::primary_emails_for_users(pool, &shown_ids).await.map_err(db_err)? } else { HashMap::new() };
    let avatars = avatar_urls(req, &shown).await?;

    let mut nodes = Vec::with_capacity(shown.len());
    for u in shown {
        let ps = pseudonyms.get(&u.id);
        let (first_name, last_name, _) = canvas_serializers::user::name_parts(u.sortable_name.as_deref(), true);
        let groups: Vec<Value> = memberships
            .iter()
            .filter(|m| m.0 == u.id && readable_groups.contains(&m.1))
            .map(|m| json!({"__typename": "GroupMembership", "group": {"__typename": "Group", "_id": m.1.to_string(), "nonCollaborative": m.2}}))
            .collect();
        nodes.push(json!({"__typename": "User", "_id": u.id.to_string(),
            "avatarUrl": avatars.get(&u.id).cloned().flatten(),
            "createdAt": iso8601(u.created_at),
            "email": if rights.email { emails.get(&u.id).cloned() } else { None },
            "firstName": first_name.unwrap_or_default(),
            "lastName": last_name.unwrap_or_default(),
            "name": u.name,
            "shortName": u.short_name.clone().or_else(|| u.name.clone()),
            "sortableName": u.sortable_name,
            "sisId": if rights.sis { ps.and_then(|p| p.sis_user_id.clone()) } else { None },
            "integrationId": if rights.sis { ps.and_then(|p| p.integration_id.clone()) } else { None },
            "loginId": if rights.logins { ps.map(|p| p.unique_id.clone()) } else { None },
            "groupMemberships": groups}));
    }
    answer(
        req,
        json!({"course": {"__typename": "Course", "usersConnection": {
            "__typename": "UserConnection", "pageInfo": page_info(&page), "nodes": nodes}}}),
        None,
    )
}

/// `AvatarHelper.avatar_url_for_user(user, request, root_account:,
/// use_fallback: false)` for each of `users`.
pub(crate) async fn avatar_urls(req: &GqlRequest, users: &[&db::RosterUser]) -> Result<HashMap<i64, Option<String>>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let root = req.call.ctx.domain_root_account.id;
    let layout = canvas_db::accounts::layout(pool, root).await.map_err(db_err)?;
    // `service_enabled?(:avatars)`, which reads `+avatars` as on
    let allowed = canvas_serializers::submissions_ext::avatars_service_enabled(
        layout.as_ref().and_then(|a| a.allowed_services.as_deref()),
    );
    let mut out = HashMap::new();
    if !allowed {
        return Ok(out);
    }
    let setting = layout
        .as_ref()
        .and_then(|a| a.settings.as_deref())
        .and_then(|s| yaml::decode(s).ok())
        .and_then(|v: YVal| v.get("avatars").and_then(YVal::as_str).map(str::to_string))
        .unwrap_or_else(|| "enabled".to_string());
    let ids: Vec<i64> = users.iter().map(|u| u.id).collect();
    let emails = gp::primary_emails_for_users(pool, &ids).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let roots = gp::associated_root_accounts_for_users(pool, &ids).await.map_err(db_err)?;
    let mut root_flags: HashMap<i64, bool> = HashMap::new();
    for u in users {
        let mut file_assoc = false;
        for r in roots.get(&u.id).map(Vec::as_slice).unwrap_or_default() {
            let on = match root_flags.get(r) {
                Some(&on) => on,
                None => {
                    let target = canvas_flags::Target::account(&env, *r).await.map_err(db_err)?;
                    let on = env.feature_enabled(&target, "file_association_access").await.map_err(db_err)?;
                    root_flags.insert(*r, on);
                    on
                }
            };
            if on {
                file_assoc = true;
                break;
            }
        }
        let url = resolve_avatar_url(
            req,
            u.id,
            u.avatar_image_url.as_deref(),
            u.avatar_image_source.as_deref(),
            u.avatar_state.as_deref(),
            true,
            &setting,
            false,
            emails.get(&u.id).map(String::as_str),
            file_assoc,
        )
        .await?;
        out.insert(u.id, url);
    }
    Ok(out)
}
