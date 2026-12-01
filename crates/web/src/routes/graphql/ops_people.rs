//! `getCoursePeopleQuery` GraphQL resolver (`ui/features/course_people_new/graphql/Queries.tsx`).

use std::collections::HashMap;
use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::graphql_discussions as gdisc;
use canvas_db::graphql_people as gp;
use canvas_db::graphql_wave10 as gw10;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use serde_json::{Map, Value};

use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

use super::doc::doc_hash;
use super::helpers::{data_response, opt_iso8601_utc, parse_relay_or_legacy_id};
use super::{GqlRequest, Outcome, flag_env};

const DOC_COURSE_PEOPLE_PLAIN: &str = r#"
  query getCoursePeopleQuery(
    $courseId: ID!,
    $searchTerm: String,
    $enrollmentRoleIds: [ID!],
    $sortField: CourseUsersSortFieldType!,
    $sortDirection: CourseUsersSortDirectionType,
    $enrollmentsSortField: EnrollmentsSortFieldType!,
    $enrollmentsSortDirection: EnrollmentsSortDirectionType
  ) {
    course(id: $courseId) {
      usersConnection(
        filter: {
          searchTerm: $searchTerm
          enrollmentRoleIds: $enrollmentRoleIds
          excludeTestStudents: true
        }
        sort: {
          field: $sortField,
          direction: $sortDirection
        }
      ) {
        nodes {
          name
          _id
          sisId
          avatarUrl
          pronouns
          loginId
          enrollments(
            courseId: $courseId,
            excludeConcluded: true,
            sort: {
              field: $enrollmentsSortField,
              direction: $enrollmentsSortDirection
            }
          ) {
            _id
            type
            state
            lastActivityAt
            totalActivityTime
            canBeRemoved
            sisRole
            htmlUrl
            associatedUser {
              _id
              name
            }
            section {
              _id
              name
            }
          }
        }
      }
    }
  }
"#;

const DOC_COURSE_PEOPLE_APOLLO: &str = r#"
  query getCoursePeopleQuery(
    $courseId: ID!,
    $searchTerm: String,
    $enrollmentRoleIds: [ID!],
    $sortField: CourseUsersSortFieldType!,
    $sortDirection: CourseUsersSortDirectionType,
    $enrollmentsSortField: EnrollmentsSortFieldType!,
    $enrollmentsSortDirection: EnrollmentsSortDirectionType
  ) {
    course(id: $courseId) {
      usersConnection(
        filter: {
          searchTerm: $searchTerm
          enrollmentRoleIds: $enrollmentRoleIds
          excludeTestStudents: true
        }
        sort: {
          field: $sortField,
          direction: $sortDirection
        }
      ) {
        nodes {
          name
          _id
          sisId
          avatarUrl
          pronouns
          loginId
          enrollments(
            courseId: $courseId,
            excludeConcluded: true,
            sort: {
              field: $enrollmentsSortField,
              direction: $enrollmentsSortDirection
            }
          ) {
            _id
            type
            state
            lastActivityAt
            totalActivityTime
            canBeRemoved
            sisRole
            htmlUrl
            associatedUser {
              _id
              name
              __typename
            }
            section {
              _id
              name
              __typename
            }
            __typename
          }
          __typename
        }
        __typename
      }
      __typename
    }
  }
"#;

struct Hashes {
    plain: String,
    apollo: String,
}

fn hashes() -> &'static Hashes {
    static H: OnceLock<Hashes> = OnceLock::new();
    H.get_or_init(|| Hashes {
        plain: doc_hash(DOC_COURSE_PEOPLE_PLAIN),
        apollo: doc_hash(DOC_COURSE_PEOPLE_APOLLO),
    })
}

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    if req.op_name != "getCoursePeopleQuery" {
        return None;
    }
    let h = hashes();
    let dh = req.doc_hash.as_str();
    if dh == h.plain {
        Some(get_course_people(req, false).await)
    } else if dh == h.apollo {
        Some(get_course_people(req, true).await)
    } else {
        None
    }
}

fn db_err<E>(_: E) -> Fallback {
    Fallback("graphql: db error")
}

fn typename(map: &mut Map<String, Value>, include: bool, name: &str) {
    if include {
        map.insert("__typename".into(), Value::String(name.into()));
    }
}

fn sis_type_for(kind: &str) -> &'static str {
    match kind {
        "TeacherEnrollment" => "teacher",
        "TaEnrollment" => "ta",
        "DesignerEnrollment" => "designer",
        "StudentEnrollment" => "student",
        "ObserverEnrollment" => "observer",
        _ => "student",
    }
}

async fn get_course_people(req: &GqlRequest, apollo: bool) -> Outcome {
    let vars = &req.variables;
    let raw_cid = match vars.get("courseId") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return Err(Fallback("graphql: getCoursePeopleQuery missing courseId")),
    };
    let Ok(course_id) = parse_relay_or_legacy_id(&raw_cid, "Course") else {
        let mut data = Map::new();
        data.insert("course".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };

    let sort_field = match vars.get("sortField") {
        Some(Value::String(s))
            if matches!(
                s.as_str(),
                "name"
                    | "username"
                    | "sis_id"
                    | "login_id"
                    | "section_name"
                    | "role"
                    | "last_activity_at"
                    | "total_activity_time"
                    | "id"
            ) =>
        {
            s.as_str()
        }
        _ => return Err(Fallback("graphql: getCoursePeopleQuery unsupported sortField")),
    };
    let sort_desc = match vars.get("sortDirection") {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) if s == "asc" => false,
        Some(Value::String(s)) if s == "desc" => true,
        _ => return Err(Fallback("graphql: getCoursePeopleQuery invalid sortDirection")),
    };

    let enr_sort_field = match vars.get("enrollmentsSortField") {
        Some(Value::String(s))
            if matches!(s.as_str(), "role" | "section_name" | "last_activity_at") =>
        {
            s.as_str()
        }
        _ => {
            return Err(Fallback(
                "graphql: getCoursePeopleQuery unsupported enrollmentsSortField",
            ));
        }
    };
    let enr_sort_desc = match vars.get("enrollmentsSortDirection") {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) if s == "asc" => false,
        Some(Value::String(s)) if s == "desc" => true,
        _ => {
            return Err(Fallback(
                "graphql: getCoursePeopleQuery invalid enrollmentsSortDirection",
            ));
        }
    };

    let search_term: Option<&str> = match vars.get("searchTerm") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.chars().count() < 2 {
                // SearchTermHelper.validate_search_term rejects short/special terms -> let Rails validate.
                return Err(Fallback("graphql: getCoursePeopleQuery short searchTerm"));
            } else {
                Some(s.as_str())
            }
        }
        _ => return Err(Fallback("graphql: getCoursePeopleQuery invalid searchTerm")),
    };
    let search_id: Option<i64> = search_term.and_then(|s| {
        if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
            s.parse::<i64>().ok().filter(|&id| id > 0)
        } else {
            None
        }
    });

    let pool = req.call.ctx.app.db.default_pool();

    let role_ids: Option<Vec<i64>> = match vars.get("enrollmentRoleIds") {
        None | Some(Value::Null) => None,
        Some(Value::Array(arr)) if arr.is_empty() => None,
        Some(Value::Array(arr)) => {
            let mut ids = Vec::with_capacity(arr.len());
            for item in arr {
                let id = match item {
                    Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
                        s.parse::<i64>()
                            .map_err(|_| Fallback("graphql: getCoursePeopleQuery bad roleId"))?
                    }
                    Value::Number(n) => n
                        .as_i64()
                        .ok_or(Fallback("graphql: getCoursePeopleQuery bad roleId"))?,
                    _ => return Err(Fallback("graphql: getCoursePeopleQuery bad roleId")),
                };
                ids.push(id);
            }
            let valid = gp::existing_role_ids(pool, &ids).await.map_err(db_err)?;
            Some(valid)
        }
        _ => return Err(Fallback("graphql: getCoursePeopleQuery invalid enrollmentRoleIds")),
    };

    let Some(course) = gdisc::find_course_meta(pool, course_id)
        .await
        .map_err(db_err)?
    else {
        let mut data = Map::new();
        data.insert("course".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    };
    if course.workflow_state == "deleted" {
        let mut data = Map::new();
        data.insert("course".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    }

    // Load policy facts.
    let domain_aid = req.call.ctx.domain_root_account.id;
    let mut acct_ids = vec![AccountId(course.root_account_id)];
    if domain_aid != course.root_account_id {
        acct_ids.push(AccountId(domain_aid));
    }
    if course.account_id != course.root_account_id && course.account_id != domain_aid {
        acct_ids.push(AccountId(course.account_id));
    }
    let scope = GroupScope {
        users: vec![UserId(req.user_id)],
        courses: vec![CourseId(course.id)],
        accounts: acct_ids,
        ..Default::default()
    };
    let facts = load_groups(pool, &scope)
        .await
        .map_err(|_| Fallback("graphql: policy load error"))?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    struct Perms {
        can_read_course: bool,
        can_users_conn: bool,
        has_read_roster: bool,
        has_roster_admin: bool,
        can_read_any_enr: bool,
        can_read_sis: bool,
        can_view_logins: bool,
        can_read_email: bool,
        can_read_reports: bool,
        domain_can_manage_sis: bool,
        acct_allow_course_admin: bool,
        rm_teacher: bool,
        rm_ta: bool,
        rm_designer: bool,
        rm_observer: bool,
        rm_student: bool,
        use_student_view: bool,
    }

    let perms = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let uid = Some(UserId(req.user_id));
            let cf = &facts.courses[&CourseId(course.id)];
            let dom_af = &facts.accounts[&AccountId(domain_aid)];
            let course_af = &facts.accounts[&AccountId(course.account_id)];
            let has_rr = p.grants(cf, uid, "read_roster");
            let has_vag = p.grants(cf, uid, "view_all_grades");
            let has_mg = p.grants(cf, uid, "manage_grades");
            let has_ms = p.grants(cf, uid, "manage_students");
            let has_caa = p.grants(cf, uid, "allow_course_admin_actions");
            let has_raa = p.grants(cf, uid, "read_as_admin");
            Perms {
                can_read_course: p.grants(cf, uid, "read"),
                can_users_conn: has_rr || has_vag || has_mg,
                has_read_roster: has_rr,
                has_roster_admin: has_raa || has_vag || has_mg || has_ms || has_caa,
                can_read_any_enr: has_ms || has_caa || has_rr,
                can_read_sis: p.grants(dom_af, uid, "read_sis")
                    || p.grants(dom_af, uid, "manage_sis")
                    || p.grants(cf, uid, "read_sis")
                    || p.grants(cf, uid, "manage_sis"),
                can_view_logins: p.grants(cf, uid, "view_user_logins"),
                can_read_email: p.grants(cf, uid, "read_email_addresses"),
                can_read_reports: p.grants(cf, uid, "read_reports"),
                domain_can_manage_sis: p.grants(dom_af, uid, "manage_account_settings")
                    || p.grants(dom_af, uid, "manage_sis"),
                acct_allow_course_admin: p.grants(course_af, uid, "allow_course_admin_actions"),
                rm_teacher: p.grants(cf, uid, "remove_teacher_from_course"),
                rm_ta: p.grants(cf, uid, "remove_ta_from_course"),
                rm_designer: p.grants(cf, uid, "remove_designer_from_course"),
                rm_observer: p.grants(cf, uid, "remove_observer_from_course"),
                rm_student: p.grants(cf, uid, "remove_student_from_course"),
                use_student_view: p.grants(cf, uid, "use_student_view"),
            }
        })
        .await
        .map_err(|_| Fallback("graphql: policy eval error"))?;

    if !perms.can_read_course {
        let mut data = Map::new();
        data.insert("course".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    }
    if !perms.can_users_conn {
        let mut cobj = Map::new();
        cobj.insert("usersConnection".into(), Value::Null);
        typename(&mut cobj, apollo, "Course");
        let mut data = Map::new();
        data.insert("course".into(), Value::Object(cobj));
        return Ok(req.call.json(data_response(data)));
    }
    if !perms.can_read_any_enr {
        // Viewer only has view_all_grades/manage_grades without read_roster: per-enrollment
        // visibility check uses students_visible_to/observer_enrollments -> fall back.
        return Err(Fallback("graphql: getCoursePeopleQuery non-roster grader"));
    }

    // Enrollment visibility level (`Course#enrollment_visibility_level_for`).
    let user_enrs = gw10::user_course_enrollment_sections(pool, course.id, req.user_id)
        .await
        .map_err(db_err)?;
    if user_enrs.iter().any(|(_, _, _, is_temp)| *is_temp) {
        return Err(Fallback("graphql: getCoursePeopleQuery temp enrollment"));
    }
    let vis_limited = !user_enrs.is_empty() && user_enrs.iter().all(|(_, lim, _, _)| *lim);
    let vis_sids: Vec<i64> = user_enrs.iter().map(|(sid, _, _, _)| *sid).collect();
    let visibility = if !(perms.has_read_roster || perms.has_roster_admin) {
        return Err(Fallback("graphql: getCoursePeopleQuery restricted visibility"));
    } else if vis_limited {
        if perms.has_roster_admin {
            gp::VisibilityFilter::Sections(&vis_sids)
        } else {
            gp::VisibilityFilter::SectionsLimited(&vis_sids)
        }
    } else if perms.has_roster_admin {
        gp::VisibilityFilter::Full
    } else {
        gp::VisibilityFilter::Limited
    };

    let full_visibility = matches!(visibility, gp::VisibilityFilter::Full);
    // GraphQLTuning.default_page_size = 20. Fetch 21 to detect ties cleanly if needed.
    let mut users = gp::query_course_people_users(
        pool,
        &gp::CourseUsersQuery {
            course_id: course.id,
            root_account_id: course.root_account_id,
            visibility,
            role_ids: role_ids.as_deref(),
            search_term,
            search_id,
            include_login_search: perms.can_view_logins,
            include_sis_search: perms.can_read_sis,
            include_email_search: perms.can_read_email,
            sort_field,
            sort_desc,
            limit: 20,
        },
    )
    .await
    .map_err(db_err)?;

    // Rails `UserSearch.order_scope` has NO secondary `id` tie-breaker on ASC sorts for
    // sis_id / login_id / section_name / role / total_activity_time. Keep fallback if ties exist.
    if !sort_desc {
        match sort_field {
            // With ties, read the page with the SQL `UserSearch.order_scope`
            // issues: Postgres orders the ties the same way for both servers.
            "section_name" | "role"
                if full_visibility && role_ids.is_none() && search_term.is_none() =>
            {
                users = gp::course_people_rails_order(pool, course.id, sort_field).await.map_err(db_err)?;
            }
            "sis_id" | "login_id" | "section_name" => {
                if users
                    .windows(2)
                    .any(|w| w[0].sort_key_str == w[1].sort_key_str)
                {
                    return Err(Fallback(
                        "graphql: getCoursePeopleQuery non-deterministic asc tie",
                    ));
                }
            }
            "role" | "total_activity_time" => {
                if users
                    .windows(2)
                    .any(|w| w[0].sort_key_i64 == w[1].sort_key_i64)
                {
                    return Err(Fallback(
                        "graphql: getCoursePeopleQuery non-deterministic asc tie",
                    ));
                }
            }
            _ => {}
        }
    }

    // Avatar settings on domain root account.
    let root_layout = canvas_db::accounts::layout(pool, domain_aid)
        .await
        .map_err(db_err)?;
    let avatars_allowed = root_layout
        .as_ref()
        .and_then(|a| a.allowed_services.as_deref())
        .is_some_and(|s| s.split(',').any(|p| p.trim() == "avatars"));
    let root_settings = root_layout
        .as_ref()
        .and_then(|a| a.settings.as_deref())
        .and_then(|s| yaml::decode(s).ok());
    let avatar_setting = root_settings
        .as_ref()
        .and_then(|v| v.get("avatars").and_then(YVal::as_str).map(str::to_string))
        .unwrap_or_else(|| "enabled".to_string());
    let can_add_pronouns = root_settings
        .as_ref()
        .and_then(|v| v.get("can_add_pronouns"))
        .is_some_and(|v| matches!(v, YVal::Bool(true)));

    let user_ids: Vec<i64> = users.iter().map(|u| u.id).collect();
    let pseudonyms = if perms.can_read_sis || perms.can_view_logins {
        gp::implicit_pseudonyms_for_users(pool, domain_aid, &user_ids)
            .await
            .map_err(db_err)?
    } else {
        HashMap::new()
    };

    let all_enrs = gp::course_people_enrollments(
        pool,
        course.id,
        &user_ids,
        enr_sort_field,
        enr_sort_desc,
    )
    .await
    .map_err(db_err)?;

    let mut enrs_by_user: HashMap<i64, Vec<&gp::CoursePeopleEnrollmentRow>> = HashMap::new();
    for e in &all_enrs {
        enrs_by_user.entry(e.user_id).or_default().push(e);
    }

    let mut nodes = Vec::with_capacity(users.len());
    for u in &users {
        // Compute avatarUrl (use_fallback: false)
        let avatar_url: Option<String> = if !avatars_allowed || avatar_setting == "disabled" {
            None
        } else {
            let approved = u.avatar_state.as_deref() == Some("approved");
            let mut res = None;
            if matches!(avatar_setting.as_str(), "enabled" | "sis_only")
                || (avatar_setting == "enabled_pending" && approved)
            {
                if let Some(img) = u.avatar_image_url.as_deref().filter(|s| !s.is_empty()) {
                    if matches!(
                        u.avatar_image_source.as_deref(),
                        Some("attachment" | "external")
                    ) {
                        return Err(Fallback("graphql: getCoursePeopleQuery custom avatar"));
                    }
                    if img.starts_with("http://") || img.starts_with("https://") {
                        res = Some(img.to_string());
                    } else {
                        res = Some(format!("{}{img}", req.call.origin));
                    }
                }
            }
            if res.is_none()
                && avatar_setting == "enabled"
                && u.avatar_image_source.as_deref() == Some("gravatar")
            {
                return Err(Fallback("graphql: getCoursePeopleQuery gravatar avatar"));
            }
            res
        };

        let ps = pseudonyms.get(&u.id);
        let sis_id = if perms.can_read_sis {
            ps.and_then(|p| p.sis_user_id.as_ref())
                .map_or(Value::Null, |s| Value::String(s.clone()))
        } else {
            Value::Null
        };
        let login_id = if perms.can_view_logins {
            ps.map_or(Value::Null, |p| Value::String(p.unique_id.clone()))
        } else {
            Value::Null
        };

        let u_enrs = enrs_by_user.get(&u.id).map(Vec::as_slice).unwrap_or(&[]);
        let mut enr_vals = Vec::with_capacity(u_enrs.len());
        for e in u_enrs {
            let can_see_activity = e.user_id == req.user_id || perms.can_read_reports;
            let defined_by_sis = e.sis_batch_id.is_some();
            let can_delete_by = if e.kind == "StudentViewEnrollment" {
                perms.use_student_view
            } else {
                let granular = match e.kind.as_str() {
                    "TeacherEnrollment" => perms.rm_teacher,
                    "TaEnrollment" => perms.rm_ta,
                    "DesignerEnrollment" => perms.rm_designer,
                    "ObserverEnrollment" => perms.rm_observer,
                    "StudentEnrollment" => perms.rm_student,
                    _ => false,
                };
                granular && (e.user_id != req.user_id || perms.acct_allow_course_admin)
            };
            let can_be_removed =
                (!defined_by_sis || perms.domain_can_manage_sis) && can_delete_by;
            let sis_role = if e.role_workflow_state.as_deref() != Some("built_in") {
                e.role_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| sis_type_for(&e.kind))
            } else {
                sis_type_for(&e.kind)
            };
            let assoc_val = match e.associated_user_id {
                Some(aid) => {
                    let mut am = Map::new();
                    am.insert("_id".into(), Value::String(aid.to_string()));
                    am.insert(
                        "name".into(),
                        e.associated_user_name
                            .as_ref()
                            .map_or(Value::Null, |s| Value::String(s.clone())),
                    );
                    typename(&mut am, apollo, "User");
                    Value::Object(am)
                }
                None => Value::Null,
            };
            let mut sec_m = Map::new();
            sec_m.insert("_id".into(), Value::String(e.course_section_id.to_string()));
            sec_m.insert(
                "name".into(),
                e.section_name
                    .as_ref()
                    .map_or(Value::Null, |s| Value::String(s.clone())),
            );
            typename(&mut sec_m, apollo, "Section");

            let mut em = Map::new();
            em.insert("_id".into(), Value::String(e.id.to_string()));
            em.insert("type".into(), Value::String(e.kind.clone()));
            em.insert("state".into(), Value::String(e.workflow_state.clone()));
            em.insert(
                "lastActivityAt".into(),
                if can_see_activity {
                    opt_iso8601_utc(e.last_activity_at)
                } else {
                    Value::Null
                },
            );
            em.insert(
                "totalActivityTime".into(),
                if can_see_activity {
                    Value::from(e.total_activity_time.unwrap_or(0))
                } else {
                    Value::Null
                },
            );
            em.insert("canBeRemoved".into(), Value::Bool(can_be_removed));
            em.insert("sisRole".into(), Value::String(sis_role.to_string()));
            em.insert(
                "htmlUrl".into(),
                Value::String(format!(
                    "{}/courses/{}/users/{}",
                    req.call.origin, course.id, e.user_id
                )),
            );
            em.insert("associatedUser".into(), assoc_val);
            em.insert("section".into(), Value::Object(sec_m));
            typename(&mut em, apollo, "Enrollment");
            enr_vals.push(Value::Object(em));
        }

        let mut um = Map::new();
        um.insert(
            "name".into(),
            u.name
                .as_ref()
                .map_or(Value::Null, |s| Value::String(s.clone())),
        );
        um.insert("_id".into(), Value::String(u.id.to_string()));
        um.insert("sisId".into(), sis_id);
        um.insert(
            "avatarUrl".into(),
            avatar_url.map_or(Value::Null, Value::String),
        );
        um.insert(
            "pronouns".into(),
            if can_add_pronouns {
                u.pronouns
                    .as_ref()
                    .map_or(Value::Null, |s| Value::String(s.clone()))
            } else {
                Value::Null
            },
        );
        um.insert("loginId".into(), login_id);
        um.insert("enrollments".into(), Value::Array(enr_vals));
        typename(&mut um, apollo, "User");
        nodes.push(Value::Object(um));
    }

    let mut conn = Map::new();
    conn.insert("nodes".into(), Value::Array(nodes));
    typename(&mut conn, apollo, "UserConnection");
    let mut cobj = Map::new();
    cobj.insert("usersConnection".into(), Value::Object(conn));
    typename(&mut cobj, apollo, "Course");
    let mut data = Map::new();
    data.insert("course".into(), Value::Object(cobj));
    Ok(req.call.json(data_response(data)))
}
