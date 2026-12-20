//! `getCoursePeopleQuery` GraphQL resolver (`ui/features/course_people_new/graphql/Queries.tsx`).

use super::raised::db_err;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::graphql_discussions as gdisc;
use canvas_db::graphql_people as gp;
use canvas_db::graphql_rows as grows;
use canvas_policy::Policy;
use canvas_policy::enrollment_facts::{GroupScope, load_groups};
use canvas_policy::ids::{AccountId, CourseId, UserId};
use canvas_serializers::avatar as ser_avatar;
use serde_json::{Map, Value, json};

use crate::api::Fallback;
use crate::policy_flags::PolicyFlags;

use super::doc::doc_hash;
use super::helpers::{data_response, field_path_pos, opt_iso8601, parse_relay_or_legacy_id};
use super::variables::{invalid, required_variable};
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

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
}

fn hashes() -> &'static Hashes {
    static H: OnceLock<Hashes> = OnceLock::new();
    H.get_or_init(|| Hashes {
        plain: doc_hash(DOC_COURSE_PEOPLE_PLAIN),
        apollo: doc_hash(DOC_COURSE_PEOPLE_APOLLO),
    })
}

pub(super) fn lookup(req: super::Operation) -> Option<super::Resolver> {
    if req.op_name != "getCoursePeopleQuery" {
        return None;
    }
    let h = hashes();
    let dh = req.doc_hash;
    if dh == h.plain {
        Some(resolver!(get_course_people, false))
    } else if dh == h.apollo {
        Some(resolver!(get_course_people, true))
    } else {
        None
    }
}

fn typename(map: &mut Map<String, Value>, include: bool, name: &str) {
    if include {
        map.insert("__typename".into(), Value::String(name.into()));
    }
}

pub(super) fn sis_type_for(kind: &str) -> &'static str {
    match kind {
        "TeacherEnrollment" => "teacher",
        "TaEnrollment" => "ta",
        "DesignerEnrollment" => "designer",
        "StudentEnrollment" => "student",
        "ObserverEnrollment" => "observer",
        _ => "student",
    }
}

/// `AvatarHelper.avatar_url_for_user(user, request, root_account:, use_fallback:)`
/// shared by GraphQL resolvers (handles `attachment`, `external`, `gravatar`,
/// `no_pic`, cross-domain thumbnail rewriting, and `file_association_access`).
#[allow(clippy::too_many_arguments)]
pub(super) async fn resolve_avatar_url(
    req: &GqlRequest,
    user_id: i64,
    avatar_image_url: Option<&str>,
    avatar_image_source: Option<&str>,
    avatar_state: Option<&str>,
    avatars_allowed: bool,
    avatar_setting: &str,
    use_fallback: bool,
    email: Option<&str>,
    file_assoc_enabled: bool,
) -> Result<Option<String>, Fallback> {
    let origin = &req.call.origin;
    let default_avatar = use_fallback.then(|| ser_avatar::avatar_fallback_url(None, origin));
    let mut url = if !avatars_allowed || avatar_setting == "disabled" {
        default_avatar
    } else {
        let approved = avatar_state == Some("approved");
        let mut res: Option<String> = None;
        if matches!(avatar_setting, "enabled" | "sis_only")
            || (avatar_setting == "enabled_pending" && approved)
        {
            if let Some(img) = avatar_image_url.filter(|s| !s.is_empty()) {
                if matches!(avatar_image_source, Some("attachment" | "external"))
                    && file_assoc_enabled
                {
                    res = Some(
                        ser_avatar::avatar_location(user_id, img)
                            .unwrap_or_else(|| img.to_string()),
                    );
                } else {
                    res = Some(img.to_string());
                }
            }
        }
        if res.is_none() && avatar_image_source == Some("no_pic") {
            res = default_avatar.clone();
        }
        if res.is_none() && avatar_setting == "enabled" && avatar_image_source == Some("gravatar") {
            res = Some(ser_avatar::gravatar_url(email, 50, default_avatar.as_deref(), origin));
        }
        res.or(default_avatar)
    };

    if let Some(ref u) = url {
        // Cross-domain rewrite (`AvatarHelper.avatar_url_for_user`):
        // if `https?://<host>(/images/thumbnails/.+)` belongs to the same root account,
        // rewrite to relative path so current `origin` is prepended below.
        if let Some(rest) = u.strip_prefix("http://").or_else(|| u.strip_prefix("https://")) {
            if let Some(slash) = rest.find('/') {
                let host = &rest[..slash];
                let path = &rest[slash..];
                if path.starts_with("/images/thumbnails/") && path.len() > "/images/thumbnails/".len()
                {
                    let pool = req.call.ctx.app.db.default_pool();
                    let root_id = req.call.ctx.domain_root_account.id;
                    if gp::account_id_by_domain(pool, host)
                        .await
                        .map_err(db_err)?
                        == Some(root_id)
                    {
                        url = Some(path.to_string());
                    }
                }
            }
        }
    }

    if let Some(u) = url.as_mut() {
        if !u.is_empty() && !u.starts_with("http://") && !u.starts_with("https://") {
            *u = format!("{origin}{u}");
        }
    }
    Ok(url)
}

async fn get_course_people(req: &GqlRequest, apollo: bool) -> Outcome {
    let vars = &req.variables;
    let raw_cid = match vars.get("courseId") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return required_variable(req, "courseId"),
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
        _ => return invalid(req),
    };
    let sort_desc = match vars.get("sortDirection") {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) if s == "asc" => false,
        Some(Value::String(s)) if s == "desc" => true,
        _ => return invalid(req),
    };

    let enr_sort_field = match vars.get("enrollmentsSortField") {
        Some(Value::String(s))
            if matches!(s.as_str(), "role" | "section_name" | "last_activity_at") =>
        {
            s.as_str()
        }
        _ => return invalid(req),
    };
    let enr_sort_desc = match vars.get("enrollmentsSortDirection") {
        None | Some(Value::Null) => false,
        Some(Value::String(s)) if s == "asc" => false,
        Some(Value::String(s)) if s == "desc" => true,
        _ => return invalid(req),
    };

    // `CourseUsersFilterInputType#prepare_search_term`: raises when `term.presence && term.length < 2`,
    // only after `course` resolves (so missing/unreadable course still answers `course: null`).
    let mut short_search_term = false;
    let search_term: Option<&str> = match vars.get("searchTerm") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if s.trim().is_empty() {
                None
            } else if s.chars().count() < 2 {
                short_search_term = true;
                None
            } else {
                Some(s.as_str())
            }
        }
        _ => return invalid(req),
    };
    let search_id: Option<i64> = search_term.and_then(|s| {
        if !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit()) {
            s.parse::<i64>().ok().filter(|&id| id > 0)
        } else {
            None
        }
    });

    let pool = req.call.ctx.app.db.default_pool();

    // `UserSearch.roles_scope`: `enrollment_role_ids.filter_map { |id| Role.get_role_by_id(id)&.id }`
    let role_ids: Option<Vec<i64>> = match vars.get("enrollmentRoleIds") {
        None | Some(Value::Null) => None,
        Some(Value::Array(arr)) if arr.is_empty() => None,
        // graphql-ruby takes a single value as a list of one
        Some(v) => {
            let arr = match v {
                Value::Array(arr) => arr.as_slice(),
                v => std::slice::from_ref(v),
            };
            let mut ids = Vec::with_capacity(arr.len());
            for item in arr {
                match item {
                    Value::String(s)
                        if !s.is_empty()
                            && s.len() <= 20
                            && s.bytes().all(|b| b.is_ascii_digit()) =>
                    {
                        if let Ok(id) = s.parse::<i64>() {
                            ids.push(id);
                        }
                    }
                    Value::String(_) => {}
                    Value::Number(n) if n.is_i64() || n.is_u64() => {
                        if let Some(id) = n.as_i64() {
                            ids.push(id);
                        }
                    }
                    _ => return invalid(req),
                }
            }
            let valid = gp::existing_role_ids(pool, &ids).await.map_err(db_err)?;
            Some(valid)
        }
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
    let facts = load_groups(pool, &scope).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();

    struct Perms {
        can_read_course: bool,
        can_users_conn: bool,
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
        .map_err(db_err)?;

    if !perms.can_read_course {
        let mut data = Map::new();
        data.insert("course".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    }
    if short_search_term {
        let doc = req.incoming_query.as_deref().unwrap_or(&req.raw_query);
        let (line, column) =
            field_path_pos(doc, &["course", "usersConnection"]).unwrap_or((12, 7));
        let mut cobj = Map::new();
        cobj.insert("usersConnection".into(), Value::Null);
        typename(&mut cobj, apollo, "Course");
        let mut data = Map::new();
        data.insert("course".into(), Value::Object(cobj));
        return Ok(req.call.json(json!({
            "errors": [{
                "message": "search term must be at least 2 characters",
                "locations": [{"line": line, "column": column}],
                "path": ["course", "usersConnection"]
            }],
            "data": data
        })));
    }
    if !perms.can_users_conn {
        let mut cobj = Map::new();
        cobj.insert("usersConnection".into(), Value::Null);
        typename(&mut cobj, apollo, "Course");
        let mut data = Map::new();
        data.insert("course".into(), Value::Object(cobj));
        return Ok(req.call.json(data_response(data)));
    }

    // Enrollment visibility level (`Course#enrollment_visibility_level_for`).
    // `section_visibilities` filters temporary enrollments to active-only, as Rails does.
    // `can_users_conn` (`read_roster || view_all_grades || manage_grades`) implies
    // `has_read_roster || has_roster_admin`, so `:restricted` is unreachable here.
    let limits = section_limits(pool, course.id, req.user_id).await?;
    let visibility = match (&limits, perms.has_roster_admin) {
        (Some(sids), true) => gp::VisibilityFilter::Sections(sids),
        (Some(sids), false) => gp::VisibilityFilter::SectionsLimited(sids),
        (None, true) => gp::VisibilityFilter::Full,
        (None, false) => gp::VisibilityFilter::Limited,
    };

    // GraphQLTuning.default_page_size = 20.
    let users = gp::query_course_people_users(
        pool,
        &gp::CourseUsersQuery {
            course_id: course.id,
            root_account_id: course.root_account_id,
            visibility,
            role_ids: role_ids.as_deref(),
            states: None,
            types: None,
            user_ids: None,
            exclude_test_students: true,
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

    // Avatar settings on domain root account.
    let root_layout = canvas_db::accounts::layout(pool, domain_aid)
        .await
        .map_err(db_err)?;
    let avatars_allowed = canvas_serializers::submissions_ext::avatars_service_enabled(
        root_layout.as_ref().and_then(|a| a.allowed_services.as_deref()),
    );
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

    // Preload emails for gravatar users and `file_association_access` for attachment/external avatars.
    let gravatar_uids: Vec<i64> = users
        .iter()
        .filter(|u| u.avatar_image_source.as_deref() == Some("gravatar"))
        .map(|u| u.id)
        .collect();
    let emails = gp::primary_emails_for_users(pool, &gravatar_uids)
        .await
        .map_err(db_err)?;

    let custom_uids: Vec<i64> = users
        .iter()
        .filter(|u| {
            matches!(
                u.avatar_image_source.as_deref(),
                Some("attachment" | "external")
            ) && u.avatar_image_url.as_deref().is_some_and(|s| !s.is_empty())
        })
        .map(|u| u.id)
        .collect();
    let user_file_assoc: HashSet<i64> = if custom_uids.is_empty() {
        HashSet::new()
    } else {
        let assoc_roots = gp::associated_root_accounts_for_users(pool, &custom_uids)
            .await
            .map_err(db_err)?;
        let mut root_flag: HashMap<i64, bool> = HashMap::new();
        let mut enabled_users = HashSet::new();
        for (uid, roots) in assoc_roots {
            for r in roots {
                let on = match root_flag.get(&r) {
                    Some(&b) => b,
                    None => {
                        let target = canvas_flags::Target::account(&env, r)
                            .await
                            .map_err(db_err)?;
                        let b = env
                            .feature_enabled(&target, "file_association_access")
                            .await
                            .map_err(db_err)?;
                        root_flag.insert(r, b);
                        b
                    }
                };
                if on {
                    enabled_users.insert(uid);
                    break;
                }
            }
        }
        enabled_users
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

    // When the viewer lacks `read_roster`/`manage_students`/`allow_course_admin_actions`
    // (e.g., grader-only with `view_all_grades`), filter each enrollment via `Enrollment#grants_right?(:read)`.
    let readable_enrs: Option<HashSet<i64>> = if perms.can_read_any_enr || all_enrs.is_empty() {
        None
    } else {
        let mut enr_users = vec![UserId(req.user_id)];
        enr_users.extend(user_ids.iter().copied().map(UserId));
        let enr_ids: Vec<i64> = all_enrs.iter().map(|e| e.id).collect();
        let enr_scope = GroupScope {
            users: enr_users,
            courses: vec![CourseId(course.id)],
            enrollments: enr_ids.clone(),
            ..Default::default()
        };
        let enr_facts = load_groups(pool, &enr_scope).await.map_err(db_err)?;
        let allowed: HashSet<i64> = flags
            .settle(&env, |f| {
                let p = Policy::new(&enr_facts, f, now);
                let uid = Some(UserId(req.user_id));
                enr_ids
                    .iter()
                    .copied()
                    .filter(|id| {
                        enr_facts
                            .group_facts
                            .enrollments
                            .get(id)
                            .is_some_and(|e| e.user == UserId(req.user_id) || p.grants(e, uid, "read"))
                    })
                    .collect()
            })
            .await
            .map_err(db_err)?;
        Some(allowed)
    };

    let mut enrs_by_user: HashMap<i64, Vec<&gp::CoursePeopleEnrollmentRow>> = HashMap::new();
    for e in &all_enrs {
        if readable_enrs
            .as_ref()
            .is_some_and(|set| !set.contains(&e.id))
        {
            continue;
        }
        enrs_by_user.entry(e.user_id).or_default().push(e);
    }

    let mut nodes = Vec::with_capacity(users.len());
    for u in &users {
        let avatar_url = resolve_avatar_url(
            req,
            u.id,
            u.avatar_image_url.as_deref(),
            u.avatar_image_source.as_deref(),
            u.avatar_state.as_deref(),
            avatars_allowed,
            &avatar_setting,
            false,
            emails.get(&u.id).map(String::as_str),
            user_file_assoc.contains(&u.id),
        )
        .await?;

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
                    opt_iso8601(e.last_activity_at)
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

/// The sections a viewer's `section_visibilities_for` limits them to, when
/// every one of their enrollments limits privileges to its section.
/// `section_visibilities` keeps temporary enrollments only while active,
/// as Rails does.
pub(super) async fn section_limits(
    pool: &canvas_db::PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<Vec<i64>>, Fallback> {
    let vis = grows::section_visibilities(pool, course_id, user_id).await.map_err(db_err)?;
    let limited = !vis.is_empty() && vis.iter().all(|v| v.limit_privileges_to_course_section);
    Ok(limited.then(|| vis.iter().map(|v| v.course_section_id).collect()))
}
