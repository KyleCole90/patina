//! Postgres queries for `ContextController#undelete_index` and `#undelete_item`.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgPool};

#[derive(Clone, Debug, FromRow)]
pub struct DeletedItemRow {
    pub id: i64,
    pub kind: String,
    pub class_name: String,
    pub asset_prefix: String,
    pub display_name: Option<String>,
    pub details: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub sort_at: NaiveDateTime,
}

/// Checks deleted items in a Course across all `ContextController::ITEM_TYPES`.
pub async fn course_deleted_items(
    pool: &PgPool,
    course_id: i64,
    can_del_gc: bool,
    can_del_tags: bool,
) -> Result<Vec<DeletedItemRow>, sqlx::Error> {
    let mut items: Vec<DeletedItemRow> = Vec::new();

    // DiscussionTopic (only restorable: root_topic_id IS NULL and no group category subtopic)
    let topics: Vec<(i64, Option<String>, Option<String>, NaiveDateTime, NaiveDateTime, Option<i64>)> =
        sqlx::query_as(
            "SELECT id, title, message, created_at, updated_at, root_topic_id
             FROM public.discussion_topics
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'deleted'
             ORDER BY updated_at DESC LIMIT 50",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
    for (id, title, msg, c, u, root_topic_id) in topics {
        if root_topic_id.is_some() {
            continue;
        }
        items.push(DeletedItemRow {
            id,
            kind: "discussion_topic".into(),
            class_name: "DiscussionTopic".into(),
            asset_prefix: "discussion_topic".into(),
            display_name: title,
            details: msg,
            created_at: c,
            updated_at: u,
            sort_at: u,
        });
    }

    // AssignmentGroup
    let ags: Vec<(i64, Option<String>, NaiveDateTime, NaiveDateTime)> = sqlx::query_as(
        "SELECT id, name, created_at, updated_at FROM public.assignment_groups
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'deleted'
         ORDER BY updated_at DESC LIMIT 50",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (id, name, c, u) in ags {
        items.push(DeletedItemRow {
            id,
            kind: "assignment_group".into(),
            class_name: "AssignmentGroup".into(),
            asset_prefix: "assignment_group".into(),
            display_name: name,
            details: None,
            created_at: c,
            updated_at: u,
            sort_at: u,
        });
    }

    // Assignment
    let asgns: Vec<(i64, Option<String>, Option<String>, NaiveDateTime, NaiveDateTime)> =
        sqlx::query_as(
            "SELECT id, title, description, created_at, updated_at FROM public.assignments
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'deleted'
             ORDER BY updated_at DESC LIMIT 50",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
    for (id, title, desc, c, u) in asgns {
        items.push(DeletedItemRow {
            id,
            kind: "assignment".into(),
            class_name: "Assignment".into(),
            asset_prefix: "assignment".into(),
            display_name: title,
            details: desc,
            created_at: c,
            updated_at: u,
            sort_at: u,
        });
    }

    // Collaboration
    let collabs: Vec<(i64, Option<String>, Option<String>, NaiveDateTime, NaiveDateTime)> =
        sqlx::query_as(
            "SELECT id, title, description, created_at, updated_at FROM public.collaborations
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'deleted'
             ORDER BY updated_at DESC LIMIT 50",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
    for (id, title, desc, c, u) in collabs {
        items.push(DeletedItemRow {
            id,
            kind: "collaboration".into(),
            class_name: "Collaboration".into(),
            asset_prefix: "collaboration".into(),
            display_name: title,
            details: desc,
            created_at: c,
            updated_at: u,
            sort_at: u,
        });
    }

    // ContextModule
    let mods: Vec<(i64, Option<String>, NaiveDateTime, NaiveDateTime)> = sqlx::query_as(
        "SELECT id, name, created_at, updated_at FROM public.context_modules
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'deleted'
         ORDER BY updated_at DESC LIMIT 50",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (id, name, c, u) in mods {
        items.push(DeletedItemRow {
            id,
            kind: "context_module".into(),
            class_name: "ContextModule".into(),
            asset_prefix: "context_module".into(),
            display_name: name,
            details: None,
            created_at: c,
            updated_at: u,
            sort_at: u,
        });
    }

    // Enrollments (mark as enrollment so caller can fall back for complex rendering)
    let enrs: Vec<(i64, NaiveDateTime, NaiveDateTime)> = sqlx::query_as(
        "SELECT id, created_at, updated_at FROM public.enrollments
         WHERE course_id = $1 AND workflow_state = 'deleted'
         ORDER BY updated_at DESC LIMIT 50",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (id, c, u) in enrs {
        items.push(DeletedItemRow {
            id,
            kind: "enrollment".into(),
            class_name: "Enrollment".into(),
            asset_prefix: "enrollment".into(),
            display_name: None,
            details: None,
            created_at: c,
            updated_at: u,
            sort_at: u,
        });
    }

    // Group
    let grps: Vec<(i64, Option<String>, Option<String>, NaiveDateTime, NaiveDateTime, Option<NaiveDateTime>)> =
        sqlx::query_as(
            "SELECT id, name, description, created_at, updated_at, deleted_at FROM public.groups
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'deleted'
             ORDER BY updated_at DESC LIMIT 50",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
    for (id, name, desc, c, u, d) in grps {
        items.push(DeletedItemRow {
            id,
            kind: "group".into(),
            class_name: "Group".into(),
            asset_prefix: "group".into(),
            display_name: name,
            details: desc,
            created_at: c,
            updated_at: u,
            sort_at: d.unwrap_or(u),
        });
    }

    // Quizzes
    let quizzes: Vec<(i64, Option<String>, Option<String>, NaiveDateTime, NaiveDateTime)> =
        sqlx::query_as(
            "SELECT id, title, description, created_at, updated_at FROM public.quizzes
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'deleted'
             ORDER BY updated_at DESC LIMIT 50",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
    for (id, title, desc, c, u) in quizzes {
        items.push(DeletedItemRow {
            id,
            kind: "quiz".into(),
            class_name: "Quizzes::Quiz".into(),
            asset_prefix: "quiz".into(),
            display_name: title,
            details: desc,
            created_at: c,
            updated_at: u,
            sort_at: u,
        });
    }

    // Rubrics
    let rubrics: Vec<(i64, Option<String>, Option<String>, NaiveDateTime, NaiveDateTime)> =
        sqlx::query_as(
            "SELECT id, title, description, created_at, updated_at FROM public.rubrics
             WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'deleted'
             ORDER BY updated_at DESC LIMIT 50",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
    for (id, title, desc, c, u) in rubrics {
        items.push(DeletedItemRow {
            id,
            kind: "rubric".into(),
            class_name: "Rubric".into(),
            asset_prefix: "rubric".into(),
            display_name: title,
            details: desc,
            created_at: c,
            updated_at: u,
            sort_at: u,
        });
    }

    // WikiPages
    let pages: Vec<(i64, Option<String>, NaiveDateTime, NaiveDateTime)> = sqlx::query_as(
        "SELECT wp.id, wp.title, wp.created_at, wp.updated_at
         FROM public.wiki_pages wp
         INNER JOIN public.courses c ON c.wiki_id = wp.wiki_id
         WHERE c.id = $1 AND wp.workflow_state = 'deleted'
         ORDER BY wp.updated_at DESC LIMIT 50",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (id, title, c, u) in pages {
        items.push(DeletedItemRow {
            id,
            kind: "wiki_page".into(),
            class_name: "WikiPage".into(),
            asset_prefix: "wiki_page".into(),
            display_name: title,
            details: None,
            created_at: c,
            updated_at: u,
            sort_at: u,
        });
    }

    // RubricAssociations
    let ras: Vec<(i64, Option<String>, NaiveDateTime, NaiveDateTime)> = sqlx::query_as(
        "SELECT id, title, created_at, updated_at FROM public.rubric_associations
         WHERE context_type = 'Course' AND context_id = $1 AND workflow_state = 'deleted'
         ORDER BY updated_at DESC LIMIT 50",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;
    for (id, title, c, u) in ras {
        items.push(DeletedItemRow {
            id,
            kind: "rubric_association".into(),
            class_name: "RubricAssociation".into(),
            asset_prefix: "rubric_association".into(),
            display_name: title,
            details: None,
            created_at: c,
            updated_at: u,
            sort_at: u,
        });
    }

    // Attachments
    let atts: Vec<(i64, Option<String>, NaiveDateTime, NaiveDateTime, Option<NaiveDateTime>)> =
        sqlx::query_as(
            "SELECT id, display_name, created_at, updated_at, deleted_at FROM public.attachments
             WHERE context_type = 'Course' AND context_id = $1 AND file_state = 'deleted'
             ORDER BY deleted_at DESC LIMIT 50",
        )
        .bind(course_id)
        .fetch_all(pool)
        .await?;
    for (id, name, c, u, d) in atts {
        items.push(DeletedItemRow {
            id,
            kind: "attachment".into(),
            class_name: "Attachment".into(),
            asset_prefix: "attachment".into(),
            display_name: name,
            details: None,
            created_at: c,
            updated_at: u,
            sort_at: d.unwrap_or(u),
        });
    }

    // GroupCategories
    if can_del_gc || can_del_tags {
        let gcs: Vec<(i64, Option<String>, NaiveDateTime, NaiveDateTime, Option<NaiveDateTime>, bool)> =
            sqlx::query_as(
                "SELECT id, name, created_at, updated_at, deleted_at, non_collaborative
                 FROM public.group_categories
                 WHERE context_type = 'Course' AND context_id = $1 AND deleted_at IS NOT NULL
                 ORDER BY deleted_at DESC LIMIT 50",
            )
            .bind(course_id)
            .fetch_all(pool)
            .await?;
        for (id, name, c, u, d, non_collab) in gcs {
            if (non_collab && !can_del_tags) || (!non_collab && !can_del_gc) {
                continue;
            }
            items.push(DeletedItemRow {
                id,
                kind: "group_category".into(),
                class_name: "GroupCategory".into(),
                asset_prefix: "group_category".into(),
                display_name: name,
                details: None,
                created_at: c,
                updated_at: u,
                sort_at: d.unwrap_or(u),
            });
        }
    }

    items.sort_by(|a, b| b.sort_at.cmp(&a.sort_at));
    Ok(items)
}

/// Checks deleted items in a Group (`discussion_topics`, `collaborations`, `wiki_pages`, `attachments`).
pub async fn group_deleted_items(
    pool: &PgPool,
    group_id: i64,
) -> Result<Vec<DeletedItemRow>, sqlx::Error> {
    let mut items: Vec<DeletedItemRow> = Vec::new();

    let topics: Vec<(i64, Option<String>, Option<String>, NaiveDateTime, NaiveDateTime, Option<i64>)> =
        sqlx::query_as(
            "SELECT id, title, message, created_at, updated_at, root_topic_id
             FROM public.discussion_topics
             WHERE context_type = 'Group' AND context_id = $1 AND workflow_state = 'deleted'
             ORDER BY updated_at DESC LIMIT 50",
        )
        .bind(group_id)
        .fetch_all(pool)
        .await?;
    for (id, title, msg, c, u, root_topic_id) in topics {
        if root_topic_id.is_some() {
            continue;
        }
        items.push(DeletedItemRow {
            id,
            kind: "discussion_topic".into(),
            class_name: "DiscussionTopic".into(),
            asset_prefix: "discussion_topic".into(),
            display_name: title,
            details: msg,
            created_at: c,
            updated_at: u,
            sort_at: u,
        });
    }

    let collabs: Vec<(i64, Option<String>, Option<String>, NaiveDateTime, NaiveDateTime)> =
        sqlx::query_as(
            "SELECT id, title, description, created_at, updated_at FROM public.collaborations
             WHERE context_type = 'Group' AND context_id = $1 AND workflow_state = 'deleted'
             ORDER BY updated_at DESC LIMIT 50",
        )
        .bind(group_id)
        .fetch_all(pool)
        .await?;
    for (id, title, desc, c, u) in collabs {
        items.push(DeletedItemRow {
            id,
            kind: "collaboration".into(),
            class_name: "Collaboration".into(),
            asset_prefix: "collaboration".into(),
            display_name: title,
            details: desc,
            created_at: c,
            updated_at: u,
            sort_at: u,
        });
    }

    let pages: Vec<(i64, Option<String>, NaiveDateTime, NaiveDateTime)> = sqlx::query_as(
        "SELECT wp.id, wp.title, wp.created_at, wp.updated_at
         FROM public.wiki_pages wp
         INNER JOIN public.groups g ON g.wiki_id = wp.wiki_id
         WHERE g.id = $1 AND wp.workflow_state = 'deleted'
         ORDER BY wp.updated_at DESC LIMIT 50",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await?;
    for (id, title, c, u) in pages {
        items.push(DeletedItemRow {
            id,
            kind: "wiki_page".into(),
            class_name: "WikiPage".into(),
            asset_prefix: "wiki_page".into(),
            display_name: title,
            details: None,
            created_at: c,
            updated_at: u,
            sort_at: u,
        });
    }

    let atts: Vec<(i64, Option<String>, NaiveDateTime, NaiveDateTime, Option<NaiveDateTime>)> =
        sqlx::query_as(
            "SELECT id, display_name, created_at, updated_at, deleted_at FROM public.attachments
             WHERE context_type = 'Group' AND context_id = $1 AND file_state = 'deleted'
             ORDER BY deleted_at DESC LIMIT 50",
        )
        .bind(group_id)
        .fetch_all(pool)
        .await?;
    for (id, name, c, u, d) in atts {
        items.push(DeletedItemRow {
            id,
            kind: "attachment".into(),
            class_name: "Attachment".into(),
            asset_prefix: "attachment".into(),
            display_name: name,
            details: None,
            created_at: c,
            updated_at: u,
            sort_at: d.unwrap_or(u),
        });
    }

    items.sort_by(|a, b| b.sort_at.cmp(&a.sort_at));
    Ok(items)
}

#[derive(Clone, Debug, FromRow)]
pub struct RestorableGroupCategory {
    pub id: i64,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub name: Option<String>,
    pub role: Option<String>,
    pub deleted_at: Option<NaiveDateTime>,
    pub self_signup: Option<String>,
    pub group_limit: Option<i32>,
    pub auto_leader: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub sis_source_id: Option<String>,
    pub root_account_id: i64,
    pub sis_batch_id: Option<i64>,
    pub non_collaborative: bool,
    pub self_signup_end_at: Option<NaiveDateTime>,
}

pub async fn find_group_category_any_state(
    pool: &PgPool,
    context_type: &str,
    context_id: i64,
    id: i64,
) -> Result<Option<RestorableGroupCategory>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, context_id, context_type, name, role, deleted_at, self_signup,
                group_limit, auto_leader, created_at, updated_at, sis_source_id,
                root_account_id, sis_batch_id, non_collaborative, self_signup_end_at
         FROM public.group_categories
         WHERE context_type = $1 AND context_id = $2 AND id = $3",
    )
    .bind(context_type)
    .bind(context_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn group_category_has_groups(pool: &PgPool, cat_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.groups WHERE group_category_id = $1)")
        .bind(cat_id)
        .fetch_one(pool)
        .await
}

pub async fn restore_group_category(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<RestorableGroupCategory, sqlx::Error> {
    sqlx::query_as(
        "UPDATE public.group_categories
         SET deleted_at = NULL, updated_at = $2
         WHERE id = $1
         RETURNING id, context_id, context_type, name, role, deleted_at, self_signup,
                   group_limit, auto_leader, created_at, updated_at, sis_source_id,
                   root_account_id, sis_batch_id, non_collaborative, self_signup_end_at",
    )
    .bind(id)
    .bind(now)
    .fetch_one(pool)
    .await
}

#[derive(Clone, Debug, FromRow)]
pub struct RestorableAssignmentGroup {
    pub id: i64,
    pub name: Option<String>,
    pub context_id: i64,
    pub context_type: String,
    pub position: Option<i32>,
    pub assignment_weighting_scheme: Option<String>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub workflow_state: String,
    pub group_weight: Option<f64>,
    pub cloned_item_id: Option<i64>,
    pub context_code: Option<String>,
    pub sis_source_id: Option<String>,
    pub rules: Option<String>,
    pub migration_id: Option<String>,
    pub default_assignment_name: Option<String>,
    pub integration_data: Option<String>,
    pub root_account_id: Option<i64>,
}

pub async fn find_assignment_group_any_state(
    pool: &PgPool,
    course_id: i64,
    id: i64,
) -> Result<Option<RestorableAssignmentGroup>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, name, context_id, context_type, position, assignment_weighting_scheme,
                created_at, updated_at, workflow_state, group_weight, cloned_item_id,
                context_code, sis_source_id, rules, migration_id, default_assignment_name,
                integration_data, root_account_id
         FROM public.assignment_groups
         WHERE context_type = 'Course' AND context_id = $1 AND id = $2",
    )
    .bind(course_id)
    .bind(id)
    .fetch_optional(pool)
    .await
}

pub async fn assignment_group_has_assignments(
    pool: &PgPool,
    ag_id: i64,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.assignments WHERE assignment_group_id = $1)")
        .bind(ag_id)
        .fetch_one(pool)
        .await
}

pub async fn restore_assignment_group(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<RestorableAssignmentGroup, sqlx::Error> {
    sqlx::query_as(
        "UPDATE public.assignment_groups
         SET workflow_state = 'available', updated_at = $2
         WHERE id = $1
         RETURNING id, name, context_id, context_type, position, assignment_weighting_scheme,
                   created_at, updated_at, workflow_state, group_weight, cloned_item_id,
                   context_code, sis_source_id, rules, migration_id, default_assignment_name,
                   integration_data, root_account_id",
    )
    .bind(id)
    .bind(now)
    .fetch_one(pool)
    .await
}

/// Non-deleted group membership id for `(group_id, user_id)`.
pub async fn group_active_membership_id(
    pool: &PgPool,
    group_id: i64,
    user_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT id FROM public.group_memberships
         WHERE group_id = $1 AND user_id = $2 AND workflow_state <> 'deleted'
         ORDER BY id ASC LIMIT 1",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct GroupRosterUserFacts {
    pub viewer_is_account_user: bool,
    pub any_user_services: bool,
    pub target_has_entries: bool,
    pub target_has_student_enrollment: bool,
    pub root_self_registration: bool,
}

pub async fn group_roster_user_facts(
    pool: &PgPool,
    group_id: i64,
    viewer_id: i64,
    target_id: i64,
    root_account_id: i64,
) -> Result<GroupRosterUserFacts, sqlx::Error> {
    sqlx::query_as(
        "SELECT
            EXISTS (SELECT 1 FROM public.account_users WHERE user_id = $2 AND workflow_state = 'active') AS viewer_is_account_user,
            EXISTS (SELECT 1 FROM public.user_services WHERE user_id IN ($2, $3) AND workflow_state <> 'deleted') AS any_user_services,
            EXISTS (
                SELECT 1 FROM public.discussion_entries de
                JOIN public.discussion_topics dt ON dt.id = de.discussion_topic_id
                WHERE dt.context_type = 'Group' AND dt.context_id = $1
                  AND dt.workflow_state <> 'deleted' AND de.user_id = $3 AND de.workflow_state <> 'deleted'
            ) AS target_has_entries,
            EXISTS (
                SELECT 1 FROM public.enrollments
                WHERE user_id = $3 AND type = 'StudentEnrollment' AND workflow_state IN ('active', 'invited', 'creation_pending')
            ) AS target_has_student_enrollment,
            COALESCE((
                SELECT jit_provisioning FROM public.authentication_providers
                WHERE account_id = $4 AND auth_type = 'canvas' AND workflow_state = 'active'
                ORDER BY id LIMIT 1
            ), FALSE) AS root_self_registration",
    )
    .bind(group_id)
    .bind(viewer_id)
    .bind(target_id)
    .bind(root_account_id)
    .fetch_one(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct CourseMemberRow {
    pub id: i64,
    pub name: Option<String>,
    pub short_name: Option<String>,
}

/// `@course.users.find(user_id)`: any user with an enrollment that isn't
/// deleted (`Course#enrollments`' only condition).
pub async fn find_course_user(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<CourseMemberRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT u.id, u.name, u.short_name
         FROM public.users u
         JOIN public.enrollments e ON e.user_id = u.id
         WHERE e.course_id = $1 AND u.id = $2
           AND e.workflow_state <> 'deleted'
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

#[derive(Debug, Clone, FromRow)]
pub struct AssetUserAccessRow {
    pub id: i64,
    pub asset_code: Option<String>,
    pub asset_group_code: Option<String>,
    pub user_id: Option<i64>,
    pub context_id: Option<i64>,
    pub context_type: Option<String>,
    pub last_access: Option<NaiveDateTime>,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
    pub asset_category: Option<String>,
    pub view_score: Option<f64>,
    pub participate_score: Option<f64>,
    pub action_level: Option<String>,
    pub display_name: Option<String>,
    pub membership_type: Option<String>,
    pub root_account_id: i64,
}

/// `AssetUserAccess.for_user(user).where(context: [course] + user.group_memberships_for(course)).most_recent`.
pub async fn course_user_usage_rows(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Vec<AssetUserAccessRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, asset_code, asset_group_code, user_id, context_id, context_type,
                last_access, created_at, updated_at, asset_category, view_score,
                participate_score, action_level, display_name, membership_type, root_account_id
         FROM public.asset_user_accesses
         WHERE user_id = $2 AND (
             (context_type = 'Course' AND context_id = $1)
             OR (context_type = 'Group' AND context_id IN (
                 SELECT g.id FROM public.groups g
                 JOIN public.group_memberships gm ON gm.group_id = g.id
                 WHERE g.context_type = 'Course' AND g.context_id = $1
                   AND g.workflow_state <> 'deleted'
                   AND gm.user_id = $2 AND gm.workflow_state = 'accepted'
             ))
         )
         ORDER BY updated_at DESC",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}

pub async fn course_user_last_activity_at(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<NaiveDateTime>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT MAX(last_activity_at) FROM public.enrollments
         WHERE course_id = $1 AND user_id = $2",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

pub async fn group_name_by_id(pool: &PgPool, group_id: i64) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar("SELECT name FROM public.groups WHERE id = $1 LIMIT 1")
        .bind(group_id)
        .fetch_optional(pool)
        .await
}

/// `group.users.exists?(user_id)`: a membership that isn't deleted, of a
/// user who isn't.
pub async fn group_has_user(pool: &PgPool, group_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.group_memberships gm JOIN public.users u ON u.id = gm.user_id
         WHERE gm.group_id = $1 AND gm.user_id = $2
           AND gm.workflow_state <> 'deleted' AND u.workflow_state <> 'deleted')",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
}

/// `AssetUserAccess.for_user(user).where(context: group).most_recent`.
pub async fn group_user_usage_rows(
    pool: &PgPool,
    group_id: i64,
    user_id: i64,
) -> Result<Vec<AssetUserAccessRow>, sqlx::Error> {
    sqlx::query_as(
        "SELECT id, asset_code, asset_group_code, user_id, context_id, context_type,
                last_access, created_at, updated_at, asset_category, view_score,
                participate_score, action_level, display_name, membership_type, root_account_id
         FROM public.asset_user_accesses
         WHERE user_id = $2 AND context_type = 'Group' AND context_id = $1
         ORDER BY updated_at DESC",
    )
    .bind(group_id)
    .bind(user_id)
    .fetch_all(pool)
    .await
}
