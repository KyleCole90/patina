//! Rows for the course settings page (`GET /courses/:id/settings`).

use std::collections::HashMap;

use chrono::NaiveDateTime;
use sqlx::PgPool;

const COURSE_ROLE_TYPES: &str =
    "('StudentEnrollment', 'TeacherEnrollment', 'TaEnrollment', 'DesignerEnrollment', 'ObserverEnrollment')";

pub struct RoleData {
    /// Any active or inactive custom course role in the course account chain.
    pub has_custom_roles: bool,
    pub built_in_role_ids: HashMap<String, i64>,
    /// Distinct current users per enrollment type on built-in roles, for a
    /// viewer with `:full` enrollment visibility.
    pub base_counts: HashMap<String, i64>,
    /// `available_custom_course_roles(include_inactive: true)` with counts:
    /// active first, then by the account's place in the chain (the course's
    /// account first). Rails' `sort_by` leaves ties unordered; here by id.
    pub custom_roles: Vec<CustomRole>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CustomRole {
    pub id: i64,
    pub base_role_type: String,
    pub name: String,
    pub workflow_state: String,
    pub depth: i32,
    pub count: i64,
}

/// `Role.custom_roles_and_counts_for_course(course, user, include_inactive: true)`
/// for `:full` (None) or `:sections` visibility.
pub async fn role_data(
    pool: &PgPool,
    course_id: i64,
    account_id: i64,
    root_account_id: i64,
    section_ids: Option<&[i64]>,
) -> Result<RoleData, sqlx::Error> {
    let has_custom_roles: bool = sqlx::query_scalar(&format!(
        "WITH RECURSIVE chain AS (
           SELECT id, parent_account_id FROM public.accounts WHERE id = $1
           UNION ALL
           SELECT a.id, a.parent_account_id FROM public.accounts a JOIN chain c ON a.id = c.parent_account_id
         )
         SELECT EXISTS(SELECT 1 FROM public.roles
           WHERE account_id IN (SELECT id FROM chain)
             AND workflow_state IN ('active', 'inactive')
             AND base_role_type IN {COURSE_ROLE_TYPES})"
    ))
    .bind(account_id)
    .fetch_one(pool)
    .await?;
    let built: Vec<(String, i64)> = sqlx::query_as(&format!(
        "SELECT name, id FROM public.roles
         WHERE workflow_state = 'built_in' AND root_account_id = $1 AND name IN {COURSE_ROLE_TYPES}"
    ))
    .bind(root_account_id)
    .fetch_all(pool)
    .await?;
    let ids: Vec<i64> = built.iter().map(|b| b.1).collect();
    let counts: Vec<(String, i64)> = sqlx::query_as(
        "SELECT e.type, COUNT(DISTINCT e.user_id)
         FROM public.enrollments e JOIN public.users u ON u.id = e.user_id
         WHERE e.course_id = $1 AND e.role_id = ANY($2)
           AND ($3::bigint[] IS NULL OR e.course_section_id = ANY($3))
           AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
         GROUP BY e.type",
    )
    .bind(course_id)
    .bind(&ids)
    .bind(section_ids)
    .fetch_all(pool)
    .await?;
    let custom_roles: Vec<CustomRole> = sqlx::query_as(&format!(
        "WITH RECURSIVE chain AS (
           SELECT id, parent_account_id, 0 AS depth FROM public.accounts WHERE id = $1
           UNION ALL
           SELECT a.id, a.parent_account_id, c.depth + 1 FROM public.accounts a JOIN chain c ON a.id = c.parent_account_id
         )
         SELECT r.id, r.base_role_type, r.name, r.workflow_state, c.depth,
                (SELECT COUNT(DISTINCT e.user_id) FROM public.enrollments e
                  WHERE e.course_id = $2 AND e.role_id = r.id
                    AND ($3::bigint[] IS NULL OR e.course_section_id = ANY($3))
                    AND e.workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')) AS count
           FROM public.roles r JOIN chain c ON c.id = r.account_id
          WHERE r.workflow_state IN ('active', 'inactive') AND r.base_role_type IN {COURSE_ROLE_TYPES}
          ORDER BY (r.workflow_state = 'active') DESC, c.depth, r.id"
    ))
    .bind(account_id)
    .bind(course_id)
    .bind(section_ids)
    .fetch_all(pool)
    .await?;
    Ok(RoleData {
        custom_roles,
        has_custom_roles,
        built_in_role_ids: built.into_iter().collect(),
        base_counts: counts.into_iter().collect(),
    })
}

#[derive(sqlx::FromRow)]
pub struct SectionRow {
    pub id: i64,
    pub course_id: i64,
    pub crosslist_id: Option<i64>,
    pub crosslist_name: Option<String>,
    pub name: String,
    pub sis_source_id: Option<String>,
    pub default_section: Option<bool>,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub enrollment_count: i64,
}

/// `course_sections.active.union(moved_sections.active)` ordered by name
/// (collation key), with `enrollments.not_fake.where.not(workflow_state: "rejected").count`.
pub async fn sections(pool: &PgPool, course_id: i64) -> Result<Vec<SectionRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT s.id, s.course_id, other.id AS crosslist_id, other.name AS crosslist_name,
                COALESCE(s.name, '') AS name, s.sis_source_id,
                s.default_section, s.start_at, s.end_at,
                (SELECT COUNT(*) FROM public.enrollments e
                  WHERE e.course_section_id = s.id AND e.type <> 'StudentViewEnrollment'
                    AND e.workflow_state <> 'rejected') AS enrollment_count
         FROM (
             SELECT * FROM public.course_sections WHERE course_id = $1 AND workflow_state <> 'deleted'
             UNION
             SELECT * FROM public.course_sections WHERE nonxlist_course_id = $1 AND workflow_state <> 'deleted'
         ) s
         LEFT JOIN public.courses other ON other.id =
             CASE WHEN s.course_id = $1 THEN s.nonxlist_course_id ELSE s.course_id END
         ORDER BY s.name COLLATE \"und-u-kn-true\"",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[derive(sqlx::FromRow)]
pub struct MasterTemplateRow {
    pub default_restrictions: Option<String>,
    pub use_default_restrictions_by_type: Option<bool>,
    pub default_restrictions_by_type: Option<String>,
}

#[derive(sqlx::FromRow)]
pub struct SubscriptionRow {
    pub id: i64,
    pub master_course_id: i64,
    pub master_course_name: String,
    pub last_migration_id: Option<i64>,
}

pub struct BlueprintInfo {
    pub master_template: Option<MasterTemplateRow>,
    pub child_subscription: Option<SubscriptionRow>,
    pub has_non_fake_students: bool,
    pub has_observers: bool,
}

pub async fn blueprint_info(pool: &PgPool, course_id: i64) -> Result<BlueprintInfo, sqlx::Error> {
    let master_template = sqlx::query_as(
        "SELECT default_restrictions, use_default_restrictions_by_type, default_restrictions_by_type
         FROM public.master_courses_master_templates
         WHERE course_id = $1 AND workflow_state = 'active' ORDER BY id LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    let child_subscription = sqlx::query_as(
        "SELECT cs.id, c.id AS master_course_id, COALESCE(c.name, '') AS master_course_name,
                (SELECT cm.id FROM public.content_migrations cm
                  WHERE cm.context_type = 'Course' AND cm.context_id = $1 AND cm.child_subscription_id = cs.id
                  ORDER BY cm.id DESC LIMIT 1) AS last_migration_id
         FROM public.master_courses_child_subscriptions cs
         JOIN public.master_courses_master_templates mt ON mt.id = cs.master_template_id
         JOIN public.courses c ON c.id = mt.course_id
         WHERE cs.child_course_id = $1 AND cs.workflow_state = 'active'
         ORDER BY cs.id LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    let (has_non_fake_students, has_observers): (bool, bool) = sqlx::query_as(
        "SELECT
           EXISTS(SELECT 1 FROM public.enrollments WHERE course_id = $1 AND type = 'StudentEnrollment'
                    AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')),
           EXISTS(SELECT 1 FROM public.enrollments WHERE course_id = $1 AND type = 'ObserverEnrollment'
                    AND workflow_state NOT IN ('rejected', 'deleted'))",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok(BlueprintInfo { master_template, child_subscription, has_non_fake_students, has_observers })
}

/// `Account.site_admin.account_users_for(user).present?`
pub async fn has_site_admin_account_user(pool: &PgPool, user_id: i64, site_admin_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.account_users
           WHERE account_id = $2 AND user_id = $1 AND workflow_state = 'active')",
    )
    .bind(user_id)
    .bind(site_admin_id)
    .fetch_one(pool)
    .await
}

#[derive(sqlx::FromRow)]
pub struct TermRow {
    pub id: i64,
    pub name: String,
    pub sis_source_id: Option<String>,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub student_override_start_at: Option<NaiveDateTime>,
    pub student_override_end_at: Option<NaiveDateTime>,
    pub has_student_override: bool,
}

pub async fn enrollment_term(pool: &PgPool, term_id: i64) -> Result<Option<TermRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, COALESCE(t.name, '') AS name, t.sis_source_id, t.start_at, t.end_at,
                o.start_at AS student_override_start_at, o.end_at AS student_override_end_at,
                o.id IS NOT NULL AS has_student_override
         FROM public.enrollment_terms t
         LEFT JOIN LATERAL (SELECT id, start_at, end_at FROM public.enrollment_dates_overrides
                            WHERE enrollment_term_id = t.id AND enrollment_type = 'StudentEnrollment'
                            LIMIT 1) o ON true
         WHERE t.id = $1",
    )
    .bind(term_id)
    .fetch_optional(pool)
    .await
}

#[derive(sqlx::FromRow)]
pub struct GradingStandardRow {
    pub id: i64,
    pub title: Option<String>,
    pub data: Option<String>,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
}

pub async fn grading_standard(pool: &PgPool, id: i64) -> Result<Option<GradingStandardRow>, sqlx::Error> {
    sqlx::query_as("SELECT id, title, data, context_type, context_id FROM public.grading_standards WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

#[derive(sqlx::FromRow)]
pub struct SubaccountTreeRow {
    pub id: i64,
    pub name: String,
    pub parent_account_id: Option<i64>,
    /// Whether any account in the tree stores a `horizon_account` setting
    /// (then `horizon_account?` needs the setting chain and a feature flag).
    pub has_horizon_setting: bool,
}

/// The account plus its active descendants (`sub_account_ids_recursive`),
/// ordered by id like `find_in_batches`.
pub async fn subaccount_tree(pool: &PgPool, account_id: i64) -> Result<Vec<SubaccountTreeRow>, sqlx::Error> {
    sqlx::query_as(
        "WITH RECURSIVE t AS (
           SELECT id FROM public.accounts WHERE parent_account_id = $1 AND workflow_state <> 'deleted'
           UNION
           SELECT a.id FROM public.accounts a JOIN t ON a.parent_account_id = t.id
            WHERE a.workflow_state <> 'deleted'
         )
         SELECT a.id, COALESCE(a.name, '') AS name, a.parent_account_id,
                COALESCE(a.settings, '') LIKE '%horizon_account%' AS has_horizon_setting
         FROM public.accounts a WHERE a.id = $1 OR a.id IN (SELECT id FROM t)
         ORDER BY a.name COLLATE \"und-x-icu\", a.id",
    )
    .bind(account_id)
    .fetch_all(pool)
    .await
}

/// `root_account.self_registration?`: the first active canvas
/// authentication provider has `jit_provisioning`.
pub async fn root_self_registration(pool: &PgPool, root_account_id: i64) -> Result<bool, sqlx::Error> {
    let v: Option<Option<bool>> = sqlx::query_scalar(
        "SELECT jit_provisioning FROM public.authentication_providers
         WHERE account_id = $1 AND workflow_state = 'active' AND auth_type = 'canvas'
         ORDER BY id LIMIT 1",
    )
    .bind(root_account_id)
    .fetch_optional(pool)
    .await?;
    Ok(v.flatten().unwrap_or(false))
}

pub async fn has_self_enrollment_code(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT self_enrollment_code IS NOT NULL FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_one(pool)
        .await
}

/// `course.unpublishable?`: no point data on a live assignment's
/// submission from a real student.
pub async fn unpublishable(pool: &PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT NOT EXISTS(
           SELECT 1 FROM public.submissions s
           JOIN public.assignments a ON a.id = s.assignment_id
           WHERE s.course_id = $1 AND s.workflow_state <> 'deleted' AND a.workflow_state <> 'deleted'
             AND (s.score IS NOT NULL OR s.grade IS NOT NULL)
             AND s.user_id IN (SELECT user_id FROM public.enrollments
                               WHERE course_id = $1 AND type = 'StudentEnrollment' AND workflow_state <> 'deleted'))",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct AlertRow {
    pub id: i64,
    pub recipients: String,
    pub repetition: Option<i32>,
}

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct AlertCriterionRow {
    pub id: i64,
    pub alert_id: i64,
    pub criterion_type: Option<String>,
    pub threshold: Option<f64>,
}

pub async fn course_alerts(
    pool: &PgPool,
    course_id: i64,
) -> Result<(Vec<AlertRow>, Vec<AlertCriterionRow>), sqlx::Error> {
    let alerts: Vec<AlertRow> = sqlx::query_as(
        "SELECT id, recipients, repetition FROM public.alerts
         WHERE context_type = 'Course' AND context_id = $1
         ORDER BY id ASC",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    if alerts.is_empty() {
        return Ok((alerts, vec![]));
    }
    let ids: Vec<i64> = alerts.iter().map(|a| a.id).collect();
    let criteria: Vec<AlertCriterionRow> = sqlx::query_as(
        "SELECT id, alert_id, criterion_type, threshold FROM public.alert_criteria
         WHERE alert_id = ANY($1)
         ORDER BY id ASC",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await?;
    Ok((alerts, criteria))
}

/// `Course#export_warnings`: (course_has_inactive_gs, any_active_assignment_has_inactive_gs).
pub async fn course_export_warning_flags(
    pool: &PgPool,
    course_id: i64,
    grading_standard_id: Option<i64>,
) -> Result<(bool, bool), sqlx::Error> {
    let course_inactive = if let Some(gs_id) = grading_standard_id {
        sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM public.grading_standards
                WHERE id = $1 AND workflow_state <> 'active'
            )",
        )
        .bind(gs_id)
        .fetch_one(pool)
        .await?
    } else {
        false
    };
    let asg_inactive: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM public.assignments a
            JOIN public.grading_standards gs ON gs.id = a.grading_standard_id
            WHERE a.context_type = 'Course' AND a.context_id = $1
              AND a.workflow_state <> 'deleted'
              AND gs.workflow_state <> 'active'
        )",
    )
    .bind(course_id)
    .fetch_one(pool)
    .await?;
    Ok((course_inactive, asg_inactive))
}

/// `Account#manually_created_courses_account` lookup (existing row only).
pub async fn manually_created_courses_account_id(
    pool: &PgPool,
    root_account_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.accounts
         WHERE root_account_id = $1 AND workflow_state <> 'deleted'
           AND settings LIKE '%manually_created_courses_account: true%'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(root_account_id)
    .fetch_optional(pool)
    .await
}

pub async fn course_abstract_course_id(
    pool: &PgPool,
    course_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT abstract_course_id FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await
        .map(Option::flatten)
}

pub async fn set_course_abstract_course_id(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    course_id: i64,
    abstract_course_id: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE public.courses SET abstract_course_id = $1 WHERE id = $2")
        .bind(abstract_course_id)
        .bind(course_id)
        .execute(&mut **tx)
        .await
        .map(drop)
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ArEnrollmentRow {
    pub id: i64,
    pub user_id: i64,
    pub course_id: i64,
    pub workflow_state: String,
    pub created_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub associated_user_id: Option<i64>,
    pub sis_batch_id: Option<i64>,
    pub start_at: Option<NaiveDateTime>,
    pub end_at: Option<NaiveDateTime>,
    pub course_section_id: i64,
    pub root_account_id: i64,
    pub completed_at: Option<NaiveDateTime>,
    pub self_enrolled: Option<bool>,
    pub grade_publishing_status: Option<String>,
    pub last_publish_attempt_at: Option<NaiveDateTime>,
    pub stuck_sis_fields: Option<String>,
    pub grade_publishing_message: Option<String>,
    pub limit_privileges_to_course_section: Option<bool>,
    pub last_activity_at: Option<NaiveDateTime>,
    pub total_activity_time: Option<i32>,
    pub role_id: i64,
    pub sis_pseudonym_id: Option<i64>,
    pub last_attended_at: Option<NaiveDateTime>,
    pub temporary_enrollment_source_user_id: Option<i64>,
    pub temporary_enrollment_pairing_id: Option<i64>,
    pub archived_at: Option<NaiveDateTime>,
}

pub async fn load_ar_enrollment(
    pool: &PgPool,
    eid: i64,
) -> Result<ArEnrollmentRow, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, user_id, course_id, workflow_state, created_at, updated_at,
                associated_user_id, sis_batch_id, start_at, end_at, course_section_id,
                root_account_id, completed_at, self_enrolled, grade_publishing_status,
                last_publish_attempt_at, stuck_sis_fields, grade_publishing_message,
                limit_privileges_to_course_section, last_activity_at, total_activity_time,
                role_id, sis_pseudonym_id, last_attended_at,
                temporary_enrollment_source_user_id, temporary_enrollment_pairing_id, archived_at
         FROM public.enrollments WHERE id = $1",
    )
    .bind(eid)
    .fetch_one(pool)
    .await
}

/// `course_sections.active.each`: no ORDER BY, so the scan's physical order.
pub async fn active_section_ids_scan_order(pool: &PgPool, course_id: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.course_sections WHERE course_id = $1 AND workflow_state = 'active' ORDER BY ctid",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn create_test_student_for_course(
    pool: &PgPool,
    course_id: i64,
    root_account_id: i64,
    course_name: &str,
    sv_role_id: i64,
    section_ids: &[i64],
    enc_key: &str,
    u_uuid: &str,
    lti_id: &str,
    p_tok: &str,
    s_tok: &str,
    per_tok: &str,
    enr_uuids: &[String],
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let new_fake_id: i64 = sqlx::query_scalar(
        // `User.new(name:)` outside `process_as_sis` sticks the changed
        // sticky fields; the pseudonym's save adds its root account
        "INSERT INTO public.users (
            name, sortable_name, workflow_state, uuid, lti_context_id,
            preferences, root_account_ids, stuck_sis_fields, created_at, updated_at
         ) VALUES ('Test Student', 'Student, Test', 'registered', $1, $2,
            E'---\\n:fake_student: true\\n', ARRAY[$4]::bigint[], 'name,sortable_name', $3, $3)
         RETURNING id",
    )
    .bind(u_uuid)
    .bind(lti_id)
    .bind(now)
    .bind(root_account_id)
    .fetch_one(&mut *tx)
    .await?;

    let unique_id = canvas_core::token::hashed(&format!("Test Student_{new_fake_id}"), enc_key);
    sqlx::query(
        "INSERT INTO public.pseudonyms (
            user_id, account_id, workflow_state, unique_id, unique_id_normalized,
            crypted_password, password_salt, persistence_token, single_access_token,
            perishable_token, position, password_auto_generated, stuck_sis_fields, created_at, updated_at
         ) VALUES ($1, $2, 'active', $3, $3, '', '', $4, $5, $6, 1, true, 'unique_id,workflow_state', $7, $7)",
    )
    .bind(new_fake_id)
    .bind(root_account_id)
    .bind(&unique_id)
    .bind(p_tok)
    .bind(s_tok)
    .bind(per_tok)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    let mut secs = section_ids.to_vec();
    if secs.is_empty() {
        let sec_id = crate::courses_rows::find_or_create_default_section(
            &mut tx,
            course_id,
            root_account_id,
            course_name,
            now,
        )
        .await?;
        secs.push(sec_id);
    }
    let uuids: Vec<&str> = (0..secs.len()).map(|i| enr_uuids.get(i).map(String::as_str).unwrap_or(u_uuid)).collect();
    insert_test_student_enrollments(&mut tx, new_fake_id, course_id, root_account_id, sv_role_id, &secs, &uuids, now).await?;
    tx.commit().await?;
    Ok(new_fake_id)
}

/// `Course#enroll_user(fake, "StudentViewEnrollment", section:)` creating
/// one active enrollment per section (`sync_enrollments`).
#[allow(clippy::too_many_arguments)]
pub async fn insert_test_student_enrollments(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    fake_id: i64,
    course_id: i64,
    root_account_id: i64,
    sv_role_id: i64,
    section_ids: &[i64],
    uuids: &[&str],
    now: NaiveDateTime,
) -> Result<Vec<i64>, sqlx::Error> {
    let mut ids = Vec::with_capacity(section_ids.len());
    for (sec_id, e_uuid) in section_ids.iter().zip(uuids) {
        let enr_id: i64 = sqlx::query_scalar(
            "INSERT INTO public.enrollments (
                user_id, course_id, course_section_id, type, workflow_state,
                role_id, root_account_id, uuid, limit_privileges_to_course_section,
                created_at, updated_at
             ) VALUES ($1, $2, $3, 'StudentViewEnrollment', 'active', $4, $5, $6, false, $7, $7)
             RETURNING id",
        )
        .bind(fake_id)
        .bind(course_id)
        .bind(sec_id)
        .bind(sv_role_id)
        .bind(root_account_id)
        .bind(e_uuid)
        .bind(now)
        .fetch_one(&mut **tx)
        .await?;
        crate::enrollments_store::upsert_enrollment_state(&mut **tx, enr_id, root_account_id, "active", None, None, false, now)
            .await?;
        // the enrollment's `after_save :recalculate_enrollment_state` saves it once more
        sqlx::query("UPDATE public.enrollment_states SET lock_version = 1 WHERE enrollment_id = $1 AND lock_version = 0")
            .bind(enr_id)
            .execute(&mut **tx)
            .await?;
        ids.push(enr_id);
    }
    Ok(ids)
}

/// The sections `Course#sync_enrollments` would add a test student
/// enrollment to: active sections where the fake student has no
/// StudentViewEnrollment with the built-in role. `None` when one it finds
/// needs `enroll_user`'s reuse path (inactive, privileges limited, an
/// associated user, or a cross-listed match from another course).
pub async fn test_student_missing_sections(
    pool: &PgPool,
    course_id: i64,
    fake_id: i64,
    sv_role_id: i64,
    section_ids: &[i64],
) -> Result<Option<Vec<i64>>, sqlx::Error> {
    let mut missing = Vec::new();
    for &sec in section_ids {
        let rows: Vec<(i64, String, bool, Option<i64>)> = sqlx::query_as(
            "SELECT course_id, workflow_state, COALESCE(limit_privileges_to_course_section, false), associated_user_id
             FROM public.enrollments
             WHERE user_id = $1 AND type = 'StudentViewEnrollment' AND role_id = $2 AND course_section_id = $3
             ORDER BY id",
        )
        .bind(fake_id)
        .bind(sv_role_id)
        .bind(sec)
        .fetch_all(pool)
        .await?;
        let own: Vec<_> = rows.iter().filter(|r| r.0 == course_id).collect();
        match own.first() {
            None if rows.is_empty() => missing.push(sec),
            Some((_, ws, false, None)) if own.len() == 1 && ws.as_str() == "active" => {}
            _ => return Ok(None),
        }
    }
    Ok(Some(missing))
}
