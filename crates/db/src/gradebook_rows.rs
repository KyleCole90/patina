//! Database rows and queries for the `gradebook` route group:
//! `custom_gradebook_columns`, `custom_gradebook_column_data`,
//! `gradebook_filters`, `late_policies`, `gradebook_csvs`, `gradebook_uploads`,
//! `user_preference_values`, `scores` (final grade overrides),
//! `custom_grade_statuses`, `standard_grade_statuses`, `gradebook_user_ids`,
//! `gradebook_grading_period_assignments`, and `gradebook_history`.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};

// ---------------------------------------------------------------------------
// Core context rows (courses, accounts, users, enrollments)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct CourseRow {
    pub id: i64,
    pub name: Option<String>,
    pub course_code: Option<String>,
    pub sis_source_id: Option<String>,
    pub workflow_state: String,
    pub account_id: i64,
    pub root_account_id: i64,
    pub enrollment_term_id: i64,
    pub start_at: Option<NaiveDateTime>,
    pub conclude_at: Option<NaiveDateTime>,
    pub settings: Option<String>,
    pub group_weighting_scheme: Option<String>,
    pub grading_standard_id: Option<i64>,
    pub time_zone: Option<String>,
    pub restrict_enrollments_to_course_dates: Option<bool>,
    pub term_end_at: Option<NaiveDateTime>,
    pub account_settings: Option<String>,
    pub root_account_settings: Option<String>,
}

const COURSE_SELECT: &str = "
    SELECT c.id, c.name, c.course_code, c.sis_source_id, c.workflow_state,
           c.account_id, c.root_account_id, c.enrollment_term_id,
           c.start_at, c.conclude_at, c.settings, c.group_weighting_scheme,
           c.grading_standard_id,
           c.time_zone, c.restrict_enrollments_to_course_dates,
           et.end_at AS term_end_at,
           acc.settings AS account_settings,
           root.settings AS root_account_settings
    FROM courses c
    LEFT JOIN enrollment_terms et ON et.id = c.enrollment_term_id
    LEFT JOIN accounts acc ON acc.id = c.account_id
    LEFT JOIN accounts root ON root.id = c.root_account_id
";

pub async fn find_course_by_id(pool: &PgPool, id: i64) -> Result<Option<CourseRow>, sqlx::Error> {
    sqlx::query_as(&format!("{COURSE_SELECT} WHERE c.id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await
}

pub async fn find_course_by_sis(
    pool: &PgPool,
    root_account_id: i64,
    sis_id: &str,
) -> Result<Option<CourseRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{COURSE_SELECT} WHERE c.root_account_id = $1 AND c.sis_source_id = $2
         AND c.workflow_state <> 'deleted' LIMIT 1"
    ))
    .bind(root_account_id)
    .bind(sis_id)
    .fetch_optional(pool)
    .await
}

/// Account chain IDs from `account_id` up to its root account.
pub async fn account_chain_ids(pool: &PgPool, account_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH RECURSIVE chain AS (
            SELECT id, parent_account_id, 0 AS depth FROM accounts WHERE id = $1
            UNION ALL
            SELECT a.id, a.parent_account_id, chain.depth + 1
            FROM accounts a JOIN chain ON a.id = chain.parent_account_id
         )
         SELECT id FROM chain ORDER BY depth",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

/// Account chain `settings` YAML strings from `account_id` up to its root account.
pub async fn account_chain_settings(
    pool: &PgPool,
    account_id: i64,
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "WITH RECURSIVE chain AS (
            SELECT id, parent_account_id, settings, 0 AS depth FROM accounts WHERE id = $1
            UNION ALL
            SELECT a.id, a.parent_account_id, a.settings, chain.depth + 1
            FROM accounts a JOIN chain ON a.id = chain.parent_account_id
         )
         SELECT id, settings FROM chain ORDER BY depth",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

// ---------------------------------------------------------------------------
// User preferences (`users.preferences` + `user_preference_values`)
// ---------------------------------------------------------------------------

pub async fn user_preferences(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT preferences FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

pub async fn update_user_preferences(
    pool: &PgPool,
    user_id: i64,
    preferences_yaml: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query("UPDATE users SET preferences = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(user_id)?)
        .bind(preferences_yaml)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn get_user_pref_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key: Option<&str>,
) -> Result<Option<String>, sqlx::Error> {
    match sub_key {
        Some(sk) => {
            sqlx::query_scalar(
                "SELECT value FROM user_preference_values
                 WHERE user_id = $1 AND key = $2 AND sub_key = $3 LIMIT 1",
            )
            .bind(user_id)
            .bind(key)
            .bind(sk)
            .fetch_optional(pool)
            .await
            .map(Option::flatten)
        }
        None => {
            sqlx::query_scalar(
                "SELECT value FROM user_preference_values
                 WHERE user_id = $1 AND key = $2 AND sub_key IS NULL LIMIT 1",
            )
            .bind(user_id)
            .bind(key)
            .fetch_optional(pool)
            .await
            .map(Option::flatten)
        }
    }
}

pub async fn upsert_user_pref_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key: Option<&str>,
    value_yaml: &str,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    match sub_key {
        Some(sk) => {
            sqlx::query(
                "INSERT INTO user_preference_values (user_id, key, sub_key, value)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (user_id, key, sub_key) DO UPDATE SET value = EXCLUDED.value",
            )
            .bind(scope.stored(user_id)?)
            .bind(key)
            .bind(sk)
            .bind(value_yaml)
            .execute(&mut *scope.tx)
            .await
            .map(drop)
        }
        None => {
            sqlx::query(
                "INSERT INTO user_preference_values (user_id, key, sub_key, value)
                 VALUES ($1, $2, NULL, $3)
                 ON CONFLICT (user_id, key) WHERE sub_key IS NULL DO UPDATE SET value = EXCLUDED.value",
            )
            .bind(scope.stored(user_id)?)
            .bind(key)
            .bind(value_yaml)
            .execute(&mut *scope.tx)
            .await
            .map(drop)
        }
    }

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn delete_user_pref_value(
    pool: &PgPool,
    user_id: i64,
    key: &str,
    sub_key: Option<&str>,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    match sub_key {
        Some(sk) => {
            sqlx::query(
                "DELETE FROM user_preference_values
                 WHERE user_id = $1 AND key = $2 AND sub_key = $3",
            )
            .bind(scope.stored(user_id)?)
            .bind(key)
            .bind(sk)
            .execute(&mut *scope.tx)
            .await
            .map(drop)
        }
        None => {
            sqlx::query(
                "DELETE FROM user_preference_values
                 WHERE user_id = $1 AND key = $2 AND sub_key IS NULL",
            )
            .bind(scope.stored(user_id)?)
            .bind(key)
            .execute(&mut *scope.tx)
            .await
            .map(drop)
        }
    }

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

// ---------------------------------------------------------------------------
// Enrollment visibility (`Course#section_visibilities_for` & `students_visible_to`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct VisibilityEnrollmentRow {
    pub course_section_id: i64,
    pub limit_privileges_to_course_section: bool,
    pub r#type: String,
    pub associated_user_id: Option<i64>,
    pub workflow_state: String,
    pub temporary_enrollment_pairing_id: Option<i64>,
    pub es_state: Option<String>,
}

pub async fn user_course_visibilities(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<VisibilityEnrollmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.course_section_id,
                COALESCE(e.limit_privileges_to_course_section, false) AS limit_privileges_to_course_section,
                e.type, e.associated_user_id, e.workflow_state,
                e.temporary_enrollment_pairing_id,
                es.state AS es_state
         FROM enrollments e
         LEFT JOIN enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1 AND e.user_id = $2
           AND e.workflow_state NOT IN ('deleted', 'rejected', 'inactive')",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// Filter parameters computed from `Course#apply_enrollment_visibility`.
#[derive(Clone, Debug)]
pub struct EnrollmentVisibilityFilter {
    pub allow_student_view: bool,
    pub allow_inactive: bool,
    pub allow_completed: bool,
    /// `None` = full/limited (all sections); `Some(ids)` = sections-only (`ids` may be empty -> none).
    pub section_ids: Option<Vec<i64>>,
    /// `Some(user_ids)` for `:restricted` visibility (observer / own user only).
    pub restricted_user_ids: Option<Vec<i64>>,
    pub none: bool,
}

impl EnrollmentVisibilityFilter {
    pub fn from_rights(
        user_id: i64,
        visibilities: &[VisibilityEnrollmentRow],
        has_read_roster: bool,
        has_admin: bool,
    ) -> Self {
        let active_vis: Vec<&VisibilityEnrollmentRow> = visibilities
            .iter()
            .filter(|v| {
                if v.temporary_enrollment_pairing_id.is_some() {
                    v.es_state.as_deref() == Some("active")
                } else {
                    true
                }
            })
            .collect();

        let limited_to_section = !active_vis.is_empty()
            && active_vis.iter().all(|v| v.limit_privileges_to_course_section);

        enum Level {
            Full,
            Limited,
            Sections,
            SectionsLimited,
            Restricted,
        }
        let level = if !has_read_roster && !has_admin {
            Level::Restricted
        } else if limited_to_section {
            if has_admin { Level::Sections } else { Level::SectionsLimited }
        } else if has_admin {
            Level::Full
        } else {
            Level::Limited
        };

        let is_admin_or_sv = active_vis.iter().any(|v| {
            matches!(
                v.r#type.as_str(),
                "TeacherEnrollment" | "TaEnrollment" | "DesignerEnrollment" | "StudentViewEnrollment"
            )
        });
        let allow_student_view = matches!(level, Level::Full) || is_admin_or_sv;
        let can_see_inactive_or_completed = matches!(level, Level::Full | Level::Sections);

        match level {
            Level::Full | Level::Limited => Self {
                allow_student_view,
                allow_inactive: can_see_inactive_or_completed,
                allow_completed: can_see_inactive_or_completed,
                section_ids: None,
                restricted_user_ids: None,
                none: false,
            },
            Level::Sections | Level::SectionsLimited => {
                let sids: Vec<i64> = active_vis.iter().map(|v| v.course_section_id).collect();
                Self {
                    allow_student_view,
                    allow_inactive: can_see_inactive_or_completed,
                    allow_completed: can_see_inactive_or_completed,
                    section_ids: Some(sids),
                    restricted_user_ids: None,
                    none: false,
                }
            }
            Level::Restricted => {
                let mut uids: Vec<i64> =
                    active_vis.iter().filter_map(|v| v.associated_user_id).collect();
                uids.push(user_id);
                uids.sort_unstable();
                uids.dedup();
                Self {
                    allow_student_view,
                    allow_inactive: false,
                    allow_completed: false,
                    section_ids: None,
                    restricted_user_ids: Some(uids),
                    none: false,
                }
            }
        }
    }
}

/// Returns visible student `user_id`s matching `Course#students_visible_to(user, include:)`.
pub async fn visible_student_user_ids(
    pool: &PgPool,
    course_id: i64,
    include_inactive: bool,
    include_completed: bool,
    vis: &EnrollmentVisibilityFilter,
) -> Result<Vec<i64>, sqlx::Error> {
    if vis.none {
        return Ok(vec![]);
    }
    let mut states: Vec<&'static str> = vec!["active", "invited"];
    if include_inactive && vis.allow_inactive {
        states.push("inactive");
    }
    if include_completed && vis.allow_completed {
        states.push("completed");
    }
    let mut q = QueryBuilder::<Postgres>::new(
        "SELECT DISTINCT e.user_id FROM enrollments e
         WHERE e.course_id = ",
    );
    q.push_bind(course_id);
    q.push(" AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')");
    q.push(" AND e.workflow_state = ANY(");
    q.push_bind(states);
    q.push(")");
    if !vis.allow_student_view {
        q.push(" AND e.type <> 'StudentViewEnrollment'");
    }
    if let Some(ref sids) = vis.section_ids {
        q.push(" AND e.course_section_id = ANY(");
        q.push_bind(sids.clone());
        q.push(")");
    }
    if let Some(ref uids) = vis.restricted_user_ids {
        q.push(" AND e.user_id = ANY(");
        q.push_bind(uids.clone());
        q.push(")");
    }
    q.build_query_scalar().fetch_all(pool).await
}

// ---------------------------------------------------------------------------
// Custom Gradebook Columns & Column Data
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct CustomColumnRow {
    pub id: i64,
    pub title: String,
    pub position: i32,
    pub workflow_state: String,
    pub course_id: i64,
    pub teacher_notes: bool,
    pub read_only: bool,
    pub root_account_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

const CUSTOM_COL_SELECT: &str = "
    SELECT id, title, position, workflow_state, course_id,
           teacher_notes, read_only, root_account_id, created_at, updated_at
    FROM custom_gradebook_columns
";

pub async fn list_custom_columns(
    pool: &PgPool,
    course_id: i64,
    include_hidden: bool,
) -> Result<Vec<CustomColumnRow>, sqlx::Error> {
    let state_cond = if include_hidden {
        "workflow_state != 'deleted'"
    } else {
        "workflow_state = 'active'"
    };
    sqlx::query_as(&format!(
        "{CUSTOM_COL_SELECT} WHERE course_id = $1 AND {state_cond} ORDER BY position ASC, id ASC"
    ))
    .bind(course_id)
    .fetch_all(pool)
    .await
}

pub async fn find_custom_column(
    pool: &PgPool,
    course_id: i64,
    id: i64,
    include_hidden: bool,
) -> Result<Option<CustomColumnRow>, sqlx::Error> {
    let state_cond = if include_hidden {
        "workflow_state != 'deleted'"
    } else {
        "workflow_state = 'active'"
    };
    sqlx::query_as(&format!(
        "{CUSTOM_COL_SELECT} WHERE course_id = $1 AND id = $2 AND {state_cond}"
    ))
    .bind(course_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn find_custom_columns_by_ids(
    pool: &PgPool,
    course_id: i64,
    ids: &[i64],
) -> Result<Vec<CustomColumnRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{CUSTOM_COL_SELECT} WHERE course_id = $1 AND id = ANY($2)"
    ))
    .bind(course_id)
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn find_teacher_notes_column(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<CustomColumnRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "{CUSTOM_COL_SELECT} WHERE course_id = $1 AND workflow_state != 'deleted'
         AND teacher_notes = TRUE ORDER BY position ASC, id ASC LIMIT 1"
    ))
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

pub async fn create_custom_column(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    title: &str,
    position: Option<i32>,
    workflow_state: &str,
    teacher_notes: bool,
    read_only: bool,
    now: NaiveDateTime,
) -> Result<CustomColumnRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let pos = match position {
        Some(p) => p,
        None => {
            let max_pos: Option<i32> = sqlx::query_scalar(
                "SELECT MAX(position) FROM custom_gradebook_columns WHERE course_id = $1",
            )
            .bind(scope.stored(course_id)?)
            .fetch_one(&mut *scope.tx)
            .await?;
            max_pos.unwrap_or(0) + 1
        }
    };
    let row: CustomColumnRow = sqlx::query_as(
        "INSERT INTO custom_gradebook_columns
           (title, position, workflow_state, course_id, teacher_notes, read_only,
            root_account_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $8)
         RETURNING id, title, position, workflow_state, course_id,
                   teacher_notes, read_only, root_account_id, created_at, updated_at",
    )
    .bind(title)
    .bind(pos)
    .bind(workflow_state)
    .bind(scope.stored(course_id)?)
    .bind(teacher_notes)
    .bind(read_only)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await?;
    let mut __res = row;
    __res.id = scope.returned(__res.id)?;
    __res.course_id = scope.returned(__res.course_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_custom_column(
    pool: &PgPool,
    id: i64,
    title: &str,
    position: i32,
    workflow_state: &str,
    teacher_notes: bool,
    read_only: bool,
    now: NaiveDateTime,
) -> Result<CustomColumnRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: CustomColumnRow = {
    sqlx::query_as(
        "UPDATE custom_gradebook_columns
         SET title = $2, position = $3, workflow_state = $4,
             teacher_notes = $5, read_only = $6, updated_at = $7
         WHERE id = $1
         RETURNING id, title, position, workflow_state, course_id,
                   teacher_notes, read_only, root_account_id, created_at, updated_at",
    )
    .bind(scope.stored(id)?)
    .bind(title)
    .bind(position)
    .bind(workflow_state)
    .bind(teacher_notes)
    .bind(read_only)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.course_id = scope.returned(__res.course_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn soft_delete_custom_column(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<CustomColumnRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: CustomColumnRow = {
    sqlx::query_as(
        "UPDATE custom_gradebook_columns
         SET workflow_state = 'deleted', updated_at = $2
         WHERE id = $1
         RETURNING id, title, position, workflow_state, course_id,
                   teacher_notes, read_only, root_account_id, created_at, updated_at",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.course_id = scope.returned(__res.course_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// `acts_as_list` `update_order(order)` on `custom_gradebook_columns` scoped by
/// `course_id`, on the course's shard. The `WHEN "id"=` arms carry the ids as
/// given (login-relative), so on another shard only the shift arms match.
pub async fn reorder_custom_columns(
    pool: &PgPool,
    course_id: i64,
    ordered_ids: &[i64],
    _now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut done: Vec<i64> = Vec::new();
    let mut updates: Vec<String> = Vec::new();
    for &id in ordered_ids {
        if id <= 0 || done.contains(&id) {
            continue;
        }
        done.push(id);
        updates.push(format!("WHEN \"id\"={id} THEN {}", done.len()));
    }
    if updates.is_empty() {
        return Ok(());
    }
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let course = scope.stored(course_id)?;
    let stored_ids = scope.stored_slice(&done)?;
    let moving: Vec<Option<i32>> = sqlx::query_scalar(
        "SELECT position FROM custom_gradebook_columns WHERE course_id = $1 AND id = ANY($2) ORDER BY position ASC, id ASC",
    )
    .bind(course)
    .bind(&stored_ids)
    .fetch_all(&mut *scope.tx)
    .await?;
    let n = moving.len();
    for (index, position) in moving.iter().enumerate() {
        let Some(position) = position else { continue };
        updates.push(format!("WHEN position<={position} THEN position+{}", n - index));
    }
    sqlx::query(&format!(
        "UPDATE custom_gradebook_columns SET position=CASE {} ELSE position END WHERE course_id = $1",
        updates.join(" ")
    ))
    .bind(course)
    .execute(&mut *scope.tx)
    .await?;
    scope.tx.commit().await?;
    Ok(())
}

#[derive(Clone, Debug, FromRow)]
pub struct CustomColumnDatumRow {
    pub id: i64,
    pub content: String,
    pub user_id: i64,
    pub custom_gradebook_column_id: i64,
}

pub async fn list_custom_column_data(
    pool: &PgPool,
    column_id: i64,
    allowed_user_ids: &[i64],
) -> Result<Vec<CustomColumnDatumRow>, sqlx::Error> {
    if allowed_user_ids.is_empty() {
        return Ok(vec![]);
    }
    let sql = "SELECT id, content, user_id, custom_gradebook_column_id
         FROM custom_gradebook_column_data
         WHERE custom_gradebook_column_id = $1 AND user_id = ANY($2)
         ORDER BY id ASC";
    let shard = canvas_core::id::GlobalId(column_id).shard();
    if shard == 0 {
        return sqlx::query_as(sql).bind(column_id).bind(allowed_user_ids).fetch_all(pool).await;
    }
    // Rails filters the column's shard by the login-relative student ids as
    // raw integers (`where(user_id: student_ids)` is not translated there)
    let login = crate::shards::default_shard_id(pool).await?;
    let mut tx = crate::shards::read_on(pool, Some(shard)).await?;
    let rows: Vec<CustomColumnDatumRow> = sqlx::query_as(sql)
        .bind(canvas_core::id::GlobalId(column_id).local())
        .bind(allowed_user_ids)
        .fetch_all(&mut *tx)
        .await?;
    rows.into_iter()
        .map(|r| {
            Ok(CustomColumnDatumRow {
                id: crate::shards::relative_to(r.id, shard, login)?,
                // the stored user ids are the raw login-relative ones Rails wrote
                user_id: r.user_id,
                custom_gradebook_column_id: crate::shards::relative_to(r.custom_gradebook_column_id, shard, login)?,
                content: r.content,
            })
        })
        .collect()
}

/// `user_id_untranslated`: `custom_gradebook_column_data.find_or_initialize_by(user_id: user.id)`
/// writes the login-relative integer as is on the column's shard.
pub async fn upsert_custom_column_datum(
    pool: &PgPool,
    column_id: i64,
    user_id: i64,
    user_id_untranslated: bool,
    content: &str,
    root_account_id: i64,
    now: NaiveDateTime,
) -> Result<CustomColumnDatumRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, column_id).await?;
    let user_bind = if user_id_untranslated { user_id } else { scope.stored(user_id)? };
    let mut __res: CustomColumnDatumRow = {
    sqlx::query_as(
        "INSERT INTO custom_gradebook_column_data
           (custom_gradebook_column_id, user_id, content, root_account_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $5)
         ON CONFLICT (custom_gradebook_column_id, user_id)
         DO UPDATE SET content = EXCLUDED.content, updated_at = EXCLUDED.updated_at
         RETURNING id, content, user_id, custom_gradebook_column_id",
    )
    .bind(scope.stored(column_id)?)
    .bind(user_bind)
    .bind(content)
    .bind(scope.stored(root_account_id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.user_id = if user_id_untranslated { user_id } else { scope.returned(__res.user_id)? };
    __res.custom_gradebook_column_id = scope.returned(__res.custom_gradebook_column_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn delete_custom_column_datum(
    pool: &PgPool,
    column_id: i64,
    user_id: i64,
    user_id_untranslated: bool,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, column_id).await?;
    let user_bind = if user_id_untranslated { user_id } else { scope.stored(user_id)? };
    let __res = {
    sqlx::query(
        "DELETE FROM custom_gradebook_column_data
         WHERE custom_gradebook_column_id = $1 AND user_id = $2",
    )
    .bind(scope.stored(column_id)?)
    .bind(user_bind)
    .execute(&mut *scope.tx)
    .await
    .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

// ---------------------------------------------------------------------------
// Progress creation (for bulk custom column updates & gradebook CSVs)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct ProgressRow {
    pub id: i64,
    pub context_id: i64,
    pub context_type: String,
    pub user_id: Option<i64>,
    pub tag: String,
    pub completion: Option<f64>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub message: Option<String>,
    pub results: Option<String>,
}

pub async fn create_progress(
    conn: &mut sqlx::PgConnection,
    context_id: i64,
    context_type: &str,
    user_id: Option<i64>,
    tag: &str,
    now: NaiveDateTime,
) -> Result<ProgressRow, sqlx::Error> {
    sqlx::query_as(
        "INSERT INTO progresses
           (context_id, context_type, user_id, tag, workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, 'queued', $5, $5)
         RETURNING id, context_id, context_type, user_id, tag, completion,
                   workflow_state, created_at, updated_at, message, results",
    )
    .bind(context_id)
    .bind(context_type)
    .bind(user_id)
    .bind(tag)
    .bind(now)
    .fetch_one(conn)
    .await
}

pub async fn find_progress(pool: &PgPool, id: i64) -> Result<Option<ProgressRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, user_id, tag, completion,
                workflow_state, created_at, updated_at, message, results
         FROM progresses
         WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn set_progress_delayed_job_id(
    conn: &mut sqlx::PgConnection,
    id: i64,
    delayed_job_id: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE progresses
         SET delayed_job_id = $2, updated_at = $3
         WHERE id = $1",
    )
    .bind(id)
    .bind(delayed_job_id)
    .bind(now)
    .execute(conn)
    .await
    .map(drop)
}

pub async fn last_progress_by_tag(
    pool: &PgPool,
    context_id: i64,
    context_type: &str,
    tag: &str,
) -> Result<Option<ProgressRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, user_id, tag, completion,
                workflow_state, created_at, updated_at, message, results
         FROM progresses
         WHERE context_id = $1 AND context_type = $2 AND tag = $3
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(context_id)
    .bind(context_type)
    .bind(tag)
    .fetch_optional(pool)
    .await
}

// ---------------------------------------------------------------------------
// Gradebook Filters (`gradebook_filters`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct GradebookFilterRow {
    pub id: i64,
    pub course_id: i64,
    pub user_id: i64,
    pub name: String,
    pub payload: String, // cast jsonb::text
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

pub async fn list_gradebook_filters(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<GradebookFilterRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, user_id, name, payload::text AS payload, created_at, updated_at
         FROM gradebook_filters
         WHERE course_id = $1 AND user_id = $2
         ORDER BY created_at ASC",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn find_gradebook_filter(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    id: i64,
) -> Result<Option<GradebookFilterRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, course_id, user_id, name, payload::text AS payload, created_at, updated_at
         FROM gradebook_filters
         WHERE id = $1 AND course_id = $2 AND user_id = $3",
    )
    .bind(id)
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn create_gradebook_filter(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    name: &str,
    payload_json: &str,
    now: NaiveDateTime,
) -> Result<GradebookFilterRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let mut __res: GradebookFilterRow = {
    sqlx::query_as(
        "INSERT INTO gradebook_filters (course_id, user_id, name, payload, created_at, updated_at)
         VALUES ($1, $2, $3, $4::jsonb, $5, $5)
         RETURNING id, course_id, user_id, name, payload::text AS payload, created_at, updated_at",
    )
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(user_id)?)
    .bind(name)
    .bind(payload_json)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.course_id = scope.returned(__res.course_id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_gradebook_filter(
    pool: &PgPool,
    id: i64,
    name: &str,
    payload_json: &str,
    now: NaiveDateTime,
) -> Result<GradebookFilterRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: GradebookFilterRow = {
    sqlx::query_as(
        "UPDATE gradebook_filters
         SET name = $2, payload = $3::jsonb, updated_at = $4
         WHERE id = $1
         RETURNING id, course_id, user_id, name, payload::text AS payload, created_at, updated_at",
    )
    .bind(scope.stored(id)?)
    .bind(name)
    .bind(payload_json)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.course_id = scope.returned(__res.course_id)?;
    __res.user_id = scope.returned(__res.user_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn delete_gradebook_filter(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("DELETE FROM gradebook_filters WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

// ---------------------------------------------------------------------------
// Late Policy (`late_policies`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct LatePolicyRow {
    pub id: i64,
    pub course_id: i64,
    pub missing_submission_deduction_enabled: bool,
    pub missing_submission_deduction: f64,
    pub late_submission_deduction_enabled: bool,
    pub late_submission_deduction: f64,
    pub late_submission_interval: String,
    pub late_submission_minimum_percent_enabled: bool,
    pub late_submission_minimum_percent: f64,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub root_account_id: Option<i64>,
}

const LATE_POLICY_SELECT: &str = "
    SELECT id, course_id, missing_submission_deduction_enabled,
           missing_submission_deduction::float8 AS missing_submission_deduction,
           late_submission_deduction_enabled,
           late_submission_deduction::float8 AS late_submission_deduction,
           late_submission_interval,
           late_submission_minimum_percent_enabled,
           late_submission_minimum_percent::float8 AS late_submission_minimum_percent,
           created_at, updated_at, root_account_id
    FROM late_policies
";

pub async fn find_late_policy(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<LatePolicyRow>, sqlx::Error> {
    sqlx::query_as(&format!("{LATE_POLICY_SELECT} WHERE course_id = $1 LIMIT 1"))
        .bind(course_id)
        .fetch_optional(pool)
        .await
}

pub async fn create_late_policy(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    missing_enabled: bool,
    missing_deduction: f64,
    late_enabled: bool,
    late_deduction: f64,
    late_interval: &str,
    min_enabled: bool,
    min_percent: f64,
    now: NaiveDateTime,
) -> Result<LatePolicyRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?;
    let mut __res: LatePolicyRow = {
    sqlx::query_as(
        "INSERT INTO late_policies (
            course_id, root_account_id,
            missing_submission_deduction_enabled, missing_submission_deduction,
            late_submission_deduction_enabled, late_submission_deduction,
            late_submission_interval,
            late_submission_minimum_percent_enabled, late_submission_minimum_percent,
            created_at, updated_at
         ) VALUES ($1, $2, $3, ($4::float8)::numeric, $5, ($6::float8)::numeric, $7, $8, ($9::float8)::numeric, $10, $10)
         RETURNING id, course_id, missing_submission_deduction_enabled,
                   missing_submission_deduction::float8 AS missing_submission_deduction,
                   late_submission_deduction_enabled,
                   late_submission_deduction::float8 AS late_submission_deduction,
                   late_submission_interval,
                   late_submission_minimum_percent_enabled,
                   late_submission_minimum_percent::float8 AS late_submission_minimum_percent,
                   created_at, updated_at, root_account_id",
    )
    .bind(scope.stored(course_id)?)
    .bind(scope.stored(root_account_id)?)
    .bind(missing_enabled)
    .bind(missing_deduction)
    .bind(late_enabled)
    .bind(late_deduction)
    .bind(late_interval)
    .bind(min_enabled)
    .bind(min_percent)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.course_id = scope.returned(__res.course_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn update_late_policy(
    pool: &PgPool,
    id: i64,
    missing_enabled: bool,
    missing_deduction: f64,
    late_enabled: bool,
    late_deduction: f64,
    late_interval: &str,
    min_enabled: bool,
    min_percent: f64,
    now: NaiveDateTime,
) -> Result<LatePolicyRow, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: LatePolicyRow = {
    sqlx::query_as(
        "UPDATE late_policies SET
            missing_submission_deduction_enabled = $2,
            missing_submission_deduction = ($3::float8)::numeric,
            late_submission_deduction_enabled = $4,
            late_submission_deduction = ($5::float8)::numeric,
            late_submission_interval = $6,
            late_submission_minimum_percent_enabled = $7,
            late_submission_minimum_percent = ($8::float8)::numeric,
            updated_at = $9
         WHERE id = $1
         RETURNING id, course_id, missing_submission_deduction_enabled,
                   missing_submission_deduction::float8 AS missing_submission_deduction,
                   late_submission_deduction_enabled,
                   late_submission_deduction::float8 AS late_submission_deduction,
                   late_submission_interval,
                   late_submission_minimum_percent_enabled,
                   late_submission_minimum_percent::float8 AS late_submission_minimum_percent,
                   created_at, updated_at, root_account_id",
    )
    .bind(scope.stored(id)?)
    .bind(missing_enabled)
    .bind(missing_deduction)
    .bind(late_enabled)
    .bind(late_deduction)
    .bind(late_interval)
    .bind(min_enabled)
    .bind(min_percent)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.course_id = scope.returned(__res.course_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn course_has_published_assignments(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM assignments
            WHERE context_id = $1 AND context_type = 'Course'
              AND workflow_state = 'published' AND type = 'Assignment'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

// ---------------------------------------------------------------------------
// Gradebook User IDs (`lib/gradebook_user_ids.rb`)
// ---------------------------------------------------------------------------

pub struct UserIdsQuery<'a> {
    pub course_id: i64,
    pub include_inactive: bool,
    pub include_concluded: bool,
    pub vis: &'a EnrollmentVisibilityFilter,
    pub group_ids: &'a [i64],
    pub descending: bool,
}

fn push_gradebook_students_base<'a>(
    q: &mut QueryBuilder<'a, Postgres>,
    params: &'a UserIdsQuery<'a>,
) {
    let mut states: Vec<&'static str> = vec!["active", "invited"];
    if params.include_inactive && params.vis.allow_inactive {
        states.push("inactive");
    }
    if params.include_concluded && params.vis.allow_completed {
        states.push("completed");
    }
    q.push(
        "FROM users
         LEFT JOIN enrollments ON enrollments.user_id = users.id
         WHERE enrollments.course_id = ",
    );
    q.push_bind(params.course_id);
    q.push(" AND enrollments.type IN ('StudentEnrollment', 'StudentViewEnrollment')");
    q.push(" AND enrollments.workflow_state = ANY(");
    q.push_bind(states);
    q.push(")");
    if !params.vis.allow_student_view {
        q.push(" AND enrollments.type <> 'StudentViewEnrollment'");
    }
    if let Some(ref sids) = params.vis.section_ids {
        q.push(" AND enrollments.course_section_id = ANY(");
        q.push_bind(sids.clone());
        q.push(")");
    }
    if let Some(ref uids) = params.vis.restricted_user_ids {
        q.push(" AND enrollments.user_id = ANY(");
        q.push_bind(uids.clone());
        q.push(")");
    }
    if !params.group_ids.is_empty() {
        q.push(
            " AND (users.id IN (
                SELECT gm.user_id FROM group_memberships gm
                INNER JOIN groups g ON g.id = gm.group_id
                WHERE gm.group_id = ANY(",
        );
        q.push_bind(params.group_ids.to_vec());
        q.push(
            ") AND gm.workflow_state = 'accepted' AND g.workflow_state <> 'deleted'
             ))",
        );
    }
}

pub async fn active_groups_exist(pool: &PgPool, ids: &[i64]) -> Result<bool, sqlx::Error> {
    if ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM groups WHERE id = ANY($1) AND workflow_state <> 'deleted')",
    )
    .bind(ids)
    .fetch_one(pool)
    .await
}

fn dedup_preserve_order(ids: Vec<i64>) -> Vec<i64> {
    let mut seen = std::collections::HashSet::with_capacity(ids.len());
    ids.into_iter().filter(|id| seen.insert(*id)).collect()
}

pub async fn gradebook_user_ids_by_sortable_name(
    pool: &PgPool,
    params: &UserIdsQuery<'_>,
) -> Result<Vec<i64>, sqlx::Error> {
    if params.vis.none {
        return Ok(vec![]);
    }
    let dir = if params.descending { "DESC" } else { "ASC" };
    let mut q = QueryBuilder::<Postgres>::new("SELECT users.id ");
    push_gradebook_students_base(&mut q, params);
    q.push(" ORDER BY enrollments.type = 'StudentViewEnrollment', (users.sortable_name COLLATE \"public\".\"und-u-kn-true\") ");
    q.push(dir);
    q.push(", users.id ");
    q.push(dir);
    let rows: Vec<i64> = q.build_query_scalar().fetch_all(pool).await?;
    Ok(dedup_preserve_order(rows))
}

pub async fn gradebook_user_ids_by_first_name(
    pool: &PgPool,
    params: &UserIdsQuery<'_>,
) -> Result<Vec<i64>, sqlx::Error> {
    if params.vis.none {
        return Ok(vec![]);
    }
    let dir = if params.descending { "DESC" } else { "ASC" };
    let mut q = QueryBuilder::<Postgres>::new("SELECT users.id ");
    push_gradebook_students_base(&mut q, params);
    q.push(" ORDER BY enrollments.type = 'StudentViewEnrollment', (users.name COLLATE \"public\".\"und-u-kn-true\") ");
    q.push(dir);
    q.push(", users.id ");
    q.push(dir);
    let rows: Vec<i64> = q.build_query_scalar().fetch_all(pool).await?;
    Ok(dedup_preserve_order(rows))
}

pub async fn gradebook_user_ids_by_pseudonym(
    pool: &PgPool,
    params: &UserIdsQuery<'_>,
    column: &str,
    use_sis_order_fixed: bool,
) -> Result<Vec<i64>, sqlx::Error> {
    if params.vis.none {
        return Ok(vec![]);
    }
    let col = match column {
        "unique_id" | "sis_user_id" | "integration_id" => column,
        _ => return gradebook_user_ids_by_sortable_name(pool, params).await,
    };
    let dir = if params.descending { "DESC" } else { "ASC" };
    let mut q = QueryBuilder::<Postgres>::new("SELECT users.id FROM users LEFT JOIN enrollments ON enrollments.user_id = users.id ");
    if use_sis_order_fixed {
        q.push(
            "LEFT JOIN pseudonyms ON pseudonyms.id = (
                SELECT p.id FROM pseudonyms p
                WHERE p.workflow_state <> 'deleted' AND p.user_id = users.id
                ORDER BY (p.sis_user_id IS NULL), p.unique_id ASC, p.position ASC
                LIMIT 1
             ) ",
        );
    } else {
        q.push(
            "LEFT JOIN pseudonyms ON pseudonyms.user_id = users.id AND pseudonyms.workflow_state <> 'deleted' ",
        );
    }
    let mut states: Vec<&'static str> = vec!["active", "invited"];
    if params.include_inactive && params.vis.allow_inactive {
        states.push("inactive");
    }
    if params.include_concluded && params.vis.allow_completed {
        states.push("completed");
    }
    q.push("WHERE enrollments.course_id = ");
    q.push_bind(params.course_id);
    q.push(" AND enrollments.type IN ('StudentEnrollment', 'StudentViewEnrollment') AND enrollments.workflow_state = ANY(");
    q.push_bind(states);
    q.push(")");
    if !params.vis.allow_student_view {
        q.push(" AND enrollments.type <> 'StudentViewEnrollment'");
    }
    if let Some(ref sids) = params.vis.section_ids {
        q.push(" AND enrollments.course_section_id = ANY(");
        q.push_bind(sids.clone());
        q.push(")");
    }
    if let Some(ref uids) = params.vis.restricted_user_ids {
        q.push(" AND enrollments.user_id = ANY(");
        q.push_bind(uids.clone());
        q.push(")");
    }
    if !params.group_ids.is_empty() {
        q.push(
            " AND (users.id IN (
                SELECT gm.user_id FROM group_memberships gm
                INNER JOIN groups g ON g.id = gm.group_id
                WHERE gm.group_id = ANY(",
        );
        q.push_bind(params.group_ids.to_vec());
        q.push(") AND gm.workflow_state = 'accepted' AND g.workflow_state <> 'deleted'))");
    }
    q.push(" ORDER BY (pseudonyms.");
    q.push(col);
    q.push(" COLLATE \"public\".\"und-u-kn-true\") ");
    q.push(dir);
    q.push(" NULLS LAST, pseudonyms.id IS NULL, users.id ");
    q.push(dir);
    let rows: Vec<i64> = q.build_query_scalar().fetch_all(pool).await?;
    Ok(dedup_preserve_order(rows))
}

pub async fn gradebook_user_ids_by_assignment_grade(
    pool: &PgPool,
    params: &UserIdsQuery<'_>,
    assignment_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    if params.vis.none {
        return Ok(vec![]);
    }
    let dir = if params.descending { "DESC" } else { "ASC" };
    let mut states: Vec<&'static str> = vec!["active", "invited"];
    if params.include_inactive && params.vis.allow_inactive {
        states.push("inactive");
    }
    if params.include_concluded && params.vis.allow_completed {
        states.push("completed");
    }
    let mut q = QueryBuilder::<Postgres>::new(
        "SELECT users.id FROM users
         LEFT JOIN enrollments ON enrollments.user_id = users.id
         LEFT JOIN submissions ON submissions.user_id = users.id
           AND submissions.workflow_state <> 'deleted'
           AND submissions.assignment_id = ",
    );
    q.push_bind(assignment_id);
    q.push(" WHERE enrollments.course_id = ");
    q.push_bind(params.course_id);
    q.push(" AND enrollments.type IN ('StudentEnrollment', 'StudentViewEnrollment') AND enrollments.workflow_state = ANY(");
    q.push_bind(states);
    q.push(")");
    if !params.vis.allow_student_view {
        q.push(" AND enrollments.type <> 'StudentViewEnrollment'");
    }
    if let Some(ref sids) = params.vis.section_ids {
        q.push(" AND enrollments.course_section_id = ANY(");
        q.push_bind(sids.clone());
        q.push(")");
    }
    if let Some(ref uids) = params.vis.restricted_user_ids {
        q.push(" AND enrollments.user_id = ANY(");
        q.push_bind(uids.clone());
        q.push(")");
    }
    if !params.group_ids.is_empty() {
        q.push(
            " AND (users.id IN (
                SELECT gm.user_id FROM group_memberships gm
                INNER JOIN groups g ON g.id = gm.group_id
                WHERE gm.group_id = ANY(",
        );
        q.push_bind(params.group_ids.to_vec());
        q.push(") AND gm.workflow_state = 'accepted' AND g.workflow_state <> 'deleted'))");
    }
    q.push(" ORDER BY enrollments.type = 'StudentViewEnrollment', submissions.score ");
    q.push(dir);
    q.push(" NULLS LAST, submissions.id IS NULL, (users.sortable_name COLLATE \"public\".\"und-u-kn-true\") ");
    q.push(dir);
    let rows: Vec<i64> = q.build_query_scalar().fetch_all(pool).await?;
    Ok(dedup_preserve_order(rows))
}

pub enum ScoreSortScope {
    TotalGrade,
    GradingPeriod(i64),
    AssignmentGroup(i64),
}

pub async fn gradebook_user_ids_by_scores(
    pool: &PgPool,
    params: &UserIdsQuery<'_>,
    scope: ScoreSortScope,
) -> Result<Vec<i64>, sqlx::Error> {
    if params.vis.none {
        return Ok(vec![]);
    }
    let dir = if params.descending { "DESC" } else { "ASC" };
    let mut states: Vec<&'static str> = vec!["active", "invited"];
    if params.include_inactive && params.vis.allow_inactive {
        states.push("inactive");
    }
    if params.include_concluded && params.vis.allow_completed {
        states.push("completed");
    }
    let mut q = QueryBuilder::<Postgres>::new(
        "SELECT users.id FROM users
         LEFT JOIN enrollments ON enrollments.user_id = users.id
         LEFT JOIN scores ON scores.enrollment_id = enrollments.id
           AND scores.workflow_state = 'active' AND ",
    );
    match scope {
        ScoreSortScope::TotalGrade => {
            q.push("scores.course_score IS TRUE");
        }
        ScoreSortScope::GradingPeriod(gp_id) => {
            q.push("scores.grading_period_id = ");
            q.push_bind(gp_id);
        }
        ScoreSortScope::AssignmentGroup(ag_id) => {
            q.push("scores.assignment_group_id = ");
            q.push_bind(ag_id);
        }
    }
    q.push(" WHERE enrollments.course_id = ");
    q.push_bind(params.course_id);
    q.push(" AND enrollments.type IN ('StudentEnrollment', 'StudentViewEnrollment') AND enrollments.workflow_state = ANY(");
    q.push_bind(states);
    q.push(")");
    if !params.vis.allow_student_view {
        q.push(" AND enrollments.type <> 'StudentViewEnrollment'");
    }
    if let Some(ref sids) = params.vis.section_ids {
        q.push(" AND enrollments.course_section_id = ANY(");
        q.push_bind(sids.clone());
        q.push(")");
    }
    if let Some(ref uids) = params.vis.restricted_user_ids {
        q.push(" AND enrollments.user_id = ANY(");
        q.push_bind(uids.clone());
        q.push(")");
    }
    if !params.group_ids.is_empty() {
        q.push(
            " AND (users.id IN (
                SELECT gm.user_id FROM group_memberships gm
                INNER JOIN groups g ON g.id = gm.group_id
                WHERE gm.group_id = ANY(",
        );
        q.push_bind(params.group_ids.to_vec());
        q.push(") AND gm.workflow_state = 'accepted' AND g.workflow_state <> 'deleted'))");
    }
    q.push(" ORDER BY enrollments.type = 'StudentViewEnrollment', scores.unposted_current_score ");
    q.push(dir);
    q.push(" NULLS LAST, (users.sortable_name COLLATE \"public\".\"und-u-kn-true\") ");
    q.push(dir);
    let rows: Vec<i64> = q.build_query_scalar().fetch_all(pool).await?;
    Ok(dedup_preserve_order(rows))
}

/// For `sort_by_assignment_{missing,late,excused,unposted}`: returns `(user_id, is_student_view)`
/// ordered by `sortable_name`.
pub async fn gradebook_all_users_with_fake_flag(
    pool: &PgPool,
    params: &UserIdsQuery<'_>,
) -> Result<Vec<(i64, bool)>, sqlx::Error> {
    if params.vis.none {
        return Ok(vec![]);
    }
    let dir = if params.descending { "DESC" } else { "ASC" };
    let mut q = QueryBuilder::<Postgres>::new(
        "SELECT users.id, (enrollments.type = 'StudentViewEnrollment') AS is_fake ",
    );
    push_gradebook_students_base(&mut q, params);
    q.push(" ORDER BY (users.sortable_name COLLATE \"public\".\"und-u-kn-true\") ");
    q.push(dir);
    q.push(", users.id ");
    q.push(dir);
    q.build_query_as().fetch_all(pool).await
}

pub async fn assignment_submission_status_user_ids(
    pool: &PgPool,
    assignment_id: i64,
    user_ids: &[i64],
    kind: &str,
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    match kind {
        "excused" => {
            sqlx::query_scalar(
                "SELECT user_id FROM submissions
                 WHERE assignment_id = $1 AND user_id = ANY($2)
                   AND workflow_state <> 'deleted' AND excused = TRUE",
            )
            .bind(assignment_id)
            .bind(user_ids)
            .fetch_all(pool)
            .await
        }
        "unposted" => {
            sqlx::query_scalar(
                "SELECT user_id FROM submissions
                 WHERE assignment_id = $1 AND user_id = ANY($2)
                   AND workflow_state = 'graded' AND posted_at IS NULL",
            )
            .bind(assignment_id)
            .bind(user_ids)
            .fetch_all(pool)
            .await
        }
        "late" => {
            // `Submission.late`: late_policy_status = 'late' OR (late_policy_status IS NULL AND submitted_at > cached_due_date)
            sqlx::query_scalar(
                "SELECT s.user_id FROM submissions s
                 INNER JOIN assignments a ON a.id = s.assignment_id
                 WHERE s.assignment_id = $1 AND s.user_id = ANY($2)
                   AND s.workflow_state <> 'deleted'
                   AND (
                     s.late_policy_status = 'late'
                     OR (
                       s.late_policy_status IS NULL
                       AND s.submitted_at IS NOT NULL
                       AND s.cached_due_date IS NOT NULL
                       AND s.submitted_at > s.cached_due_date
                       AND COALESCE(a.submission_types, '') <> 'on_paper'
                       AND COALESCE(a.submission_types, '') <> 'none'
                     )
                   )",
            )
            .bind(assignment_id)
            .bind(user_ids)
            .fetch_all(pool)
            .await
        }
        "missing" => {
            // `Submission.missing`
            sqlx::query_scalar(
                "SELECT s.user_id FROM submissions s
                 INNER JOIN assignments a ON a.id = s.assignment_id
                 WHERE s.assignment_id = $1 AND s.user_id = ANY($2)
                   AND s.workflow_state <> 'deleted'
                   AND COALESCE(s.excused, false) = FALSE
                   AND (
                     s.late_policy_status = 'missing'
                     OR (
                       s.late_policy_status IS NULL
                       AND s.submitted_at IS NULL
                       AND s.cached_due_date IS NOT NULL
                       AND s.cached_due_date < $3
                       AND COALESCE(a.submission_types, '') NOT IN ('on_paper', 'none', 'not_graded', 'external_tool', 'wiki_page')
                     )
                   )",
            )
            .bind(assignment_id)
            .bind(user_ids)
            .bind(now)
            .fetch_all(pool)
            .await
        }
        _ => Ok(vec![]),
    }
}

// ---------------------------------------------------------------------------
// Gradebook Grading Period Assignments & Final Grade Overrides
// ---------------------------------------------------------------------------

pub async fn grading_period_assignments(
    pool: &PgPool,
    course_id: i64,
    show_concluded: bool,
    show_inactive: bool,
) -> Result<Vec<(Option<i64>, Vec<i64>)>, sqlx::Error> {
    let mut excluded: Vec<&'static str> = vec!["deleted"];
    if !show_concluded {
        excluded.push("completed");
    }
    if !show_inactive {
        excluded.push("inactive");
    }
    sqlx::query_as(
        "SELECT s.grading_period_id, array_agg(DISTINCT s.assignment_id) AS assignment_ids
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         INNER JOIN enrollments e ON e.user_id = s.user_id
         WHERE s.workflow_state <> 'deleted'
           AND a.context_id = $1 AND a.context_type = 'Course'
           AND a.workflow_state <> 'deleted' AND a.type = 'Assignment'
           AND e.course_id = $1
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state <> ALL($2)
         GROUP BY s.grading_period_id",
    )
    .bind(course_id)
    .bind(excluded)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct OverrideScoreRow {
    pub enrollment_id: i64,
    pub user_id: i64,
    pub course_score: bool,
    pub grading_period_id: Option<i64>,
    pub override_score: Option<f64>,
    pub custom_grade_status_id: Option<i64>,
}

pub async fn final_grade_override_scores(
    pool: &PgPool,
    course_id: i64,
    vis: &EnrollmentVisibilityFilter,
) -> Result<Vec<OverrideScoreRow>, sqlx::Error> {
    if vis.none {
        return Ok(vec![]);
    }
    let mut states: Vec<&'static str> = vec!["active", "invited"];
    if vis.allow_inactive {
        states.push("inactive");
    }
    if vis.allow_completed {
        states.push("completed");
    }
    let mut q = QueryBuilder::<Postgres>::new(
        "SELECT s.enrollment_id, e.user_id, s.course_score, s.grading_period_id,
                s.override_score, s.custom_grade_status_id
         FROM scores s
         INNER JOIN enrollments e ON e.id = s.enrollment_id
         WHERE e.course_id = ",
    );
    q.push_bind(course_id);
    q.push(" AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment') AND e.workflow_state = ANY(");
    q.push_bind(states);
    q.push(")");
    if !vis.allow_student_view {
        q.push(" AND e.type <> 'StudentViewEnrollment'");
    }
    if let Some(ref sids) = vis.section_ids {
        q.push(" AND e.course_section_id = ANY(");
        q.push_bind(sids.clone());
        q.push(")");
    }
    if let Some(ref uids) = vis.restricted_user_ids {
        q.push(" AND e.user_id = ANY(");
        q.push_bind(uids.clone());
        q.push(")");
    }
    // Rails: `where.not(override_score: nil, custom_grade_status_id: nil)` => NOT (a IS NULL AND b IS NULL)
    q.push(" AND (s.override_score IS NOT NULL OR s.custom_grade_status_id IS NOT NULL)");
    q.push(" ORDER BY s.id ASC");
    q.build_query_as().fetch_all(pool).await
}

// ---------------------------------------------------------------------------
// Gradebook page (`gradebooks#show`) supporting queries
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct GradingPeriodGroupRow {
    pub id: i64,
    pub title: Option<String>,
    pub weighted: Option<bool>,
    pub display_totals_for_all_grading_periods: bool,
    pub account_id: Option<i64>,
    pub course_id: Option<i64>,
    pub root_account_id: Option<i64>,
    pub workflow_state: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Clone, Debug, FromRow)]
pub struct GradingPeriodRow {
    pub id: i64,
    pub grading_period_group_id: i64,
    pub title: Option<String>,
    pub start_date: NaiveDateTime,
    pub end_date: NaiveDateTime,
    pub close_date: Option<NaiveDateTime>,
    pub weight: Option<f64>,
    pub workflow_state: String,
}

pub async fn course_grading_periods(
    pool: &PgPool,
    course_id: i64,
    enrollment_term_id: i64,
) -> Result<(Option<GradingPeriodGroupRow>, Vec<GradingPeriodRow>), sqlx::Error> {
    // 1. Course-owned grading period group
    let course_gp: Option<GradingPeriodGroupRow> = sqlx::query_as(
        "SELECT id, title, weighted,
                COALESCE(display_totals_for_all_grading_periods, false) AS display_totals_for_all_grading_periods,
                account_id, course_id, root_account_id, workflow_state, created_at, updated_at
         FROM grading_period_groups
         WHERE course_id = $1 AND workflow_state = 'active' LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;

    if let Some(g) = course_gp {
        let periods = grading_periods_in_group(pool, g.id).await?;
        if !periods.is_empty() {
            return Ok((Some(g), periods));
        }
    }

    // 2. Enrollment term's grading period group
    let term_gpg_id: Option<i64> = sqlx::query_scalar(
        "SELECT grading_period_group_id FROM enrollment_terms WHERE id = $1",
    )
    .bind(enrollment_term_id)
    .fetch_optional(pool)
    .await?
    .flatten();

    if let Some(gid) = term_gpg_id {
        let g: Option<GradingPeriodGroupRow> = sqlx::query_as(
            "SELECT id, title, weighted,
                    COALESCE(display_totals_for_all_grading_periods, false) AS display_totals_for_all_grading_periods,
                    account_id, course_id, root_account_id, workflow_state, created_at, updated_at
             FROM grading_period_groups
             WHERE id = $1 AND workflow_state = 'active'",
        )
        .bind(gid)
        .fetch_optional(pool)
        .await?;
        if let Some(g) = g {
            let periods = grading_periods_in_group(pool, g.id).await?;
            if !periods.is_empty() {
                return Ok((Some(g), periods));
            }
        }
    }
    Ok((None, vec![]))
}

async fn grading_periods_in_group(
    pool: &PgPool,
    group_id: i64,
) -> Result<Vec<GradingPeriodRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, grading_period_group_id, title, start_date, end_date, close_date, weight, workflow_state
         FROM grading_periods
         WHERE grading_period_group_id = $1 AND workflow_state = 'active'
         ORDER BY start_date ASC, id ASC",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradingStandardRow {
    pub id: i64,
    pub title: Option<String>,
    pub data: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub user_id: Option<i64>,
    pub usage_count: Option<i32>,
    pub context_code: Option<String>,
    pub workflow_state: String,
    pub migration_id: Option<String>,
    pub version: Option<i32>,
    pub root_account_id: Option<i64>,
    pub points_based: bool,
    pub scaling_factor: f64,
}

const GRADING_STD_COLS: &str = "
    id, title, data, context_id, context_type, created_at, updated_at,
    user_id, usage_count, context_code, workflow_state, migration_id,
    version, root_account_id, points_based, scaling_factor::float8 AS scaling_factor
";

pub async fn find_grading_standard(
    pool: &PgPool,
    id: i64,
) -> Result<Option<GradingStandardRow>, sqlx::Error> {
    sqlx::query_as(&format!(
        "SELECT {GRADING_STD_COLS} FROM grading_standards WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn grading_standards_for_codes(
    pool: &PgPool,
    codes: &[String],
    include_archived: bool,
) -> Result<Vec<GradingStandardRow>, sqlx::Error> {
    let state_cond = if include_archived {
        "workflow_state != 'deleted'"
    } else {
        "workflow_state = 'active'"
    };
    sqlx::query_as(&format!(
        "SELECT {GRADING_STD_COLS} FROM grading_standards
         WHERE {state_cond} AND context_code = ANY($1)
         ORDER BY id ASC"
    ))
    .bind(codes)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct CustomGradeStatusRow {
    pub id: i64,
    pub color: String,
    pub name: String,
    pub workflow_state: String,
    pub root_account_id: i64,
    pub created_by_id: i64,
    pub deleted_by_id: Option<i64>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub applies_to_submissions: bool,
    pub applies_to_final_grade: bool,
    pub allow_final_grade_value: bool,
    pub icon: Option<String>,
}

pub async fn custom_grade_statuses(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<Vec<CustomGradeStatusRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, color, name, workflow_state, root_account_id, created_by_id,
                deleted_by_id, created_at, updated_at, applies_to_submissions,
                applies_to_final_grade, allow_final_grade_value, icon
         FROM custom_grade_statuses
         WHERE root_account_id = $1 AND workflow_state = 'active'
         ORDER BY id ASC",
    )
    .bind(root_account_id)
    .fetch_all(pool)
    .await
}

pub async fn standard_grade_statuses(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<Vec<(String, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT status_name, color FROM standard_grade_statuses
         WHERE root_account_id = $1",
    )
    .bind(root_account_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradebookCsvRow {
    pub id: i64,
    pub course_id: i64,
    pub user_id: i64,
    pub attachment_id: Option<i64>,
    pub progress_id: i64,
}

pub async fn last_gradebook_csv(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<(GradebookCsvRow, ProgressRow)>, sqlx::Error> {
    let csv: Option<GradebookCsvRow> = sqlx::query_as(
        "SELECT id, course_id, user_id, attachment_id, progress_id
         FROM gradebook_csvs
         WHERE course_id = $1 AND user_id = $2
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    let Some(csv) = csv else {
        return Ok(None);
    };
    let progress: Option<ProgressRow> = sqlx::query_as(
        "SELECT id, context_id, context_type, user_id, tag, completion,
                workflow_state, created_at, updated_at, message, results
         FROM progresses WHERE id = $1",
    )
    .bind(csv.progress_id)
    .fetch_optional(pool)
    .await?;
    match progress {
        Some(p) if p.workflow_state != "failed" => Ok(Some((csv, p))),
        _ => Ok(None),
    }
}

pub async fn course_has_graded_late_submissions(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM submissions s
            INNER JOIN assignments a ON a.id = s.assignment_id
            WHERE a.context_id = $1 AND a.context_type = 'Course'
              AND s.workflow_state = 'graded'
              AND (
                s.late_policy_status = 'late'
                OR (
                  s.late_policy_status IS NULL
                  AND s.submitted_at IS NOT NULL
                  AND s.cached_due_date IS NOT NULL
                  AND s.submitted_at > s.cached_due_date
                  AND COALESCE(a.submission_types, '') <> 'on_paper'
                  AND COALESCE(a.submission_types, '') <> 'none'
                )
              )
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_has_modules(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM context_modules
            WHERE context_id = $1 AND context_type = 'Course'
              AND workflow_state <> 'deleted'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn course_post_manually(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let val: Option<bool> = sqlx::query_scalar(
        "SELECT post_manually FROM post_policies
         WHERE course_id = $1 AND assignment_id IS NULL LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    Ok(val.unwrap_or(false))
}

pub async fn course_large_roster_count(pool: &PgPool, course_id: i64) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM enrollments
         WHERE course_id = $1 AND workflow_state NOT IN ('deleted', 'rejected')
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn plugin_setting_enabled(pool: &PgPool, name: &str) -> Result<bool, sqlx::Error> {
    let val: Option<bool> = sqlx::query_scalar(
        "SELECT NOT COALESCE(disabled, false) FROM plugin_settings WHERE name = $1 LIMIT 1",
    )
    .bind(name)
    .fetch_optional(pool)
    .await?;
    Ok(val.unwrap_or(false))
}

#[derive(Clone, Debug, FromRow)]
pub struct GroupCategoryWithGroupsRow {
    pub id: i64,
    pub name: String,
    pub non_collaborative: bool,
    pub groups_json: String,
}

pub async fn course_group_categories_with_groups(
    pool: &PgPool,
    course_id: i64,
    include_non_collaborative: bool,
) -> Result<Vec<GroupCategoryWithGroupsRow>, sqlx::Error> {
    let collab_cond = if include_non_collaborative {
        ""
    } else {
        "AND COALESCE(gc.non_collaborative, false) = FALSE"
    };
    sqlx::query_as(&format!(
        "SELECT gc.id, gc.name, COALESCE(gc.non_collaborative, false) AS non_collaborative,
                json_agg(json_build_object('id', g.id, 'name', g.name, 'non_collaborative', g.non_collaborative))::text AS groups_json
         FROM group_categories gc
         LEFT JOIN groups g ON g.group_category_id = gc.id AND g.workflow_state <> 'deleted'
         WHERE gc.context_id = $1 AND gc.context_type = 'Course'
           AND gc.deleted_at IS NULL
           {collab_cond}
         GROUP BY gc.id, gc.name
         ORDER BY gc.id ASC"
    ))
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// `user.save if user.changed?` where the only change is a nil `preferences`
/// read back as {}.
pub async fn save_unset_user_preferences(pool: &PgPool, user_id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, user_id).await?;
    let __res = {
    sqlx::query("UPDATE users SET preferences = E'--- {}\\n', updated_at = $2 WHERE id = $1 AND preferences IS NULL")
        .bind(scope.stored(user_id)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await
        .map(|_| ())

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// Ensures the user's root folder and `"conversation attachments"` subfolder exist,
/// mirroring `User#conversation_attachments_folder` (`app/models/user.rb`).
pub async fn find_or_create_conversation_attachments_folder(
    pool: &PgPool,
    user_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    crate::files_store::user_default_folder(pool, user_id, "conversation attachments", now).await
}

#[derive(Clone, Debug, FromRow)]
pub struct VisibleSectionRow {
    pub id: i64,
    pub name: String,
    pub course_id: i64,
    pub sis_source_id: Option<String>,
    pub integration_id: Option<String>,
    pub nonxlist_course_id: Option<i64>,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub restrict_enrollments_to_section_dates: Option<bool>,
    pub created_at: NaiveDateTime,
    pub sis_batch_id: Option<i64>,
}

pub async fn course_visible_sections(
    pool: &PgPool,
    course_id: i64,
    section_ids: Option<&[i64]>,
) -> Result<Vec<VisibleSectionRow>, sqlx::Error> {
    let mut q = QueryBuilder::<Postgres>::new(
        "SELECT id, name, course_id, sis_source_id, integration_id, nonxlist_course_id,
                start_at, end_at, restrict_enrollments_to_section_dates, created_at, sis_batch_id
         FROM course_sections
         WHERE course_id = ",
    );
    q.push_bind(course_id);
    q.push(" AND workflow_state <> 'deleted'");
    if let Some(sids) = section_ids {
        q.push(" AND id = ANY(");
        q.push_bind(sids.to_vec());
        q.push(")");
    }
    q.push(" ORDER BY id ASC");
    q.build_query_as().fetch_all(pool).await
}

pub async fn has_post_grades_lti_tools(
    pool: &PgPool,
    course_id: i64,
    account_chain_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM context_external_tools
            WHERE workflow_state <> 'deleted'
              AND ((context_type = 'Course' AND context_id = $1)
                   OR (context_type = 'Account' AND context_id = ANY($2)))
              AND settings LIKE '%post_grades%'
         )",
    )
    .bind(course_id)
    .bind(account_chain_ids)
    .fetch_one(pool)
    .await
}

// ---------------------------------------------------------------------------
// Gradebook Uploads (`gradebook_uploads`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct GradebookUploadRow {
    pub id: i64,
    pub course_id: i64,
    pub user_id: i64,
    pub progress_id: i64,
    pub gradebook: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub progress_workflow_state: Option<String>,
}

pub async fn find_gradebook_upload(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<GradebookUploadRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT gu.id, gu.course_id, gu.user_id, gu.progress_id, gu.gradebook,
                gu.created_at, gu.updated_at, p.workflow_state AS progress_workflow_state
         FROM gradebook_uploads gu
         LEFT JOIN progresses p ON p.id = gu.progress_id
         WHERE gu.course_id = $1 AND gu.user_id = $2
         ORDER BY gu.id ASC LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn delete_gradebook_upload(pool: &PgPool, id: i64) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("DELETE FROM gradebook_uploads WHERE id = $1")
        .bind(scope.stored(id)?)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

pub async fn insert_gradebook_upload(
    conn: &mut sqlx::PgConnection,
    course_id: i64,
    user_id: i64,
    progress_id: i64,
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO gradebook_uploads
           (course_id, user_id, progress_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $4)
         RETURNING id",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(progress_id)
    .bind(now)
    .fetch_one(conn)
    .await
}

// ---------------------------------------------------------------------------
// Gradebook History (`submissions`, `versions`, `submission_versions`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct HistorySubmissionRow {
    pub id: i64,
    pub assignment_id: i64,
    pub user_id: i64,
    pub grader_id: Option<i64>,
    pub grade: Option<String>,
    pub score: Option<f64>,
    pub graded_at: Option<NaiveDateTime>,
    pub grader_name: Option<String>,
    pub student_name: Option<String>,
    pub assignment_title: Option<String>,
}

pub async fn history_submissions(
    pool: &PgPool,
    course_id: i64,
    date_bounds: Option<(NaiveDateTime, NaiveDateTime)>,
    grader_id: Option<i64>,
    assignment_id: Option<i64>,
) -> Result<Vec<HistorySubmissionRow>, sqlx::Error> {
    // `Submission.for_course(course)` scopes the class to the request's
    // shard: a course on another shard has no submissions there.
    if canvas_core::id::GlobalId(course_id).shard() != 0 {
        return Ok(vec![]);
    }
    let mut q = QueryBuilder::<Postgres>::new(
        "SELECT s.id, s.assignment_id, s.user_id, s.grader_id, s.grade, s.score, s.graded_at,
                g.name AS grader_name, u.name AS student_name, a.title AS assignment_title
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         LEFT JOIN users g ON g.id = s.grader_id AND s.grader_id > 0
         LEFT JOIN users u ON u.id = s.user_id
         WHERE a.context_id = ",
    );
    q.push_bind(course_id);
    q.push(" AND a.context_type = 'Course' AND a.workflow_state <> 'deleted' AND s.workflow_state <> 'deleted'");
    if let Some((start, end)) = date_bounds {
        q.push(" AND s.graded_at < ");
        q.push_bind(end);
        q.push(" AND s.graded_at > ");
        q.push_bind(start);
    } else {
        q.push(" AND s.graded_at IS NOT NULL");
    }
    if let Some(aid) = assignment_id {
        q.push(" AND s.assignment_id = ");
        q.push_bind(aid);
    }
    if let Some(gid) = grader_id {
        if gid == 0 {
            q.push(" AND s.grader_id <= 0");
        } else {
            q.push(" AND s.grader_id = ");
            q.push_bind(gid);
        }
    }
    q.push(" ORDER BY s.graded_at DESC");
    q.build_query_as().fetch_all(pool).await
}

/// `submissions_set(...)` paginated as Rails runs it: one table, `ORDER BY
/// graded_at DESC LIMIT .. OFFSET ..`. Rows with equal `graded_at` keep the
/// order of that top-N sort over the course shard's own table.
pub async fn history_page_ids(
    pool: &PgPool,
    course_id: i64,
    date_bounds: Option<(NaiveDateTime, NaiveDateTime)>,
    limit: i64,
    offset: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    if canvas_core::id::GlobalId(course_id).shard() != 0 {
        return Ok(vec![]);
    }
    let filter = if date_bounds.is_some() {
        "(graded_at < $4 AND graded_at > $5)"
    } else {
        "graded_at IS NOT NULL"
    };
    let sql = format!(
        "SELECT id FROM submissions WHERE course_id = $1 AND {filter} ORDER BY graded_at DESC LIMIT $2 OFFSET $3"
    );
    let (end, start) = date_bounds.map_or((None, None), |(s, e)| (Some(e), Some(s)));
    let query = sqlx::query_scalar::<_, i64>(&sql).bind(course_id).bind(limit).bind(offset);
    let query = if date_bounds.is_some() { query.bind(end).bind(start) } else { query };
    let login = crate::shards::default_shard_id(pool).await?;
    if login == 0 {
        return query.fetch_all(pool).await;
    }
    let mut tx = crate::shards::read_on(pool, Some(login)).await?;
    query.fetch_all(&mut *tx).await
}

#[derive(Clone, Debug, FromRow)]
pub struct SubmissionVersionRow {
    pub version_id: i64,
    pub versionable_id: i64,
    pub number: Option<i32>,
    pub yaml: Option<String>,
    pub created_at: Option<NaiveDateTime>,
}

pub async fn versions_for_submissions(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<SubmissionVersionRow>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id AS version_id, versionable_id, number, yaml, created_at
         FROM versions
         WHERE versionable_type = 'Submission' AND versionable_id = ANY($1)
         ORDER BY number ASC, id ASC",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

pub async fn feed_version_ids(
    pool: &PgPool,
    course_id: i64,
    assignment_id: Option<i64>,
    user_id: Option<i64>,
    ascending: bool,
) -> Result<Vec<i64>, sqlx::Error> {
    // `SubmissionVersion.where(context_id: @context)` runs on the request's shard.
    if canvas_core::id::GlobalId(course_id).shard() != 0 {
        return Ok(vec![]);
    }
    let mut q = QueryBuilder::<Postgres>::new(
        "SELECT version_id FROM submission_versions
         WHERE context_type = 'Course' AND context_id = ",
    );
    q.push_bind(course_id);
    if let Some(aid) = assignment_id {
        q.push(" AND assignment_id = ");
        q.push_bind(aid);
    }
    if let Some(uid) = user_id {
        q.push(" AND user_id = ");
        q.push_bind(uid);
    }
    if ascending {
        q.push(" ORDER BY version_id ASC");
    } else {
        q.push(" ORDER BY version_id DESC");
    }
    q.build_query_scalar().fetch_all(pool).await
}

pub async fn versions_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<SubmissionVersionRow>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id AS version_id, versionable_id, number, yaml, created_at
         FROM versions WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn user_names_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as("SELECT id, COALESCE(name, '') FROM users WHERE id = ANY($1)")
        .bind(ids)
        .fetch_all(pool)
        .await
}

pub async fn user_exists(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users WHERE id = $1)")
        .bind(id)
        .fetch_one(pool)
        .await
}

pub async fn assignment_exists(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM assignments WHERE id = $1)")
        .bind(id)
        .fetch_one(pool)
        .await
}

/// Checks if a user is a student (with active/invited/completed/inactive enrollment) in a course.
pub async fn user_has_student_enrollment(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM enrollments
            WHERE course_id = $1 AND user_id = $2
              AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
              AND workflow_state IN ('active', 'invited', 'completed', 'inactive')
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// Checks if a user is a teacher/TA/designer in a course (used for `grade_summary` teacher redirect).
pub async fn user_has_grader_enrollment(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM enrollments
            WHERE course_id = $1 AND user_id = $2
              AND type IN ('TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment')
              AND workflow_state IN ('active', 'invited', 'completed')
         )",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

// ---------------------------------------------------------------------------
// Grade summary (`GET /courses/{course_id}/grades` & `/grades/{user_id}`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, FromRow)]
pub struct GradeSummaryStudentRow {
    pub enrollment_id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub course_section_id: i64,
    pub enrollment_type: String,
    pub workflow_state: String,
    pub user_name: Option<String>,
    pub sortable_name: Option<String>,
    pub short_name: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct GradeSummaryUserJsonRow {
    pub id: i64,
    pub name: Option<String>,
    pub sortable_name: Option<String>,
    pub workflow_state: String,
    pub time_zone: Option<String>,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
    pub avatar_image_updated_at: Option<NaiveDateTime>,
    pub school_name: Option<String>,
    pub school_position: Option<String>,
    pub short_name: Option<String>,
    pub deleted_at: Option<NaiveDateTime>,
    pub show_user_services: Option<bool>,
    pub reminder_time_for_due_dates: Option<i32>,
    pub reminder_time_for_grading: Option<i32>,
    pub storage_quota: Option<i64>,
    pub visible_inbox_types: Option<String>,
    pub subscribe_to_emails: Option<bool>,
    pub preferences: Option<String>,
    pub avatar_state: Option<String>,
    pub locale: Option<String>,
    pub browser_locale: Option<String>,
    pub unread_conversations_count: Option<i32>,
    pub stuck_sis_fields: Option<String>,
    pub public: Option<bool>,
    pub initial_enrollment_type: Option<String>,
    pub crocodoc_id: Option<i32>,
    pub last_logged_out: Option<NaiveDateTime>,
    pub lti_context_id: Option<String>,
    pub turnitin_id: Option<i64>,
    pub lti_id: Option<String>,
    pub pronouns: Option<String>,
    pub root_account_ids: Vec<i64>,
    pub merged_into_user_id: Option<i64>,
    pub instructure_identity_id: Option<String>,
}

pub async fn find_grade_summary_user_json_row(
    pool: &PgPool,
    user_id: i64,
) -> Result<Option<GradeSummaryUserJsonRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, sortable_name, workflow_state, time_zone, created_at, updated_at,
                avatar_image_url, avatar_image_source, avatar_image_updated_at,
                school_name, school_position, short_name, deleted_at, show_user_services,
                reminder_time_for_due_dates, reminder_time_for_grading, storage_quota,
                visible_inbox_types, subscribe_to_emails, preferences, avatar_state,
                locale, browser_locale, unread_conversations_count, stuck_sis_fields,
                public, initial_enrollment_type, crocodoc_id, last_logged_out,
                lti_context_id, turnitin_id, lti_id, pronouns, root_account_ids,
                merged_into_user_id, instructure_identity_id
         FROM users
         WHERE id = $1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

pub async fn find_grade_summary_student(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
    include_inactive: bool,
) -> Result<Option<GradeSummaryStudentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id AS enrollment_id, e.user_id, e.course_id, e.course_section_id,
                e.type AS enrollment_type, e.workflow_state,
                u.name AS user_name, u.sortable_name, u.short_name
         FROM enrollments e
         JOIN users u ON u.id = e.user_id
         WHERE e.course_id = $1 AND e.user_id = $2
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state NOT IN ('deleted', 'rejected')
           AND ($3 OR e.workflow_state <> 'inactive')
         ORDER BY e.id ASC
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .bind(include_inactive)
    .fetch_optional(pool)
    .await
}

pub async fn grade_summary_observed_students(
    pool: &PgPool,
    course_id: i64,
    observer_user_id: i64,
) -> Result<Vec<GradeSummaryStudentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT se.id AS enrollment_id, se.user_id, se.course_id, se.course_section_id,
                se.type AS enrollment_type, se.workflow_state,
                u.name AS user_name, u.sortable_name, u.short_name
         FROM enrollments se
         JOIN enrollment_states es ON es.enrollment_id = se.id
         JOIN users u ON u.id = se.user_id
         WHERE se.course_id = $1
           AND se.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND se.workflow_state NOT IN ('deleted', 'rejected', 'inactive')
           AND COALESCE(es.restricted_access, FALSE) = FALSE
           AND se.user_id IN (
               SELECT oe.associated_user_id
               FROM enrollments oe
               WHERE oe.course_id = $1 AND oe.user_id = $2
                 AND oe.type = 'ObserverEnrollment'
                 AND oe.workflow_state NOT IN ('deleted', 'rejected')
                 AND oe.associated_user_id IS NOT NULL
           )
         ORDER BY se.id ASC",
    )
    .bind(course_id)
    .bind(observer_user_id)
    .fetch_all(pool)
    .await
}

pub async fn find_grade_summary_users_json_rows(
    pool: &PgPool,
    user_ids: &[i64],
) -> Result<Vec<GradeSummaryUserJsonRow>, sqlx::Error> {
    if user_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, name, sortable_name, workflow_state, time_zone, created_at, updated_at,
                avatar_image_url, avatar_image_source, avatar_image_updated_at,
                school_name, school_position, short_name, deleted_at, show_user_services,
                reminder_time_for_due_dates, reminder_time_for_grading, storage_quota,
                visible_inbox_types, subscribe_to_emails, preferences, avatar_state,
                locale, browser_locale, unread_conversations_count, stuck_sis_fields,
                public, initial_enrollment_type, crocodoc_id, last_logged_out,
                lti_context_id, turnitin_id, lti_id, pronouns, root_account_ids,
                merged_into_user_id, instructure_identity_id
         FROM users
         WHERE id = ANY($1)",
    )
    .bind(user_ids)
    .fetch_all(pool)
    .await
}

pub async fn grade_summary_observed_courses(
    pool: &PgPool,
    observer_id: i64,
    student_id: i64,
) -> Result<Vec<GradeSummaryCourseRow>, sqlx::Error> {
    // the observed course ids, then `Course.where(id: observed_course_ids)`
    // as [`grade_summary_student_courses`] reads them: no ORDER BY, so both
    // servers get the courses in heap order
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT se.course_id
         FROM enrollments se
         JOIN enrollments oe
           ON oe.course_id = se.course_id
          AND oe.user_id = $1
          AND oe.associated_user_id = $2
          AND oe.type = 'ObserverEnrollment'
          AND oe.workflow_state <> 'deleted'
         WHERE se.user_id = $2
           AND se.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND se.workflow_state IN ('active', 'completed')",
    )
    .bind(observer_id)
    .bind(student_id)
    .fetch_all(pool)
    .await?;
    sqlx::query_as(
        "SELECT c.id, c.name, c.enrollment_term_id,
                COALESCE(
                    (SELECT gpg.id FROM grading_period_groups gpg
                     WHERE gpg.course_id = c.id AND gpg.workflow_state = 'active' LIMIT 1),
                    (SELECT et.grading_period_group_id FROM enrollment_terms et
                     WHERE et.id = c.enrollment_term_id)
                ) AS grading_period_group_id
         FROM courses c
         WHERE c.id = ANY($1)
           AND c.workflow_state IN ('available', 'completed')",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await
}

pub async fn grade_summary_student_period_assignment_ids(
    pool: &PgPool,
    course_id: i64,
    student_id: i64,
    grading_period_id: i64,
    include_inactive: bool,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT s.assignment_id
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         INNER JOIN enrollments e ON e.user_id = s.user_id
         WHERE s.workflow_state <> 'deleted'
           AND s.user_id = $2
           AND s.grading_period_id = $3
           AND a.context_id = $1 AND a.context_type = 'Course'
           AND a.workflow_state <> 'deleted' AND a.type = 'Assignment'
           AND e.course_id = $1
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state <> 'deleted'
           AND ($4 OR e.workflow_state <> 'inactive')",
    )
    .bind(course_id)
    .bind(student_id)
    .bind(grading_period_id)
    .bind(include_inactive)
    .fetch_all(pool)
    .await
}

pub async fn grade_summary_effective_due_dates(
    pool: &PgPool,
    course_id: i64,
    student_id: i64,
) -> Result<Vec<(i64, Option<NaiveDateTime>, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.assignment_id, s.cached_due_date, s.grading_period_id
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         WHERE s.workflow_state <> 'deleted'
           AND s.user_id = $2
           AND a.context_id = $1 AND a.context_type = 'Course'
           AND a.workflow_state <> 'deleted' AND a.type = 'Assignment'",
    )
    .bind(course_id)
    .bind(student_id)
    .fetch_all(pool)
    .await
}

pub async fn grade_summary_enrollment_period_score(
    pool: &PgPool,
    enrollment_id: i64,
    grading_period_id: i64,
) -> Result<Option<(Option<f64>, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT override_score::float8, custom_grade_status_id
         FROM scores
         WHERE enrollment_id = $1 AND grading_period_id = $2 AND workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(enrollment_id)
    .bind(grading_period_id)
    .fetch_optional(pool)
    .await
}

pub async fn student_active_section_ids(
    pool: &PgPool,
    course_id: i64,
    student_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT DISTINCT course_section_id FROM enrollments
         WHERE course_id = $1 AND user_id = $2
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND workflow_state NOT IN ('deleted', 'rejected')",
    )
    .bind(course_id)
    .bind(student_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradeSummaryGroupRow {
    pub id: i64,
    pub name: Option<String>,
    pub position: Option<i32>,
    pub group_weight: Option<f64>,
    pub rules: Option<String>,
}

pub async fn grade_summary_assignment_groups(
    pool: &PgPool,
    course_id: i64,
) -> Result<Vec<GradeSummaryGroupRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, position, group_weight::float8 AS group_weight, rules
         FROM assignment_groups
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'available'
         ORDER BY position ASC NULLS LAST, id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradeSummaryAssignmentRow {
    pub parent_assignment_id: Option<i64>,
    pub id: i64,
    pub title: Option<String>,
    pub assignment_group_id: Option<i64>,
    pub position: Option<i32>,
    pub due_at: Option<NaiveDateTime>,
    pub points_possible: Option<f64>,
    pub grading_type: Option<String>,
    pub grading_standard_id: Option<i64>,
    pub submission_types: Option<String>,
    pub omit_from_final_grade: Option<bool>,
    pub muted: Option<bool>,
    pub only_visible_to_overrides: bool,
    pub has_sub_assignments: bool,
    pub peer_reviews: Option<bool>,
    pub anonymous_peer_reviews: Option<bool>,
    pub anonymous_grading: Option<bool>,
    pub moderated_grading: Option<bool>,
    pub grades_published_at: Option<NaiveDateTime>,
    pub grader_names_visible_to_final_grader: bool,
    pub turnitin_enabled: Option<bool>,
    pub vericite_enabled: Option<bool>,
    pub suppress_assignment: Option<bool>,
    pub post_manually: Option<bool>,
}

pub async fn grade_summary_assignments(
    pool: &PgPool,
    course_id: i64,
    hide_zero_point_quizzes: bool,
) -> Result<Vec<GradeSummaryAssignmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.id, a.parent_assignment_id, a.title, a.assignment_group_id, a.position, a.due_at,
                a.points_possible::float8 AS points_possible,
                a.grading_type, a.grading_standard_id, a.submission_types,
                a.omit_from_final_grade, a.muted,
                COALESCE(a.only_visible_to_overrides, FALSE) AS only_visible_to_overrides,
                COALESCE(a.has_sub_assignments, FALSE) AS has_sub_assignments,
                a.peer_reviews, a.anonymous_peer_reviews, a.anonymous_grading,
                a.moderated_grading, a.grades_published_at,
                COALESCE(a.grader_names_visible_to_final_grader, TRUE) AS grader_names_visible_to_final_grader,
                a.turnitin_enabled, a.vericite_enabled, a.suppress_assignment,
                pp.post_manually
         FROM assignments a
         LEFT JOIN post_policies pp ON pp.assignment_id = a.id
         WHERE a.context_type = 'Course' AND a.context_id = $1
           AND a.type = 'Assignment'
           AND a.workflow_state = 'published'
           AND COALESCE(a.submission_types, '') NOT IN ('not_graded', 'wiki_page')
           AND (NOT $2 OR COALESCE(a.hide_in_gradebook, FALSE) = FALSE)
         ORDER BY a.id ASC",
    )
    .bind(course_id)
    .bind(hide_zero_point_quizzes)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradeSummaryOverrideRow {
    pub id: i64,
    pub assignment_id: i64,
    pub set_type: String,
    pub set_id: Option<i64>,
    pub due_at: Option<NaiveDateTime>,
    pub due_at_overridden: bool,
    pub student_match: bool,
}

pub async fn grade_summary_overrides(
    pool: &PgPool,
    assignment_ids: &[i64],
    student_id: i64,
    section_ids: &[i64],
) -> Result<Vec<GradeSummaryOverrideRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ao.id, ao.assignment_id, ao.set_type, ao.set_id, ao.due_at,
                COALESCE(ao.due_at_overridden, FALSE) AS due_at_overridden,
                (
                    (ao.set_type = 'CourseSection' AND ao.set_id = ANY($3))
                    OR (ao.set_type = 'ADHOC' AND EXISTS (
                        SELECT 1 FROM assignment_override_students aos
                        WHERE aos.assignment_override_id = ao.id
                          AND aos.user_id = $2
                          AND aos.workflow_state = 'active'
                    ))
                    OR (ao.set_type = 'Group' AND EXISTS (
                        SELECT 1 FROM group_memberships gm
                        WHERE gm.group_id = ao.set_id
                          AND gm.user_id = $2
                          AND gm.workflow_state = 'accepted'
                    ))
                ) AS student_match
         FROM assignment_overrides ao
         WHERE ao.assignment_id = ANY($1)
           AND ao.workflow_state = 'active'",
    )
    .bind(assignment_ids)
    .bind(student_id)
    .bind(section_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradeSummarySubmissionRow {
    pub id: i64,
    pub assignment_id: i64,
    pub user_id: i64,
    pub score: Option<f64>,
    pub grade: Option<String>,
    pub published_score: Option<f64>,
    pub published_grade: Option<String>,
    pub points_deducted: Option<f64>,
    pub workflow_state: String,
    pub submission_type: Option<String>,
    pub submitted_at: Option<NaiveDateTime>,
    pub cached_due_date: Option<NaiveDateTime>,
    pub excused: Option<bool>,
    pub late_policy_status: Option<String>,
    pub seconds_late_override: Option<i64>,
    pub grading_period_id: Option<i64>,
    pub posted_at: Option<NaiveDateTime>,
    pub posted_comments_at: Option<NaiveDateTime>,
    pub custom_grade_status_id: Option<i64>,
    pub cached_quiz_lti: bool,
    pub student_entered_score: Option<f64>,
    pub attachment_ids: Option<String>,
    pub grader_id: Option<i64>,
    pub turnitin_data: Option<String>,
    pub attempt: Option<i32>,
    /// The assignment's own `post_policies.post_manually`, if it has one.
    pub assignment_post_manually: Option<bool>,
}

pub async fn grade_summary_submissions(
    pool: &PgPool,
    course_id: i64,
    student_id: i64,
) -> Result<Vec<GradeSummarySubmissionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.assignment_id, s.user_id,
                s.score::float8 AS score, s.grade,
                s.published_score::float8 AS published_score, s.published_grade,
                s.points_deducted::float8 AS points_deducted,
                s.workflow_state, s.submission_type, s.submitted_at,
                s.cached_due_date, s.excused, s.late_policy_status,
                s.seconds_late_override, s.grading_period_id, s.posted_at,
                s.posted_comments_at,
                s.custom_grade_status_id,
                COALESCE(s.cached_quiz_lti, FALSE) AS cached_quiz_lti,
                s.student_entered_score::float8 AS student_entered_score,
                s.attachment_ids, s.grader_id, s.turnitin_data, s.attempt,
                pp.post_manually AS assignment_post_manually
         FROM submissions s
         INNER JOIN assignments a ON a.id = s.assignment_id
         LEFT JOIN post_policies pp ON pp.assignment_id = a.id
         WHERE s.course_id = $1 AND s.workflow_state <> 'deleted'
           AND a.workflow_state != 'deleted'
           AND s.user_id = $2
         ORDER BY s.updated_at DESC",
    )
    .bind(course_id)
    .bind(student_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradeSummaryCommentRow {
    pub id: i64,
    pub submission_id: i64,
    pub author_id: Option<i64>,
    pub author_name: Option<String>,
    pub author_short_name: Option<String>,
    pub author_full_name: Option<String>,
    pub comment: Option<String>,
    pub attempt: Option<i32>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub edited_at: Option<NaiveDateTime>,
    pub attachment_ids: Option<String>,
    pub media_comment_id: Option<String>,
    pub media_comment_type: Option<String>,
    pub viewed_by_me: bool,
    pub anonymous: bool,
    /// Rails may print "Anonymous User" (`SubmissionComment#can_read_author?`).
    pub author_maybe_anonymous: bool,
}

pub async fn grade_summary_comments(
    pool: &PgPool,
    submission_ids: &[i64],
    viewer_id: i64,
) -> Result<Vec<GradeSummaryCommentRow>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT sc.id, sc.submission_id, sc.author_id, sc.author_name,
                u.short_name AS author_short_name, u.name AS author_full_name,
                sc.comment, sc.attempt, sc.created_at, sc.updated_at, sc.edited_at,
                sc.attachment_ids, sc.media_comment_id, sc.media_comment_type,
                EXISTS (
                    SELECT 1 FROM viewed_submission_comments v
                    WHERE v.submission_comment_id = sc.id AND v.user_id = $2
                ) AS viewed_by_me,
                COALESCE(sc.anonymous, FALSE) AS anonymous,
                (COALESCE(sc.anonymous, FALSE) OR a.anonymous_peer_reviews
                 OR COALESCE(a.anonymous_grading, FALSE)) AS author_maybe_anonymous
         FROM submission_comments sc
         JOIN submissions s ON s.id = sc.submission_id
         JOIN assignments a ON a.id = s.assignment_id
         LEFT JOIN users u ON u.id = sc.author_id
         WHERE sc.submission_id = ANY($1)
           AND sc.provisional_grade_id IS NULL
           AND COALESCE(sc.draft, FALSE) = FALSE
           AND COALESCE(sc.hidden, FALSE) = FALSE
         ORDER BY sc.created_at ASC, sc.id ASC",
    )
    .bind(submission_ids)
    .bind(viewer_id)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradeSummaryStatRow {
    pub assignment_id: i64,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub mean: Option<f64>,
    pub median: Option<f64>,
    pub lower_q: Option<f64>,
    pub upper_q: Option<f64>,
    pub count: i64,
}

pub async fn grade_summary_stats(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<GradeSummaryStatRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT assignment_id,
                minimum::float8 AS minimum, maximum::float8 AS maximum,
                mean::float8 AS mean, median::float8 AS median,
                lower_q::float8 AS lower_q, upper_q::float8 AS upper_q,
                count::int8 AS count
         FROM score_statistics
         WHERE assignment_id = ANY($1)",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

pub async fn grade_summary_unread_items(
    pool: &PgPool,
    submission_ids: &[i64],
    user_id: i64,
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT content_id, content_item
         FROM content_participations
         WHERE content_type = 'Submission'
           AND content_id = ANY($1)
           AND user_id = $2
           AND workflow_state = 'unread'",
    )
    .bind(submission_ids)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn grade_summary_has_originality(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM originality_reports
            WHERE submission_id = ANY($1) AND workflow_state <> 'deleted'
         )",
    )
    .bind(submission_ids)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradeSummaryRubricAssociationRow {
    pub id: i64,
    pub rubric_id: Option<i64>,
    pub association_id: Option<i64>,
    pub use_for_grading: Option<bool>,
    pub hide_points: Option<bool>,
    pub row_json: String,
}

pub async fn grade_summary_rubric_associations(
    pool: &PgPool,
    assignment_ids: &[i64],
) -> Result<Vec<GradeSummaryRubricAssociationRow>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ra.id, ra.rubric_id, ra.association_id, ra.use_for_grading, ra.hide_points,
                row_to_json(ra.*)::text AS row_json
         FROM rubric_associations ra
         WHERE ra.association_type = 'Assignment'
           AND ra.association_id = ANY($1)
           AND ra.workflow_state <> 'deleted'
         ORDER BY ra.id ASC",
    )
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradeSummaryRubricAssessmentRow {
    pub id: i64,
    pub rubric_id: i64,
    pub rubric_association_id: i64,
    pub user_id: i64,
    pub assessor_id: i64,
    pub score: Option<f64>,
    pub artifact_type: Option<String>,
    pub artifact_id: Option<i64>,
    pub artifact_attempt: Option<i32>,
    pub assessment_type: Option<String>,
    pub data: Option<String>,
    pub assessor_short_name: Option<String>,
    pub assessor_name: Option<String>,
}

pub async fn grade_summary_rubric_assessments(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<Vec<GradeSummaryRubricAssessmentRow>, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ra.id, ra.rubric_id, ra.rubric_association_id, ra.user_id, ra.assessor_id,
                ra.score::float8 AS score, ra.artifact_type, ra.artifact_id, ra.artifact_attempt,
                ra.assessment_type, ra.data,
                u.short_name AS assessor_short_name, u.name AS assessor_name
         FROM rubric_assessments ra
         LEFT JOIN users u ON u.id = ra.assessor_id
         WHERE ra.artifact_type = 'Submission'
           AND ra.artifact_id = ANY($1)
         ORDER BY ra.id ASC",
    )
    .bind(submission_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradeSummaryRubricRow {
    pub id: i64,
    pub title: Option<String>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub points_possible: Option<f64>,
    pub reusable: Option<bool>,
    pub public: Option<bool>,
    pub read_only: Option<bool>,
    pub free_form_criterion_comments: Option<bool>,
    pub hide_score_total: Option<bool>,
    pub data: Option<String>,
    pub rating_order: Option<String>,
    pub button_display: Option<String>,
}

pub async fn grade_summary_rubrics(
    pool: &PgPool,
    rubric_ids: &[i64],
) -> Result<Vec<GradeSummaryRubricRow>, sqlx::Error> {
    if rubric_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, title, context_id, context_type,
                points_possible::float8 AS points_possible,
                reusable, public, read_only, free_form_criterion_comments,
                hide_score_total, data, rating_order, button_display
         FROM rubrics
         WHERE id = ANY($1)",
    )
    .bind(rubric_ids)
    .fetch_all(pool)
    .await
}

pub async fn grade_summary_has_rubrics_or_originality(
    pool: &PgPool,
    submission_ids: &[i64],
) -> Result<bool, sqlx::Error> {
    if submission_ids.is_empty() {
        return Ok(false);
    }
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM rubric_assessments
            WHERE artifact_type = 'Submission' AND artifact_id = ANY($1)
         ) OR EXISTS (
            SELECT 1 FROM originality_reports
            WHERE submission_id = ANY($1) AND workflow_state <> 'deleted'
         )",
    )
    .bind(submission_ids)
    .fetch_one(pool)
    .await
}

pub async fn grade_summary_module_positions(
    pool: &PgPool,
    course_id: i64,
    assignment_ids: &[i64],
) -> Result<Vec<(i64, i32, i32)>, sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT ct.content_id, COALESCE(cm.position, 0), COALESCE(ct.position, 0)
         FROM content_tags ct
         JOIN context_modules cm ON cm.id = ct.context_module_id
         WHERE ct.context_type = 'Course' AND ct.context_id = $1
           AND ct.content_type = 'Assignment'
           AND ct.content_id = ANY($2)
           AND ct.workflow_state <> 'deleted'
           AND cm.workflow_state <> 'deleted'
         ORDER BY cm.position ASC NULLS LAST, ct.position ASC NULLS LAST, ct.id ASC",
    )
    .bind(course_id)
    .bind(assignment_ids)
    .fetch_all(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct GradeSummaryCourseRow {
    pub id: i64,
    pub name: Option<String>,
    pub enrollment_term_id: i64,
    pub grading_period_group_id: Option<i64>,
}

pub async fn grade_summary_student_courses(
    pool: &PgPool,
    student_id: i64,
) -> Result<Vec<GradeSummaryCourseRow>, sqlx::Error> {
    // `Course.where(id: participating_student_current_and_unrestricted_concluded_course_ids)`:
    // the ids first, then the courses with Rails' own query shape and no
    // ORDER BY, so Postgres returns them in the same (heap) order
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT e.course_id FROM enrollments e
         WHERE e.user_id = $1
           AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
           AND e.workflow_state IN ('active', 'completed')",
    )
    .bind(student_id)
    .fetch_all(pool)
    .await?;
    sqlx::query_as(
        "SELECT c.id, c.name, c.enrollment_term_id,
                COALESCE(
                    (SELECT gpg.id FROM grading_period_groups gpg
                     WHERE gpg.course_id = c.id AND gpg.workflow_state = 'active' LIMIT 1),
                    (SELECT et.grading_period_group_id FROM enrollment_terms et
                     WHERE et.id = c.enrollment_term_id)
                ) AS grading_period_group_id
         FROM courses c
         WHERE c.id = ANY($1)
           AND c.workflow_state IN ('available', 'completed')",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await
}

pub async fn grade_summary_has_any_active_assignments(
    pool: &PgPool,
    course_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (
            SELECT 1 FROM assignments
            WHERE context_type = 'Course' AND context_id = $1
              AND workflow_state = 'published'
         )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

pub async fn grade_summary_enrollment_score(
    pool: &PgPool,
    enrollment_id: i64,
) -> Result<Option<(Option<f64>, Option<i64>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT override_score::float8, custom_grade_status_id
         FROM scores
         WHERE enrollment_id = $1 AND course_score = TRUE AND workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(enrollment_id)
    .fetch_optional(pool)
    .await
}

pub async fn grade_summary_user_nicknames(
    pool: &PgPool,
    user_id: i64,
) -> Result<Vec<(String, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT sub_key, value FROM user_preference_values
         WHERE user_id = $1 AND key = 'course_nicknames'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn grade_summary_attachments_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, Option<String>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, display_name FROM attachments
         WHERE id = ANY($1) AND workflow_state <> 'deleted'",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn attachment_row_json(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT row_to_json(a)::text FROM attachments a WHERE a.id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// Returns `(submission_id, assignment_id, user_id, grader_id)` for `gradebook_history_api#feed`.
pub async fn submission_meta_by_ids(
    pool: &PgPool,
    ids: &[i64],
) -> Result<Vec<(i64, i64, i64, Option<i64>)>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT id, assignment_id, user_id, grader_id
         FROM submissions
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(pool)
    .await
}

pub async fn user_time_zone(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT time_zone FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .map(|o| o.flatten())
}

/// Maps `(user_id, anonymous_id)` for submissions in `course_id` matching `anonymous_ids`.
pub async fn submission_user_ids_by_anonymous_ids(
    pool: &PgPool,
    course_id: i64,
    anonymous_ids: &[String],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    if anonymous_ids.is_empty() {
        return Ok(vec![]);
    }
    sqlx::query_as(
        "SELECT s.user_id, s.anonymous_id
         FROM submissions s
         JOIN assignments a ON a.id = s.assignment_id
         WHERE a.context_id = $1 AND a.context_type = 'Course'
           AND s.anonymous_id = ANY($2)",
    )
    .bind(course_id)
    .bind(anonymous_ids)
    .fetch_all(pool)
    .await
}

pub async fn submission_version_yamls(
    pool: &PgPool,
    submission_id: i64,
) -> Result<Vec<Option<String>>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT yaml FROM versions
         WHERE versionable_type = 'Submission' AND versionable_id = $1",
    )
    .bind(submission_id)
    .fetch_all(pool)
    .await
}

pub async fn plugin_setting_with_yaml(
    pool: &PgPool,
    name: &str,
) -> Result<Option<(bool, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT NOT COALESCE(disabled, false), settings
         FROM plugin_settings
         WHERE name = $1
         LIMIT 1",
    )
    .bind(name)
    .fetch_optional(pool)
    .await
}


/// `assignment.sub_assignments` (active), by id: Rails reads them with no ORDER BY.
pub async fn active_sub_assignment_ids(pool: &sqlx::PgPool, parent_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM assignments
         WHERE parent_assignment_id = $1 AND type = 'SubAssignment' AND workflow_state <> 'deleted'
         ORDER BY id",
    )
    .bind(parent_id)
    .fetch_all(pool)
    .await
}

/// `assignment.submission_reupload_progress`: `(workflow_state, results YAML)`.
pub async fn latest_submission_reupload_progress(
    pool: &sqlx::PgPool,
    assignment_id: i64,
) -> Result<Option<(String, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT workflow_state, results FROM progresses
         WHERE context_type = 'Assignment' AND context_id = $1 AND tag = 'submissions_reupload'
         ORDER BY id DESC LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// The course's settings YAML and its root account's, for `Course#large_roster?`.
pub async fn course_and_root_settings(
    pool: &sqlx::PgPool,
    course_id: i64,
) -> Result<Option<(Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT c.settings, a.settings FROM courses c
         JOIN accounts a ON a.id = c.root_account_id WHERE c.id = $1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await
}

/// `update_provisional_grade`: `pg.graded_anonymously = attrs[:graded_anonymously]`.
pub async fn set_provisional_grade_graded_anonymously(
    pool: &sqlx::PgPool,
    id: i64,
    value: bool,
) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let __res = {
    sqlx::query("UPDATE moderated_grading_provisional_grades SET graded_anonymously = $2 WHERE id = $1")
        .bind(scope.stored(id)?)
        .bind(value)
        .execute(&mut *scope.tx)
        .await
        .map(drop)

    }?;
    scope.tx.commit().await?;
    Ok(__res)
}

/// The user's and root account's `time_zone`s (`Time.zone` for the request).
pub async fn user_and_root_time_zones(
    pool: &sqlx::PgPool,
    user_id: i64,
    root_account_id: i64,
) -> Result<(Option<String>, Option<String>), sqlx::Error> {
    sqlx::query_as(
        "SELECT (SELECT time_zone FROM users WHERE id = $1),
                (SELECT default_time_zone FROM accounts WHERE id = $2)",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_one(pool)
    .await
}

/// `course.gradebook_csvs.where(user_id:).first_or_initialize` saved with
/// the new attachment and progress.
pub async fn upsert_gradebook_csv(
    conn: &mut sqlx::PgConnection,
    course_id: i64,
    user_id: i64,
    attachment_id: i64,
    progress_id: i64,
) -> Result<(), sqlx::Error> {
    let existing: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM gradebook_csvs WHERE course_id = $1 AND user_id = $2 ORDER BY id LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await?;
    match existing {
        Some(id) => {
            sqlx::query("UPDATE gradebook_csvs SET attachment_id = $2, progress_id = $3 WHERE id = $1")
                .bind(id)
                .bind(attachment_id)
                .bind(progress_id)
                .execute(&mut *conn)
                .await?;
        }
        None => {
            sqlx::query(
                "INSERT INTO gradebook_csvs (user_id, attachment_id, progress_id, course_id) VALUES ($1, $2, $3, $4)",
            )
            .bind(user_id)
            .bind(attachment_id)
            .bind(progress_id)
            .bind(course_id)
            .execute(&mut *conn)
            .await?;
        }
    }
    Ok(())
}

/// The exported CSV attachment shown by `gradebooks#show`.
pub async fn gradebook_csv_attachment(
    pool: &PgPool,
    id: i64,
) -> Result<Option<crate::submissions_rows::SubmissionZipAttachmentRow>, sqlx::Error> {
    let sql = format!(
        "SELECT {} FROM attachments WHERE id = $1",
        crate::submissions_rows::ZIP_ATT_COLS
    );
    sqlx::query_as(&sql).bind(id).fetch_optional(pool).await
}

/// `delayed_job_id` and `cache_key_context`, for a progress's AR JSON.
pub async fn progress_job_and_cache_key(
    pool: &PgPool,
    id: i64,
) -> Result<(Option<String>, Option<String>), sqlx::Error> {
    let row: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT delayed_job_id::text, cache_key_context FROM progresses WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.unwrap_or((None, None)))
}

#[derive(Clone, Debug, FromRow)]
pub struct GradeSummarySubAssignmentRow {
    pub parent_assignment_id: i64,
    pub sub_assignment_tag: Option<String>,
    pub reply_to_entry_required_count: i32,
    #[sqlx(flatten)]
    pub row: GradeSummaryAssignmentRow,
}

/// `assignment.sub_assignments` (active) for checkpointed parents.
pub async fn grade_summary_sub_assignments(
    pool: &PgPool,
    parent_ids: &[i64],
) -> Result<Vec<GradeSummarySubAssignmentRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT a.parent_assignment_id, a.sub_assignment_tag,
                COALESCE((SELECT dt.reply_to_entry_required_count FROM discussion_topics dt
                          WHERE dt.assignment_id = a.parent_assignment_id ORDER BY dt.id LIMIT 1), 0)
                  AS reply_to_entry_required_count,
                a.id, a.title, a.assignment_group_id, a.position, a.due_at,
                a.points_possible::float8 AS points_possible,
                a.grading_type, a.grading_standard_id, a.submission_types,
                a.omit_from_final_grade, a.muted,
                COALESCE(a.only_visible_to_overrides, FALSE) AS only_visible_to_overrides,
                COALESCE(a.has_sub_assignments, FALSE) AS has_sub_assignments,
                a.peer_reviews, a.anonymous_peer_reviews, a.anonymous_grading,
                a.moderated_grading, a.grades_published_at,
                COALESCE(a.grader_names_visible_to_final_grader, TRUE) AS grader_names_visible_to_final_grader,
                a.turnitin_enabled, a.vericite_enabled, a.suppress_assignment,
                pp.post_manually
         FROM assignments a
         LEFT JOIN post_policies pp ON pp.assignment_id = a.id
         WHERE a.type = 'SubAssignment' AND a.parent_assignment_id = ANY($1)
           AND a.workflow_state <> 'deleted'
         ORDER BY a.id ASC",
    )
    .bind(parent_ids)
    .fetch_all(pool)
    .await
}

/// `Course#admin_visible_student_enrollments.pluck(:user_id)`
pub async fn admin_visible_student_ids(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT user_id FROM enrollments
         WHERE course_id = $1
           AND workflow_state NOT IN ('rejected', 'completed', 'deleted')
           AND type IN ('StudentEnrollment', 'StudentViewEnrollment')",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

/// Assignments `GroupMembership#update_cached_due_dates` recomputes for a
/// collaborative group: the category's assignments and graded discussions,
/// plus their active sub-assignments.
pub async fn group_category_due_date_assignments(
    pool: &PgPool,
    course_id: i64,
    category_id: i64,
) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "WITH parents AS (
             SELECT id FROM assignments
             WHERE context_type = 'Course' AND context_id = $1 AND group_category_id = $2
             UNION
             SELECT assignment_id FROM discussion_topics
             WHERE context_type = 'Course' AND context_id = $1 AND group_category_id = $2
               AND assignment_id IS NOT NULL
         )
         SELECT id FROM parents
         UNION
         SELECT a.id FROM assignments a JOIN parents p ON a.parent_assignment_id = p.id
         WHERE a.type = 'SubAssignment' AND a.workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .bind(category_id)
    .fetch_all(pool)
    .await
}

/// `process_cache_for_assignments`: soft-delete the user's submissions, touch
/// the assignments, then `SubmissionLifecycleManager.recompute_users_for_course`
/// (inline outside production; `update_grades: false`).
pub async fn membership_recompute_due_dates(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    assignment_ids: &[i64],
    user_id: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if assignment_ids.is_empty() {
        return Ok(());
    }
    { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query(
        "UPDATE submissions SET workflow_state = 'deleted', updated_at = $3
         WHERE user_id = $1 AND assignment_id = ANY($2) AND workflow_state <> 'deleted'",
    )
    .bind(scope.stored(user_id)?)
    .bind(scope.stored_slice(assignment_ids)?)
    .bind(now)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    { let mut scope = crate::shards::WriteScope::for_parent(pool, course_id).await?; let __r = sqlx::query("UPDATE assignments SET updated_at = $2 WHERE id = ANY($1)")
        .bind(scope.stored_slice(assignment_ids)?)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?; scope.tx.commit().await?; __r };
    crate::modules_rows::recompute_slm_for_users(pool, course_id, root_account_id, assignment_ids, &[user_id], now)
        .await
}

/// Any anonymous or moderated assignment (`SubmissionLifecycleManager` audits
/// their due date changes).
pub async fn any_auditable_assignment(pool: &PgPool, ids: &[i64]) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM assignments WHERE id = ANY($1)
           AND (COALESCE(anonymous_grading, FALSE) OR COALESCE(moderated_grading, FALSE)))",
    )
    .bind(ids)
    .fetch_one(pool)
    .await
}

/// `Course#any_assignment_in_closed_grading_period?`, read from the grading
/// periods `SubmissionLifecycleManager` cached on the students' submissions.
pub async fn any_assignment_in_closed_grading_period(
    pool: &PgPool,
    course_id: i64,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM submissions s
           JOIN assignments a ON a.id = s.assignment_id
           JOIN grading_periods gp ON gp.id = s.grading_period_id
           JOIN enrollments e ON e.user_id = s.user_id AND e.course_id = a.context_id
           WHERE a.context_type = 'Course' AND a.context_id = $1 AND a.workflow_state <> 'deleted'
             AND s.workflow_state <> 'deleted' AND gp.workflow_state = 'active' AND gp.close_date < $2
             AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
             AND e.workflow_state NOT IN ('rejected', 'deleted', 'inactive'))",
    )
    .bind(course_id)
    .bind(now)
    .fetch_one(pool)
    .await
}

pub async fn fail_progress(
    conn: &mut sqlx::PgConnection,
    progress_id: i64,
    message: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE progresses
         SET workflow_state = 'failed', message = $2, updated_at = $3
         WHERE id = $1",
    )
    .bind(progress_id)
    .bind(message)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn grade_summary_peer_review_sub_assignments(
    pool: &PgPool,
    parent_assignment_ids: &[i64],
) -> Result<Vec<GradeSummaryAssignmentRow>, sqlx::Error> {
    if parent_assignment_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as(
        "SELECT a.id, a.parent_assignment_id, a.title, a.assignment_group_id, a.position, a.due_at,
                a.points_possible::float8 AS points_possible,
                a.grading_type, a.grading_standard_id, a.submission_types,
                a.omit_from_final_grade, a.muted,
                COALESCE(a.only_visible_to_overrides, FALSE) AS only_visible_to_overrides,
                COALESCE(a.has_sub_assignments, FALSE) AS has_sub_assignments,
                a.peer_reviews, a.anonymous_peer_reviews, a.anonymous_grading,
                a.moderated_grading, a.grades_published_at,
                COALESCE(a.grader_names_visible_to_final_grader, TRUE) AS grader_names_visible_to_final_grader,
                a.turnitin_enabled, a.vericite_enabled, a.suppress_assignment,
                pp.post_manually
         FROM assignments a
         LEFT JOIN post_policies pp ON pp.assignment_id = a.id
         WHERE a.type = 'PeerReviewSubAssignment'
           AND a.parent_assignment_id = ANY($1)
           AND a.workflow_state NOT IN ('deleted', 'deleting', 'failed_to_duplicate')
         ORDER BY a.id ASC",
    )
    .bind(parent_assignment_ids)
    .fetch_all(pool)
    .await
}
