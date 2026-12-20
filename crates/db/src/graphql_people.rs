//! Postgres queries for `getCoursePeopleQuery` (`routes/graphql/ops_people.rs`).

use std::collections::HashMap;

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct CoursePeopleUserRow {
    pub id: i64,
    pub name: Option<String>,
    pub pronouns: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_state: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct CoursePeopleEnrollmentRow {
    pub id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub course_section_id: i64,
    pub kind: String,
    pub workflow_state: String,
    pub last_activity_at: Option<NaiveDateTime>,
    pub total_activity_time: Option<i32>,
    pub sis_batch_id: Option<i64>,
    pub associated_user_id: Option<i64>,
    pub associated_user_name: Option<String>,
    pub section_name: Option<String>,
    pub role_name: Option<String>,
    pub role_workflow_state: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct UserPseudonymInfo {
    pub user_id: i64,
    pub unique_id: String,
    pub sis_user_id: Option<String>,
}

pub enum VisibilityFilter<'a> {
    Full,
    Sections(&'a [i64]),
    Limited,
    SectionsLimited(&'a [i64]),
}

pub struct CourseUsersQuery<'a> {
    pub course_id: i64,
    pub root_account_id: i64,
    pub visibility: VisibilityFilter<'a>,
    pub role_ids: Option<&'a [i64]>,
    pub states: Option<&'a [String]>,
    pub types: Option<&'a [String]>,
    pub user_ids: Option<&'a [i64]>,
    pub exclude_test_students: bool,
    pub search_term: Option<&'a str>,
    pub search_id: Option<i64>,
    pub include_login_search: bool,
    pub include_sis_search: bool,
    pub include_email_search: bool,
    pub sort_field: &'a str,
    pub sort_desc: bool,
    pub limit: i64,
}

/// Validates role IDs via `public.roles` (`Role.get_role_by_id`).
pub async fn existing_role_ids(pool: &PgPool, ids: &[i64]) -> Result<Vec<i64>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_scalar("SELECT id FROM roles WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

fn pg_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn like_pat(t: &str) -> String {
    let esc = t
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{esc}%")
}

fn in_i64(ids: &[i64]) -> String {
    match ids {
        [] => "NULL".to_string(),
        [one] => one.to_string(),
        many => many.iter().map(i64::to_string).collect::<Vec<_>>().join(", "),
    }
}

/// Queries visible users in a course matching `CourseType#users_connection`
/// (`UserSearch.scope_for` / `UserSearch.for_user_in_context`).
///
/// Issues the same SQL shape and inlined constants Rails issues so Postgres
/// plans and orders ASC tie-prone sorts (`sis_id`, `login_id`, `section_name`,
/// `role`, `total_activity_time`) identically to Rails.
pub async fn query_course_people_users(
    pool: &PgPool,
    q: &CourseUsersQuery<'_>,
) -> Result<Vec<CoursePeopleUserRow>, sqlx::Error> {
    use sqlx::Row;
    let c = q.course_id;
    let ra = q.root_account_id;

    // Explicit states replace the default current-enrollment scope.
    let mut enr_where = format!("enrollments.course_id = {c}");
    let enum_list = |values: &[String]| values.iter().map(|s| pg_quote(s)).collect::<Vec<_>>().join(", ");
    match q.states {
        Some([]) => return Ok(Vec::new()),
        Some(states) => enr_where.push_str(&format!(" AND enrollments.workflow_state IN ({})", enum_list(states))),
        None => {
            let limited = matches!(q.visibility, VisibilityFilter::Limited | VisibilityFilter::SectionsLimited(_));
            let extra = if limited { ", 'inactive'" } else { "" };
            enr_where.push_str(&format!(" AND enrollments.workflow_state NOT IN ('rejected', 'completed', 'deleted'{extra})"));
        }
    }
    if let VisibilityFilter::Sections(ids) | VisibilityFilter::SectionsLimited(ids) = q.visibility {
        enr_where.push_str(&format!(" AND enrollments.course_section_id IN ({})", in_i64(ids)));
    }
    if matches!(q.visibility, VisibilityFilter::Limited | VisibilityFilter::SectionsLimited(_)) {
        enr_where.push_str(" AND enrollments.type IN ('StudentEnrollment', 'TeacherEnrollment', 'TaEnrollment', 'StudentViewEnrollment')");
    }

    let mut role_clause = match q.role_ids {
        None => match q.types {
            None => String::new(),
            Some([]) => return Ok(Vec::new()),
            Some(types) => format!(" AND enrollments.type IN ({})", enum_list(types)),
        },
        Some([]) => return Ok(Vec::new()),
        Some([one]) => format!(" AND \"enrollments\".\"role_id\" = {one}"),
        Some(many) => format!(" AND \"enrollments\".\"role_id\" IN ({})", in_i64(many)),
    };

    if let Some(ids) = q.user_ids.filter(|ids| !ids.is_empty()) {
        role_clause.push_str(&format!(" AND users.id IN ({})", in_i64(ids)));
    }
    if q.exclude_test_students {
        role_clause.push_str(" AND enrollments.type <> 'StudentViewEnrollment'");
    }

    let order_tail = if q.sort_desc { " DESC NULLS LAST, id DESC" } else { "" };
    let (select_extra, order_clause) = match q.sort_field {
        "name" => (
            r#", "users"."name" COLLATE "public"."und-u-kn-true""#.to_string(),
            if q.sort_desc {
                r#""users"."name" COLLATE "public"."und-u-kn-true" DESC, "users"."id" DESC"#.to_string()
            } else {
                r#""users"."name" COLLATE "public"."und-u-kn-true" ASC, "users"."id" ASC"#.to_string()
            },
        ),
        "username" => (
            r#", "users"."sortable_name" COLLATE "public"."und-u-kn-true""#.to_string(),
            if q.sort_desc {
                r#""users"."sortable_name" COLLATE "public"."und-u-kn-true" DESC, "users"."id" DESC"#.to_string()
            } else {
                r#""users"."sortable_name" COLLATE "public"."und-u-kn-true" ASC, "users"."id" ASC"#.to_string()
            },
        ),
        "id" => (
            String::new(),
            if q.sort_desc { "\"users\".\"id\" DESC".to_string() } else { "\"users\".\"id\" ASC".to_string() },
        ),
        "last_activity_at" => {
            let inner_dir = if q.sort_desc { "ASC" } else { "DESC" };
            let rev = if q.sort_desc { " ASC NULLS LAST, id DESC" } else { " DESC NULLS LAST, id ASC" };
            (
                format!(
                    ", (SELECT last_activity_at FROM \"public\".\"enrollments\" \
                     WHERE enrollments.user_id = users.id AND enrollments.workflow_state <> 'deleted' \
                     AND enrollments.type <> 'ObserverEnrollment' AND enrollments.course_id = {c} \
                     ORDER BY last_activity_at {inner_dir} NULLS LAST LIMIT 1) AS last_activity_at"
                ),
                format!("last_activity_at{rev}"),
            )
        }
        "total_activity_time" => (
            format!(
                ", (SELECT MAX(enrollments.total_activity_time) FROM \"public\".\"enrollments\" \
                 WHERE enrollments.user_id = users.id AND enrollments.workflow_state <> 'deleted' \
                 AND enrollments.course_id = {c}) AS total_activity_time"
            ),
            format!("total_activity_time{order_tail}"),
        ),
        "section_name" => {
            let inner_dir = if q.sort_desc { "DESC" } else { "ASC" };
            (
                format!(
                    ", (SELECT course_sections.name FROM \"public\".\"enrollments\" \
                     LEFT JOIN \"public\".\"course_sections\" ON enrollments.course_section_id = course_sections.id \
                     WHERE enrollments.user_id = users.id AND enrollments.workflow_state <> 'deleted' \
                     AND enrollments.type <> 'ObserverEnrollment' AND enrollments.course_id = {c} \
                     ORDER BY course_sections.name {inner_dir} NULLS LAST LIMIT 1) AS section_name"
                ),
                format!("section_name{order_tail}"),
            )
        }
        "role" => {
            let inner_dir = if q.sort_desc { "DESC" } else { "ASC" };
            (
                format!(
                    ", (SELECT CASE WHEN type = 'TeacherEnrollment' THEN 0 WHEN type = 'TaEnrollment' THEN 1 \
                     WHEN type = 'StudentEnrollment' THEN 2 WHEN type = 'ObserverEnrollment' THEN 3 \
                     WHEN type = 'DesignerEnrollment' THEN 4 ELSE NULL END as role FROM \"public\".\"enrollments\" \
                     WHERE enrollments.user_id = users.id AND enrollments.workflow_state <> 'deleted' \
                     AND enrollments.course_id = {c} ORDER BY role {inner_dir} NULLS LAST LIMIT 1) AS role"
                ),
                format!("role{order_tail}"),
            )
        }
        "sis_id" | "login_id" => pseudonym_order(q.sort_field, ra, order_tail),
        _ => (
            r#", "users"."sortable_name" COLLATE "public"."und-u-kn-true""#.to_string(),
            r#""users"."sortable_name" COLLATE "public"."und-u-kn-true" ASC, "users"."id" ASC"#.to_string(),
        ),
    };

    let from_sql = if let Some(term) = q.search_term {
        let pat_q = pg_quote(&like_pat(term));
        let base_join = format!(
            "FROM \"public\".\"users\" INNER JOIN \"public\".\"enrollments\" ON \"users\".\"id\" = \"enrollments\".\"user_id\""
        );
        let pseudo_lj = format!(
            "LEFT JOIN \"public\".\"pseudonyms\" ON pseudonyms.user_id = users.id \
             AND pseudonyms.account_id = {ra} AND pseudonyms.workflow_state = 'active'"
        );
        let logins_lj = format!(
            "LEFT JOIN \"public\".\"pseudonyms\" AS logins ON logins.user_id = users.id \
             AND logins.account_id = {ra} AND logins.workflow_state = 'active'"
        );
        let mut branches = Vec::new();
        // name_sql
        branches.push(format!(
            "SELECT DISTINCT users.*, MAX(pseudonyms.current_login_at) as last_login {base_join} {pseudo_lj} \
             WHERE {enr_where} AND (LOWER(COALESCE(users.name, users.short_name)) LIKE LOWER({pat_q})) GROUP BY \"users\".\"id\""
        ));
        if let Some(sid) = q.search_id {
            branches.push(format!(
                "SELECT DISTINCT users.*, MAX(pseudonyms.current_login_at) as last_login {base_join} {pseudo_lj} \
                 WHERE {enr_where} AND \"users\".\"id\" = {sid} GROUP BY \"users\".\"id\""
            ));
        }
        if q.include_login_search {
            branches.push(format!(
                "SELECT DISTINCT users.*, MAX(logins.current_login_at) as last_login {base_join} \
                 INNER JOIN \"public\".\"pseudonyms\" ON \"pseudonyms\".\"user_id\" = \"users\".\"id\" {logins_lj} \
                 WHERE {enr_where} AND \"pseudonyms\".\"account_id\" = {ra} \
                 AND (LOWER(pseudonyms.unique_id) LIKE LOWER({pat_q})) \
                 AND \"pseudonyms\".\"workflow_state\" = 'active' GROUP BY \"users\".\"id\""
            ));
        }
        if q.include_sis_search {
            branches.push(format!(
                "SELECT DISTINCT users.*, MAX(logins.current_login_at) as last_login {base_join} \
                 INNER JOIN \"public\".\"pseudonyms\" ON \"pseudonyms\".\"user_id\" = \"users\".\"id\" {logins_lj} \
                 WHERE {enr_where} AND (LOWER(pseudonyms.sis_user_id) LIKE LOWER({pat_q})) \
                 AND \"pseudonyms\".\"account_id\" = {ra} \
                 AND \"pseudonyms\".\"workflow_state\" IN ('active', 'suspended') GROUP BY \"users\".\"id\""
            ));
            branches.push(format!(
                "SELECT DISTINCT users.*, MAX(logins.current_login_at) as last_login {base_join} \
                 INNER JOIN \"public\".\"pseudonyms\" ON \"pseudonyms\".\"user_id\" = \"users\".\"id\" {logins_lj} \
                 WHERE {enr_where} AND (LOWER(pseudonyms.integration_id) LIKE LOWER({pat_q})) \
                 AND \"pseudonyms\".\"account_id\" = {ra} \
                 AND \"pseudonyms\".\"workflow_state\" IN ('active', 'suspended') GROUP BY \"users\".\"id\""
            ));
        }
        if q.include_email_search {
            branches.push(format!(
                "SELECT DISTINCT users.*, MAX(pseudonyms.current_login_at) as last_login {base_join} \
                 INNER JOIN \"public\".\"communication_channels\" ON \"communication_channels\".\"user_id\" = \"users\".\"id\" {pseudo_lj} \
                 WHERE {enr_where} AND \"communication_channels\".\"workflow_state\" IN ('active', 'unconfirmed') \
                 AND \"communication_channels\".\"path_type\" = 'email' \
                 AND (LOWER(communication_channels.path) LIKE LOWER({pat_q})) GROUP BY \"users\".\"id\""
            ));
        }
        let union_sql = branches.join("\nUNION\n");
        format!(
            "FROM ({union_sql}) AS users INNER JOIN \"public\".\"enrollments\" ON \"users\".\"id\" = \"enrollments\".\"user_id\""
        )
    } else {
        "FROM \"public\".\"users\" INNER JOIN \"public\".\"enrollments\" ON \"users\".\"id\" = \"enrollments\".\"user_id\"".to_string()
    };

    let sql = format!(
        "SELECT DISTINCT users.*{select_extra} {from_sql} \
         WHERE {enr_where}{role_clause} \
         ORDER BY {order_clause} LIMIT {} OFFSET 0",
        q.limit
    );
    let rows = sqlx::query(&sql).fetch_all(pool).await?;
    rows.iter()
        .map(|r| {
            Ok(CoursePeopleUserRow {
                id: r.try_get("id")?,
                name: r.try_get("name")?,
                pronouns: r.try_get("pronouns")?,
                avatar_image_url: r.try_get("avatar_image_url")?,
                avatar_image_source: r.try_get("avatar_image_source")?,
                avatar_state: r.try_get("avatar_state")?,
            })
        })
        .collect()
}

/// Picks the implicit pseudonym per user in `account_id` matching
/// `SisPseudonym.for(..., type: :implicit, require_sis: false)`.
pub async fn implicit_pseudonyms_for_users(
    pool: &PgPool,
    account_id: i64,
    user_ids: &[i64],
) -> Result<HashMap<i64, UserPseudonymInfo>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<UserPseudonymInfo> = sqlx::query_as(
        r#"SELECT DISTINCT ON (p.user_id) p.user_id, p.unique_id, p.sis_user_id
           FROM pseudonyms p
           WHERE p.user_id = ANY($1)
             AND p.account_id = $2
             AND p.workflow_state <> 'deleted'
           ORDER BY p.user_id,
                    p.workflow_state,
                    CASE WHEN p.sis_user_id IS NOT NULL THEN 0 ELSE 1 END,
                    p.unique_id COLLATE "public"."und-u-kn-true",
                    p.position"#,
    )
    .bind(user_ids)
    .bind(account_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.user_id, r)).collect())
}

/// Primary email per user (`User#email`: unretired email channel with lowest position).
pub async fn primary_emails_for_users(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<HashMap<i64, String>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT DISTINCT ON (cc.user_id) cc.user_id, cc.path
         FROM communication_channels cc
         WHERE cc.user_id = ANY($1)
           AND cc.path_type = 'email'
           AND cc.workflow_state <> 'retired'
         ORDER BY cc.user_id, cc.position ASC, cc.id ASC",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

/// Associated root account ids per user (`User#associated_root_accounts`).
pub async fn associated_root_accounts_for_users(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<HashMap<i64, Vec<i64>>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT DISTINCT user_id, root_account_id
         FROM (
           SELECT uaa.user_id, COALESCE(NULLIF(a.root_account_id, 0), a.id) AS root_account_id
             FROM user_account_associations uaa
             INNER JOIN accounts a ON a.id = uaa.account_id
            WHERE uaa.user_id = ANY($1) AND a.workflow_state <> 'deleted'
           UNION
           SELECT p.user_id, COALESCE(NULLIF(a.root_account_id, 0), a.id) AS root_account_id
             FROM pseudonyms p
             INNER JOIN accounts a ON a.id = p.account_id
            WHERE p.user_id = ANY($1) AND p.workflow_state <> 'deleted' AND a.workflow_state <> 'deleted'
         ) t",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await?;
    let mut map: HashMap<i64, Vec<i64>> = HashMap::new();
    for (uid, aid) in rows {
        map.entry(uid).or_default().push(aid);
    }
    Ok(map)
}

/// `Account.find_by_domain(host)&.id`.
pub async fn account_id_by_domain(pool: &PgPool, host: &str) -> Result<Option<i64>, sqlx::Error> {
    let has_table: bool = sqlx::query_scalar("SELECT to_regclass('account_domains') IS NOT NULL")
        .fetch_one(pool)
        .await?;
    if !has_table {
        return Ok(None);
    }
    sqlx::query_scalar(
        "SELECT account_id FROM account_domains
         WHERE LOWER(host) = LOWER($1) AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(host)
    .fetch_optional(pool)
    .await
}

/// Loads non-deleted, non-concluded, non-pending enrollments for `user_ids` in
/// `course_id`, sorted according to `UserCourseEnrollmentLoader`.
pub async fn course_people_enrollments(
    pool: &PgPool,
    course_id: i64,
    user_ids: &[i64],
    sort_field: &str,
    sort_desc: bool,
) -> Result<Vec<CoursePeopleEnrollmentRow>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    let dir = if sort_desc { "DESC" } else { "ASC" };
    let rev_dir = if sort_desc { "ASC" } else { "DESC" };
    let order = match sort_field {
        "last_activity_at" => format!("e.last_activity_at {rev_dir} NULLS LAST, cs.name ASC"),
        "section_name" => format!("cs.name {dir} NULLS LAST"),
        "role" => format!(
            "(CASE \
               WHEN e.type = 'TeacherEnrollment' THEN 0 \
               WHEN e.type = 'TaEnrollment' THEN 1 \
               WHEN e.type = 'StudentEnrollment' THEN 2 \
               WHEN e.type = 'ObserverEnrollment' THEN 3 \
               WHEN e.type = 'DesignerEnrollment' THEN 4 \
               ELSE NULL END) {dir} NULLS LAST, cs.name ASC"
        ),
        _ => "e.id ASC".to_string(),
    };
    let sql = format!(
        "SELECT e.id, e.user_id, e.course_id, e.course_section_id, e.type AS kind, \
                e.workflow_state, e.last_activity_at, e.total_activity_time, e.sis_batch_id, \
                e.associated_user_id, au.name AS associated_user_name, \
                cs.name AS section_name, r.name AS role_name, r.workflow_state AS role_workflow_state \
         FROM enrollments e \
         INNER JOIN courses c ON c.id = e.course_id \
         INNER JOIN enrollment_states es ON es.enrollment_id = e.id \
         INNER JOIN course_sections cs ON cs.id = e.course_section_id \
         LEFT JOIN roles r ON r.id = e.role_id \
         LEFT JOIN users au ON au.id = e.associated_user_id \
         WHERE e.course_id = $1 \
           AND e.user_id = ANY($2) \
           AND e.workflow_state NOT IN ('deleted', 'completed') \
           AND c.workflow_state <> 'deleted' \
           AND es.state NOT IN ('pending_active', 'pending_invited', 'creation_pending') \
         ORDER BY {order}"
    );
    sqlx::query_as(&sql)
        .bind(course_id)
        .bind(user_ids)
        .fetch_all(pool)
        .await
}

/// UserSearch.order_scope selects a single login in the resolved root
/// account. Only login_id filters deleted pseudonyms by default.
fn pseudonym_order(field: &str, ra: i64, order_tail: &str) -> (String, String) {
    let (col, alias, del_filter) = match field {
        "sis_id" => ("sis_user_id", "sis_user_id", ""),
        "integration_id" => ("integration_id", "integration_id", ""),
        _ => ("unique_id", "login_id", "AND pseudonyms.workflow_state <> 'deleted' "),
    };
    (
        format!(
            ", (SELECT {col} FROM \"public\".\"pseudonyms\" \
             WHERE pseudonyms.user_id = users.id {del_filter}AND pseudonyms.account_id = {ra} \
             ORDER BY workflow_state, CASE WHEN pseudonyms.sis_user_id IS NOT NULL THEN 0 ELSE 1 END, \
             pseudonyms.unique_id COLLATE \"public\".\"und-u-kn-true\", position LIMIT 1) AS {alias}"
        ),
        format!("{alias}{order_tail}"),
    )
}

pub async fn users_in_pseudonym_order(
    pool: &PgPool,
    users: &[i64],
    root_id: i64,
    field: &str,
    descending: bool,
) -> Result<Vec<i64>, sqlx::Error> {
    let tail = if descending { " DESC NULLS LAST, id DESC" } else { "" };
    let (select, order) = pseudonym_order(field, root_id, tail);
    let sql = format!("SELECT users.id{select} FROM users WHERE users.id = ANY($1) ORDER BY {order}");
    sqlx::query_scalar(&sql).bind(users).fetch_all(pool).await
}

/// `UserType#enrollments` without `courseId`: `UserCourseEnrollmentLoader`
/// with no course ids, its default `exclude_pending_enrollments`, and no
/// order (one query for all users; each user keeps the rows' order).
/// Returns `(user_id, enrollment_id, course_id)`.
pub async fn user_enrollments_any_course(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<Vec<(i64, i64, i64)>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT enrollments.user_id, enrollments.id, enrollments.course_id \
         FROM enrollments \
         INNER JOIN courses ON courses.id = enrollments.course_id \
         INNER JOIN enrollment_states ON enrollment_states.enrollment_id = enrollments.id \
         WHERE enrollments.workflow_state <> 'deleted' \
           AND courses.workflow_state <> 'deleted' \
           AND enrollment_states.state NOT IN ('pending_active', 'pending_invited', 'creation_pending') \
           AND enrollments.user_id = ANY($1)",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

#[derive(FromRow)]
pub struct EnrollmentNode {
    pub user_id: i64,
    pub course_id: i64,
    pub course_section_id: i64,
    pub associated_user_id: Option<i64>,
    pub account_id: i64,
    pub root_account_id: i64,
    pub course: Option<String>,
    pub section: Option<String>,
    pub user_name: Option<String>,
    pub associated_name: Option<String>,
    pub kind: String,
    pub workflow_state: String,
    pub deleted_context: bool,
    pub limit_privileges_to_course_section: bool,
    pub role_id: i64,
    pub role_name: Option<String>,
    pub built_in: bool,
    pub uuid: Option<String>,
    pub sis_batch_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub restricted_end: Option<NaiveDateTime>,
    pub last_activity_at: Option<NaiveDateTime>,
    pub total_activity_time: Option<i32>,
}

pub async fn enrollment_node(pool: &PgPool, id: i64) -> Result<Option<EnrollmentNode>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.user_id,e.course_id,e.course_section_id,e.associated_user_id,c.account_id,e.root_account_id,
                c.name AS course,s.name AS section,u.name AS user_name,a.name AS associated_name,
                e.type AS kind,e.workflow_state,
                (c.workflow_state='deleted' OR s.workflow_state='deleted') AS deleted_context,
                e.limit_privileges_to_course_section,e.role_id,r.name AS role_name,
                r.workflow_state='built_in' AS built_in,e.uuid,e.sis_batch_id,e.created_at,e.updated_at,
                e.start_at,e.end_at,e.last_activity_at,e.total_activity_time,
                CASE WHEN s.restrict_enrollments_to_section_dates AND s.end_at IS NOT NULL THEN s.end_at
                     WHEN c.restrict_enrollments_to_course_dates THEN c.conclude_at END AS restricted_end
         FROM enrollments e JOIN courses c ON c.id=e.course_id
         JOIN course_sections s ON s.id=e.course_section_id JOIN roles r ON r.id=e.role_id
         JOIN users u ON u.id=e.user_id LEFT JOIN users a ON a.id=e.associated_user_id WHERE e.id=$1",
    ).bind(id).fetch_optional(pool).await
}

#[derive(FromRow)]
pub struct SectionNode {
    pub name: Option<String>,
    pub course_id: i64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub sis_source_id: Option<String>,
    pub user_count: i64,
}

pub async fn section_node(pool: &PgPool, id: i64) -> Result<Option<SectionNode>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.name,s.course_id,s.created_at,s.updated_at,s.sis_source_id,
            (SELECT count(DISTINCT e.user_id) FROM enrollments e
             JOIN enrollment_states es ON es.enrollment_id=e.id
             WHERE e.course_section_id=s.id AND e.type <> 'StudentViewEnrollment'
              AND es.state IN ('active','invited','creation_pending')) AS user_count
         FROM course_sections s WHERE s.id=$1",
    ).bind(id).fetch_optional(pool).await
}

pub async fn section_students(pool: &PgPool, id: i64, all: bool) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id,u.name FROM enrollments e JOIN users u ON u.id=e.user_id
         WHERE e.course_section_id=$1 AND e.type IN ('StudentEnrollment','StudentViewEnrollment')
         AND e.workflow_state <> 'deleted' AND ($2 OR e.workflow_state NOT IN ('completed','rejected','inactive'))",
    ).bind(id).bind(all).fetch_all(pool).await
}

#[derive(FromRow)]
pub struct GroupNode {
    pub name: Option<String>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub sis_source_id: Option<String>,
    pub root_account_id: i64,
    pub non_collaborative: bool,
    pub members_count: i64,
    pub group_category_id: Option<i64>,
    pub category_name: Option<String>,
}

pub async fn group_node(pool: &PgPool, id: i64) -> Result<Option<GroupNode>, sqlx::Error> {
    sqlx::query_as(
        "SELECT g.name,g.workflow_state,g.created_at,g.updated_at,g.sis_source_id,g.root_account_id,
                g.non_collaborative,g.group_category_id,c.name AS category_name,
                (SELECT count(*) FROM group_memberships m WHERE m.group_id=g.id AND m.workflow_state='accepted') AS members_count
         FROM groups g LEFT JOIN group_categories c ON c.id=g.group_category_id WHERE g.id=$1",
    ).bind(id).fetch_optional(pool).await
}

pub async fn group_members(pool: &PgPool, id: i64) -> Result<Vec<(i64, i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id,user_id,workflow_state FROM group_memberships WHERE group_id=$1
         AND workflow_state IN ('accepted','invited','requested')",
    ).bind(id).fetch_all(pool).await
}

#[derive(FromRow)]
pub struct GroupSetNode {
    pub name: Option<String>,
    pub group_limit: Option<i32>,
    pub self_signup: Option<String>,
    pub auto_leader: Option<String>,
    pub non_collaborative: bool,
    pub sis_source_id: Option<String>,
    pub root_account_id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub single_tag: bool,
}

pub async fn group_set_node(pool: &PgPool, id: i64) -> Result<Option<GroupSetNode>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.name,c.group_limit,c.self_signup,c.auto_leader,c.non_collaborative,c.sis_source_id,
                c.root_account_id,c.context_id,c.context_type,
                (SELECT count(*)=1 AND bool_and(g.name=c.name) FROM groups g WHERE g.group_category_id=c.id) AS single_tag
         FROM group_categories c WHERE c.id=$1",
    ).bind(id).fetch_optional(pool).await
}

pub async fn set_groups(pool: &PgPool, id: i64, viewer: i64) -> Result<Vec<(i64, Option<String>, bool)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT g.id,g.name,EXISTS(SELECT 1 FROM group_memberships m WHERE m.group_id=g.id
          AND m.user_id=$2 AND m.workflow_state='accepted') FROM groups g
         WHERE g.group_category_id=$1 AND g.workflow_state='available'
         ORDER BY g.name COLLATE \"public\".\"und-u-kn-true\",g.id",
    ).bind(id).bind(viewer).fetch_all(pool).await
}

pub async fn user_updated_at(pool: &PgPool, id: i64) -> Result<NaiveDateTime, sqlx::Error> {
    sqlx::query_scalar("SELECT updated_at FROM users WHERE id=$1").bind(id).fetch_one(pool).await
}

pub async fn term_courses(pool:&PgPool,id:i64)->Result<Vec<(i64,Option<String>)>,sqlx::Error>{
    sqlx::query_as("SELECT id,name FROM courses WHERE enrollment_term_id=$1").bind(id).fetch_all(pool).await
}

pub async fn user_memberships(pool:&PgPool,id:i64)->Result<Vec<(i64,i64,String,NaiveDateTime,NaiveDateTime)>,sqlx::Error>{
    sqlx::query_as("SELECT id,group_id,workflow_state,created_at,updated_at FROM group_memberships WHERE user_id=$1").bind(id).fetch_all(pool).await
}

pub async fn user_enrollment_ids(pool:&PgPool,id:i64,connection:bool)->Result<Vec<(i64,i64,i64)>,sqlx::Error>{
    sqlx::query_as("SELECT e.id,e.course_id,e.root_account_id FROM enrollments e JOIN courses c ON c.id=e.course_id
         WHERE e.user_id=$1 AND ($2 OR (e.workflow_state <> 'deleted' AND c.workflow_state <> 'deleted')) ORDER BY e.id")
        .bind(id).bind(connection).fetch_all(pool).await
}

pub async fn section_grades(pool:&PgPool,section:i64,assignment:i64)->Result<Option<(bool,bool)>,sqlx::Error>{
    sqlx::query_as("SELECT COALESCE(bool_or(s.excused OR (s.score IS NOT NULL AND s.workflow_state='graded')),false),
           COALESCE(NOT bool_or((s.excused OR (s.score IS NOT NULL AND s.workflow_state='graded')) AND s.posted_at IS NULL),false)
         FROM assignments a JOIN course_sections cs ON cs.course_id=a.context_id AND cs.root_account_id=a.root_account_id
         LEFT JOIN enrollments e ON e.course_section_id=cs.id AND e.workflow_state<>'deleted' AND e.type<>'StudentViewEnrollment'
         LEFT JOIN submissions s ON s.user_id=e.user_id AND s.assignment_id=a.id
         WHERE cs.id=$1 AND a.id=$2 GROUP BY a.id").bind(section).bind(assignment).fetch_optional(pool).await
}


pub async fn user_differentiation_tags(pool:&PgPool,user:i64,course:i64)->Result<Vec<(i64,String)>,sqlx::Error>{
    sqlx::query_as("SELECT m.id,m.workflow_state FROM group_memberships m JOIN groups g ON g.id=m.group_id
        WHERE m.user_id=$1 AND m.workflow_state='accepted' AND g.workflow_state<>'deleted'
        AND g.context_type='Course' AND g.context_id=$2 AND g.non_collaborative")
        .bind(user).bind(course).fetch_all(pool).await
}

#[derive(sqlx::FromRow)]
pub struct BankComment {
    pub id: i64,
    pub course_id: i64,
    pub assignment_id: Option<i64>,
    pub comment: String,
    pub created_at: chrono::NaiveDateTime,
    pub updated_at: chrono::NaiveDateTime,
}

pub async fn bank_comments(pool: &PgPool, user: i64) -> Result<Vec<BankComment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, assignment_id, comment, created_at, updated_at
         FROM comment_bank_items WHERE user_id=$1 AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(user)
    .fetch_all(pool)
    .await
}

#[derive(sqlx::FromRow)]
pub struct ParticipantStatus {
    pub id: i64,
    pub workflow_state: String,
    pub posted: bool,
    pub summary_enabled: Option<bool>,
    pub show_pinned_entries: Option<bool>,
    pub has_unread_pinned_entry: Option<bool>,
}

pub async fn participant_statuses(
    pool: &PgPool,
    user: i64,
    courses: &[i64],
) -> Result<Vec<ParticipantStatus>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.id, p.workflow_state, p.summary_enabled, p.show_pinned_entries, p.has_unread_pinned_entry,
                EXISTS (SELECT 1 FROM discussion_entries e WHERE e.discussion_topic_id=t.id
                        AND e.user_id=$1 AND e.root_entry_id IS NULL AND e.workflow_state <> 'deleted') AS posted
         FROM discussion_topic_participants p JOIN discussion_topics t ON t.id=p.discussion_topic_id
         WHERE p.user_id=$1 AND t.context_type='Course' AND t.context_id=ANY($2)
           AND t.workflow_state IN ('active','unpublished')
         ORDER BY t.created_at DESC",
    )
    .bind(user)
    .bind(courses)
    .fetch_all(pool)
    .await
}
