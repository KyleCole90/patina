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
    pub sort_key_str: Option<String>,
    pub sort_key_i64: Option<i64>,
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
    sqlx::query_scalar("SELECT id FROM public.roles WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

/// Queries visible users in a course matching `CourseType#users_connection`
/// (`UserSearch.scope_for` / `UserSearch.for_user_in_context`).
pub async fn query_course_people_users(
    pool: &PgPool,
    q: &CourseUsersQuery<'_>,
) -> Result<Vec<CoursePeopleUserRow>, sqlx::Error> {
    let mut sql = String::with_capacity(2048);

    // Select sort expression for deterministic tie detection on untied ASC sorts.
    let (sort_expr_str, sort_expr_i64, order_clause) = match q.sort_field {
        "name" => (
            "NULL::text".to_string(),
            "NULL::bigint".to_string(),
            if q.sort_desc {
                r#"u.name COLLATE "public"."und-u-kn-true" DESC, u.id DESC"#
            } else {
                r#"u.name COLLATE "public"."und-u-kn-true" ASC, u.id ASC"#
            },
        ),
        "username" => (
            "NULL::text".to_string(),
            "NULL::bigint".to_string(),
            if q.sort_desc {
                r#"u.sortable_name COLLATE "public"."und-u-kn-true" DESC, u.id DESC"#
            } else {
                r#"u.sortable_name COLLATE "public"."und-u-kn-true" ASC, u.id ASC"#
            },
        ),
        "id" => (
            "NULL::text".to_string(),
            "NULL::bigint".to_string(),
            if q.sort_desc { "u.id DESC" } else { "u.id ASC" },
        ),
        "last_activity_at" => {
            let inner_dir = if q.sort_desc { "ASC" } else { "DESC" };
            let expr = format!(
                "(SELECT e2.last_activity_at FROM public.enrollments e2 \
                  WHERE e2.user_id = u.id AND e2.workflow_state <> 'deleted' \
                    AND e2.type <> 'ObserverEnrollment' AND e2.course_id = $1 \
                  ORDER BY e2.last_activity_at {inner_dir} NULLS LAST LIMIT 1)"
            );
            let ord = if q.sort_desc {
                "sort_ts ASC NULLS LAST, u.id DESC"
            } else {
                "sort_ts DESC NULLS LAST, u.id ASC"
            };
            // handled via special CTE below
            (expr, "NULL::bigint".to_string(), ord)
        }
        "total_activity_time" => {
            let expr = "(SELECT MAX(e2.total_activity_time)::bigint FROM public.enrollments e2 \
                         WHERE e2.user_id = u.id AND e2.workflow_state <> 'deleted' \
                           AND e2.course_id = $1)"
                .to_string();
            let ord = if q.sort_desc {
                "sort_key_i64 DESC NULLS LAST, u.id DESC"
            } else {
                "sort_key_i64 ASC NULLS LAST"
            };
            ("NULL::text".to_string(), expr, ord)
        }
        "section_name" => {
            let inner_dir = if q.sort_desc { "DESC" } else { "ASC" };
            let expr = format!(
                "(SELECT cs2.name FROM public.enrollments e2 \
                  LEFT JOIN public.course_sections cs2 ON e2.course_section_id = cs2.id \
                  WHERE e2.user_id = u.id AND e2.workflow_state <> 'deleted' \
                    AND e2.type <> 'ObserverEnrollment' AND e2.course_id = $1 \
                  ORDER BY cs2.name {inner_dir} NULLS LAST LIMIT 1)"
            );
            let ord = if q.sort_desc {
                "sort_key_str DESC NULLS LAST, u.id DESC"
            } else {
                "sort_key_str ASC NULLS LAST"
            };
            (expr, "NULL::bigint".to_string(), ord)
        }
        "role" => {
            let inner_dir = if q.sort_desc { "DESC" } else { "ASC" };
            let expr = format!(
                "(SELECT CASE \
                    WHEN e2.type = 'TeacherEnrollment' THEN 0::bigint \
                    WHEN e2.type = 'TaEnrollment' THEN 1::bigint \
                    WHEN e2.type = 'StudentEnrollment' THEN 2::bigint \
                    WHEN e2.type = 'ObserverEnrollment' THEN 3::bigint \
                    WHEN e2.type = 'DesignerEnrollment' THEN 4::bigint \
                    ELSE NULL END AS r \
                  FROM public.enrollments e2 \
                  WHERE e2.user_id = u.id AND e2.workflow_state <> 'deleted' \
                    AND e2.course_id = $1 \
                  ORDER BY r {inner_dir} NULLS LAST LIMIT 1)"
            );
            let ord = if q.sort_desc {
                "sort_key_i64 DESC NULLS LAST, u.id DESC"
            } else {
                "sort_key_i64 ASC NULLS LAST"
            };
            ("NULL::text".to_string(), expr, ord)
        }
        "sis_id" | "login_id" => {
            let col = if q.sort_field == "sis_id" {
                "p2.sis_user_id"
            } else {
                "p2.unique_id"
            };
            let del_filter = if q.sort_field == "login_id" {
                "AND p2.workflow_state <> 'deleted' "
            } else {
                ""
            };
            let expr = format!(
                r#"(SELECT {col} FROM public.pseudonyms p2
                    WHERE p2.user_id = u.id {del_filter}AND p2.account_id = $2
                    ORDER BY p2.workflow_state,
                             CASE WHEN p2.sis_user_id IS NOT NULL THEN 0 ELSE 1 END,
                             p2.unique_id COLLATE "public"."und-u-kn-true",
                             p2.position
                    LIMIT 1)"#
            );
            let ord = if q.sort_desc {
                "sort_key_str DESC NULLS LAST, u.id DESC"
            } else {
                "sort_key_str ASC NULLS LAST"
            };
            (expr, "NULL::bigint".to_string(), ord)
        }
        _ => (
            "NULL::text".to_string(),
            "NULL::bigint".to_string(),
            r#"u.sortable_name COLLATE "public"."und-u-kn-true" ASC, u.id ASC"#,
        ),
    };

    let is_last_act = q.sort_field == "last_activity_at";

    // Build visible user IDs CTE.
    sql.push_str(
        "WITH visible_users AS ( \
           SELECT DISTINCT u.id \
           FROM public.users u \
           INNER JOIN public.enrollments e ON e.user_id = u.id \
           WHERE e.course_id = $1 \
             AND e.type <> 'StudentViewEnrollment' ",
    );
    match q.visibility {
        VisibilityFilter::Full => {
            sql.push_str("AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted') ");
        }
        VisibilityFilter::Sections(_) => {
            sql.push_str(
                "AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted') \
                 AND e.course_section_id = ANY($3) ",
            );
        }
        VisibilityFilter::Limited => {
            sql.push_str(
                "AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
                 AND e.type IN ('StudentEnrollment', 'TeacherEnrollment', 'TaEnrollment', 'StudentViewEnrollment') ",
            );
        }
        VisibilityFilter::SectionsLimited(_) => {
            sql.push_str(
                "AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive') \
                 AND e.course_section_id = ANY($3) \
                 AND e.type IN ('StudentEnrollment', 'TeacherEnrollment', 'TaEnrollment', 'StudentViewEnrollment') ",
            );
        }
    }
    if q.role_ids.is_some() {
        sql.push_str("AND e.role_id = ANY($4) ");
    }
    sql.push_str(") ");

    if is_last_act {
        sql.push_str(&format!(
            "SELECT id, name, pronouns, avatar_image_url, avatar_image_source, avatar_state, \
                    NULL::text AS sort_key_str, NULL::bigint AS sort_key_i64 \
             FROM ( \
               SELECT u.id, u.name, u.pronouns, u.avatar_image_url, u.avatar_image_source, \
                      u.avatar_state, {sort_expr_str} AS sort_ts \
               FROM public.users u \
               INNER JOIN visible_users vu ON vu.id = u.id \
               WHERE 1=1 "
        ));
    } else {
        sql.push_str(&format!(
            "SELECT u.id, u.name, u.pronouns, u.avatar_image_url, u.avatar_image_source, \
                    u.avatar_state, {sort_expr_str} AS sort_key_str, {sort_expr_i64} AS sort_key_i64 \
             FROM public.users u \
             INNER JOIN visible_users vu ON vu.id = u.id \
             WHERE 1=1 "
        ));
    }

    if q.search_term.is_some() {
        sql.push_str("AND (LOWER(COALESCE(u.name, u.short_name, '')) LIKE LOWER($5) ");
        if q.search_id.is_some() {
            sql.push_str("OR u.id = $6 ");
        }
        if q.include_login_search {
            sql.push_str(
                "OR EXISTS (SELECT 1 FROM public.pseudonyms ps \
                   WHERE ps.user_id = u.id AND ps.account_id = $2 \
                     AND ps.workflow_state = 'active' \
                     AND LOWER(ps.unique_id) LIKE LOWER($5)) ",
            );
        }
        if q.include_sis_search {
            sql.push_str(
                "OR EXISTS (SELECT 1 FROM public.pseudonyms ps \
                   WHERE ps.user_id = u.id AND ps.account_id = $2 \
                     AND ps.workflow_state IN ('active', 'suspended') \
                     AND (LOWER(ps.sis_user_id) LIKE LOWER($5) \
                          OR LOWER(ps.integration_id) LIKE LOWER($5))) ",
            );
        }
        if q.include_email_search {
            sql.push_str(
                "OR EXISTS (SELECT 1 FROM public.communication_channels cc \
                   WHERE cc.user_id = u.id AND cc.path_type = 'email' \
                     AND cc.workflow_state IN ('active', 'unconfirmed') \
                     AND LOWER(cc.path) LIKE LOWER($5)) ",
            );
        }
        sql.push_str(") ");
    }

    if is_last_act {
        sql.push_str(&format!(") u ORDER BY {order_clause} LIMIT $7"));
    } else {
        sql.push_str(&format!("ORDER BY {order_clause} LIMIT $7"));
    }

    let empty_i64: &[i64] = &[];
    let sec_ids: &[i64] = match q.visibility {
        VisibilityFilter::Sections(s) | VisibilityFilter::SectionsLimited(s) => s,
        _ => empty_i64,
    };
    let role_ids: &[i64] = q.role_ids.unwrap_or(empty_i64);
    let pat = q.search_term.map(|t| {
        let esc = t
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        format!("%{esc}%")
    });

    sqlx::query_as(&sql)
        .bind(q.course_id)
        .bind(q.root_account_id)
        .bind(sec_ids)
        .bind(role_ids)
        .bind(pat.as_deref().unwrap_or(""))
        .bind(q.search_id.unwrap_or(-1))
        .bind(q.limit)
        .fetch_all(pool)
        .await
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
           FROM public.pseudonyms p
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
         FROM public.enrollments e \
         INNER JOIN public.courses c ON c.id = e.course_id \
         INNER JOIN public.enrollment_states es ON es.enrollment_id = e.id \
         INNER JOIN public.course_sections cs ON cs.id = e.course_section_id \
         LEFT JOIN public.roles r ON r.id = e.role_id \
         LEFT JOIN public.users au ON au.id = e.associated_user_id \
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

/// The first course roster page in `UserSearch.order_scope`'s own SQL for an
/// ascending `section_name` or `role` sort (no ORDER BY tie-breaker), for a
/// viewer with full roster visibility, no search and no role filter. The
/// course id is inlined as Rails inlines it, so Postgres plans and orders the
/// ties the same way.
pub async fn course_people_rails_order(
    pool: &PgPool,
    course_id: i64,
    sort_field: &str,
) -> Result<Vec<CoursePeopleUserRow>, sqlx::Error> {
    use sqlx::Row;
    let c = course_id;
    let sub = match sort_field {
        "section_name" => format!(
            "(SELECT course_sections.name FROM \"public\".\"enrollments\" LEFT JOIN \"public\".\"course_sections\" \
             ON enrollments.course_section_id = course_sections.id WHERE enrollments.user_id = users.id \
             AND enrollments.workflow_state <> 'deleted' AND enrollments.type <> 'ObserverEnrollment' \
             AND enrollments.course_id = {c} ORDER BY course_sections.name ASC NULLS LAST LIMIT 1) AS section_name"
        ),
        _ => format!(
            "(SELECT CASE WHEN type = 'TeacherEnrollment' THEN 0 WHEN type = 'TaEnrollment' THEN 1 \
             WHEN type = 'StudentEnrollment' THEN 2 WHEN type = 'ObserverEnrollment' THEN 3 \
             WHEN type = 'DesignerEnrollment' THEN 4 ELSE NULL END as role FROM \"public\".\"enrollments\" \
             WHERE enrollments.user_id = users.id AND enrollments.workflow_state <> 'deleted' \
             AND enrollments.course_id = {c} ORDER BY role ASC NULLS LAST LIMIT 1) AS role"
        ),
    };
    let key = if sort_field == "section_name" { "section_name" } else { "role" };
    let sql = format!(
        "SELECT DISTINCT users.*, {sub} FROM \"public\".\"users\" INNER JOIN \"public\".\"enrollments\" \
         ON \"users\".\"id\" = \"enrollments\".\"user_id\" WHERE \"enrollments\".\"course_id\" = {c} \
         AND (enrollments.workflow_state NOT IN ('rejected', 'completed', 'deleted')) \
         AND (enrollments.type <> 'StudentViewEnrollment') ORDER BY {key} LIMIT 20 OFFSET 0"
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
                sort_key_str: if key == "section_name" { r.try_get(key)? } else { None },
                sort_key_i64: if key == "role" { r.try_get::<Option<i32>, _>(key)?.map(i64::from) } else { None },
            })
        })
        .collect()
}
