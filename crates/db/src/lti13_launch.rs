//! Reads an LTI 1.3 `ResourceLinkRequest` (`Lti::Messages::JwtMessage`)
//! needs beyond the tool and context rows.

use sqlx::PgPool;

/// The user columns the id_token claims read.
#[derive(Debug, sqlx::FromRow)]
pub struct LaunchUser {
    pub name: Option<String>,
    pub sortable_name: Option<String>,
    pub avatar_image_url: Option<String>,
    pub avatar_image_source: Option<String>,
}

pub async fn user(pool: &PgPool, id: i64) -> Result<Option<LaunchUser>, sqlx::Error> {
    sqlx::query_as("SELECT name, sortable_name, avatar_image_url, avatar_image_source FROM public.users WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `User#email`: `communication_channels.email.unretired.first&.path`.
pub async fn email(pool: &PgPool, user_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT path FROM public.communication_channels
         WHERE user_id = $1 AND path_type = 'email' AND workflow_state <> 'retired'
         ORDER BY position, id LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// Whether any of the user's pseudonyms carry a SIS id (`$Person.sourcedId`).
pub async fn has_sis_pseudonym(pool: &PgPool, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.pseudonyms WHERE user_id = $1 AND sis_user_id IS NOT NULL AND workflow_state <> 'deleted')",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `course.sis_source_id` (`$CourseSection.sourcedId`).
pub async fn course_sis_source_id(pool: &PgPool, course_id: i64) -> Result<Option<String>, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, Option<String>>("SELECT sis_source_id FROM public.courses WHERE id = $1")
        .bind(course_id)
        .fetch_optional(pool)
        .await?
        .flatten())
}

/// `@user.observer_enrollments.current.where(course_id:)` exists.
pub async fn observes_in_course(pool: &PgPool, user_id: i64, course_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.enrollments WHERE user_id = $1 AND course_id = $2
           AND type = 'ObserverEnrollment' AND workflow_state NOT IN ('deleted', 'rejected', 'completed', 'inactive'))",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_one(pool)
    .await
}

/// `developer_key.scopes`, as the YAML text the column holds.
pub async fn developer_key_scopes(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, Option<String>>("SELECT scopes FROM public.developer_keys WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .flatten())
}

/// The resource link of an assignment's first line item (`line_items.find(&:assignment_line_item?)`).
#[derive(Debug, sqlx::FromRow)]
pub struct ResourceLink {
    pub id: i64,
    pub resource_link_uuid: String,
    pub custom: Option<String>,
    pub lti_1_1_id: Option<String>,
    pub title: Option<String>,
}

pub async fn assignment_resource_link(pool: &PgPool, assignment_id: i64) -> Result<Option<ResourceLink>, sqlx::Error> {
    sqlx::query_as(
        "SELECT l.id, l.resource_link_uuid::text AS resource_link_uuid, l.custom::text AS custom, l.lti_1_1_id, l.title
         FROM (SELECT lti_resource_link_id FROM public.lti_line_items WHERE assignment_id = $1 ORDER BY created_at LIMIT 1) li
         JOIN public.lti_resource_links l ON l.id = li.lti_resource_link_id",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// A module item's `associated_asset_lti_resource_link`, with the title of
/// `ContentTag.find_by(associated_asset: link)` (`tag_from_resource_link`).
pub async fn tag_resource_link(pool: &PgPool, tag_id: i64) -> Result<Option<(ResourceLink, Option<String>)>, sqlx::Error> {
    #[derive(sqlx::FromRow)]
    struct Row {
        #[sqlx(flatten)]
        link: ResourceLink,
        tag_title: Option<String>,
    }
    let row: Option<Row> = sqlx::query_as(
        "SELECT l.id, l.resource_link_uuid::text AS resource_link_uuid, l.custom::text AS custom, l.lti_1_1_id, l.title,
                (SELECT t2.title FROM public.content_tags t2
                 WHERE t2.associated_asset_type = 'Lti::ResourceLink' AND t2.associated_asset_id = l.id LIMIT 1) AS tag_title
         FROM public.content_tags t
         JOIN public.lti_resource_links l ON l.id = t.associated_asset_id
         WHERE t.id = $1 AND t.associated_asset_type = 'Lti::ResourceLink'",
    )
    .bind(tag_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (r.link, r.tag_title)))
}

/// `content.lti_version` of a tag whose content is a `ContextExternalTool`
/// (any state).
pub async fn tool_lti_version(pool: &PgPool, tool_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT lti_version FROM public.context_external_tools WHERE id = $1")
        .bind(tool_id)
        .fetch_optional(pool)
        .await
}

/// `content_tags.link_settings` of the launching tag.
pub async fn tag_link_settings(pool: &PgPool, tag_id: i64) -> Result<Option<String>, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, Option<String>>("SELECT link_settings::text FROM public.content_tags WHERE id = $1")
        .bind(tag_id)
        .fetch_optional(pool)
        .await?
        .flatten())
}

/// `assignment.description`.
pub async fn assignment_description(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    Ok(sqlx::query_scalar::<_, Option<String>>("SELECT description FROM public.assignments WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .flatten())
}

/// What `migrate_to_1_3_if_needed!` looks at: whether an active line item
/// exists, and the primary resource link (`resource_link_uuid: lti_context_id`)
/// with its `lti_1_1_id`.
pub async fn migration_state(pool: &PgPool, assignment_id: i64) -> Result<(bool, bool, Option<(i64, Option<String>)>), sqlx::Error> {
    let active_items: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.lti_line_items WHERE assignment_id = $1 AND workflow_state = 'active')",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    let any_links: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.lti_resource_links WHERE context_type = 'Assignment' AND context_id = $1)",
    )
    .bind(assignment_id)
    .fetch_one(pool)
    .await?;
    let primary: Option<(i64, Option<String>)> = sqlx::query_as(
        "SELECT l.id, l.lti_1_1_id FROM public.lti_resource_links l JOIN public.assignments a ON a.id = $1
         WHERE l.context_type = 'Assignment' AND l.context_id = $1 AND l.resource_link_uuid::text = a.lti_context_id LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await?;
    Ok((active_items, any_links, primary))
}

pub async fn set_lti_1_1_id(pool: &PgPool, link_id: i64, value: &str, now: chrono::NaiveDateTime) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, link_id).await?;
    sqlx::query("UPDATE lti_resource_links SET lti_1_1_id = $2, updated_at = $3 WHERE id = $1")
        .bind(scope.stored(link_id)?)
        .bind(value)
        .bind(now)
        .execute(&mut *scope.tx)
        .await?;
    scope.tx.commit().await?;
    Ok(())
}

/// A tool behind an assignment's active asset processors, in the order
/// `assignment.lti_asset_processors.preload(:context_external_tool)` loads them.
#[derive(Debug, sqlx::FromRow)]
pub struct ProcessorTool {
    pub id: i64,
    pub name: String,
    pub context_type: Option<String>,
    pub context_id: Option<i64>,
    pub settings: Option<String>,
    pub asset_processor_eula_required: Option<bool>,
    pub developer_key_scopes: Option<String>,
    /// the user's active acceptance's `accepted`
    pub accepted: Option<bool>,
}

pub async fn asset_processor_tools(pool: &PgPool, assignment_id: i64, user_id: i64) -> Result<Vec<ProcessorTool>, sqlx::Error> {
    sqlx::query_as(
        "SELECT t.id, t.name, t.context_type, t.context_id, t.settings, t.asset_processor_eula_required,
                dk.scopes AS developer_key_scopes,
                (SELECT e.accepted FROM public.lti_asset_processor_eula_acceptances e
                  WHERE e.user_id = $2 AND e.context_external_tool_id = t.id AND e.workflow_state = 'active'
                  LIMIT 1) AS accepted
         FROM (SELECT context_external_tool_id FROM public.lti_asset_processors
               WHERE assignment_id = $1 AND workflow_state = 'active') ap
         JOIN public.context_external_tools t ON t.id = ap.context_external_tool_id
         LEFT JOIN public.developer_keys dk ON dk.id = t.developer_key_id",
    )
    .bind(assignment_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

/// An `Lti::AssetReport` with what `launch_report` and `ReportReviewRequest` read.
#[derive(Debug, sqlx::FromRow)]
pub struct ReportRow {
    pub asset_processor_id: i64,
    pub report_type: String,
    pub visible_to_owner: Option<bool>,
    pub extensions: Option<String>,
    pub asset_uuid: String,
    pub asset_attachment_id: Option<i64>,
    pub asset_entry_version_id: Option<i64>,
    pub asset_attempt: Option<i32>,
    pub submission_id: Option<i64>,
    pub submission_user_id: Option<i64>,
    pub submission_lti_id: Option<String>,
    pub submission_type: Option<String>,
    pub submission_attempt: Option<i32>,
}

pub async fn asset_report(pool: &PgPool, id: i64) -> Result<Option<ReportRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT r.lti_asset_processor_id AS asset_processor_id, r.report_type, r.visible_to_owner, r.extensions::text AS extensions,
                a.uuid::text AS asset_uuid, a.attachment_id AS asset_attachment_id,
                a.discussion_entry_version_id AS asset_entry_version_id, a.submission_attempt AS asset_attempt,
                s.id AS submission_id, s.user_id AS submission_user_id, s.lti_id AS submission_lti_id, s.submission_type,
                s.attempt AS submission_attempt
         FROM public.lti_asset_reports r
         JOIN public.lti_assets a ON a.id = r.lti_asset_id
         LEFT JOIN public.submissions s ON s.id = a.submission_id
         WHERE r.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// An `Lti::AssetProcessor` with its assignment.
#[derive(Debug, sqlx::FromRow)]
pub struct ProcessorRow {
    pub context_external_tool_id: i64,
    pub assignment_id: i64,
    pub url: Option<String>,
    pub report: Option<String>,
    pub custom: Option<String>,
    pub course_id: Option<i64>,
    pub assignment_title: Option<String>,
    pub assignment_lti_context_id: Option<String>,
}

pub async fn asset_processor(pool: &PgPool, id: i64) -> Result<Option<ProcessorRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT p.context_external_tool_id, p.assignment_id, p.url, p.report::text AS report, p.custom::text AS custom,
                CASE WHEN a.context_type = 'Course' THEN a.context_id END AS course_id,
                a.title AS assignment_title, a.lti_context_id AS assignment_lti_context_id
         FROM public.lti_asset_processors p JOIN public.assignments a ON a.id = p.assignment_id
         WHERE p.id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await
}

/// `lti_registrations.workflow_state`.
pub async fn registration_state(pool: &PgPool, id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT workflow_state FROM public.lti_registrations WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// `@assignment.context_module_tags.first`: `first` orders by id.
pub async fn assignment_first_module_tag_id(pool: &PgPool, assignment_id: i64) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.content_tags WHERE content_id = $1 AND content_type = 'Assignment' \
         AND tag_type = 'context_module' AND workflow_state <> 'deleted' ORDER BY id ASC LIMIT 1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// `Assignment.find_by(lti_context_id:)`: (id, context_type, context_id,
/// workflow_state, title).
pub async fn assignment_by_lti_context_id(
    pool: &PgPool,
    lti_context_id: &str,
) -> Result<Option<(i64, String, i64, String, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_type, context_id, workflow_state, title FROM public.assignments WHERE lti_context_id = $1 LIMIT 1",
    )
    .bind(lti_context_id)
    .fetch_optional(pool)
    .await
}

#[derive(Debug, sqlx::FromRow)]
pub struct SisPseudonymRow {
    pub id: i64,
    pub sis_user_id: Option<String>,
    pub sis_communication_channel_id: Option<i64>,
}

/// `SisPseudonym.for(user, context, type: :trusted, require_sis: true)`:
/// 1) course enrollment's `sis_pseudonym_id` (`ORDER BY e.id LIMIT 1`),
/// 2) home root_account pseudonym,
/// 3) any non-deleted pseudonym with non-null `sis_user_id`.
pub async fn sis_pseudonym(
    pool: &PgPool,
    user_id: i64,
    course_id: Option<i64>,
    root_account_id: i64,
) -> Result<Option<SisPseudonymRow>, sqlx::Error> {
    if let Some(cid) = course_id {
        if let Some(row) = sqlx::query_as::<_, SisPseudonymRow>(
            "SELECT p.id, p.sis_user_id, p.sis_communication_channel_id
             FROM public.enrollments e
             JOIN public.pseudonyms p ON p.id = e.sis_pseudonym_id
             WHERE e.course_id = $1 AND e.user_id = $2 AND e.sis_pseudonym_id IS NOT NULL
               AND p.sis_user_id IS NOT NULL AND p.workflow_state <> 'deleted'
             ORDER BY e.id LIMIT 1",
        )
        .bind(cid)
        .bind(user_id)
        .fetch_optional(pool)
        .await?
        {
            return Ok(Some(row));
        }
    }
    if let Some(row) = sqlx::query_as::<_, SisPseudonymRow>(
        "SELECT p.id, p.sis_user_id, p.sis_communication_channel_id
         FROM public.pseudonyms p
         WHERE p.user_id = $1 AND p.account_id = $2
           AND p.workflow_state <> 'deleted' AND p.sis_user_id IS NOT NULL
         ORDER BY (p.sis_user_id IS NULL), p.unique_id, p.position LIMIT 1",
    )
    .bind(user_id)
    .bind(root_account_id)
    .fetch_optional(pool)
    .await?
    {
        return Ok(Some(row));
    }
    sqlx::query_as::<_, SisPseudonymRow>(
        "SELECT p.id, p.sis_user_id, p.sis_communication_channel_id
         FROM public.pseudonyms p
         WHERE p.user_id = $1 AND p.workflow_state <> 'deleted' AND p.sis_user_id IS NOT NULL
         ORDER BY (p.sis_user_id IS NULL), p.unique_id, p.position LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `sis_ps.sis_communication_channel&.path || sis_ps.communication_channels.ordered.active.first&.path`.
pub async fn sis_email_for_pseudonym(
    pool: &PgPool,
    pseudonym_id: i64,
    sis_cc_id: Option<i64>,
) -> Result<Option<String>, sqlx::Error> {
    if let Some(cc_id) = sis_cc_id {
        if let Some(path) = sqlx::query_scalar::<_, String>(
            "SELECT path FROM public.communication_channels WHERE id = $1",
        )
        .bind(cc_id)
        .fetch_optional(pool)
        .await?
        {
            return Ok(Some(path));
        }
    }
    sqlx::query_scalar(
        "SELECT path FROM public.communication_channels
         WHERE pseudonym_id = $1 AND workflow_state = 'active'
         ORDER BY position, id LIMIT 1",
    )
    .bind(pseudonym_id)
    .fetch_optional(pool)
    .await
}

/// Associated observees' `(user_id, lti_id, lti_context_id)` for LTI 1.3 (`role_scope_mentor` uses `lti_id`)
/// and LTI 1.1 (`LtiUserCreator#current_course_observee_lti_context_ids` uses `lti_context_id`).
pub async fn current_observee_ids(
    pool: &PgPool,
    user_id: i64,
    course_id: i64,
) -> Result<Vec<(i64, Option<String>, Option<String>)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.lti_id, u.lti_context_id
         FROM public.enrollments e
         JOIN public.users u ON u.id = e.associated_user_id
         WHERE e.user_id = $1 AND e.course_id = $2
           AND e.type = 'ObserverEnrollment'
           AND e.workflow_state NOT IN ('deleted', 'rejected', 'completed', 'inactive')
         ORDER BY e.id",
    )
    .bind(user_id)
    .bind(course_id)
    .fetch_all(pool)
    .await
}
