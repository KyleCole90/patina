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

    // `Course#enrollments` excludes deleted rows, so `undelete_index`'s
    // `where(workflow_state: "deleted")` on it never lists one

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

pub async fn restore_group_category(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<RestorableGroupCategory, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: RestorableGroupCategory = {
    sqlx::query_as(
        "WITH restored_groups AS (
            UPDATE groups g SET workflow_state = 'available', deleted_at = NULL
            FROM group_categories c
            WHERE c.id = $1 AND g.group_category_id = c.id
              AND g.deleted_at BETWEEN c.deleted_at - INTERVAL '10 minutes' AND c.deleted_at
         )
         UPDATE group_categories
         SET deleted_at = NULL, updated_at = $2
         WHERE id = $1
         RETURNING id, context_id, context_type, name, role, deleted_at, self_signup,
                   group_limit, auto_leader, created_at, updated_at, sis_source_id,
                   root_account_id, sis_batch_id, non_collaborative, self_signup_end_at",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned_opt(__res.context_id)?;
    __res.root_account_id = scope.returned(__res.root_account_id)?;
    __res.sis_batch_id = scope.returned_opt(__res.sis_batch_id)?;
    scope.tx.commit().await?;
    Ok(__res)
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

pub async fn restore_assignment_group(
    pool: &PgPool,
    id: i64,
    now: NaiveDateTime,
) -> Result<RestorableAssignmentGroup, sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, id).await?;
    let mut __res: RestorableAssignmentGroup = {
    sqlx::query_as(
        "WITH restored_scores AS (
            UPDATE scores s SET workflow_state = 'active', updated_at = $2
            FROM enrollments e, public.assignment_groups ag
            WHERE s.assignment_group_id = ag.id AND ag.id = $1 AND s.workflow_state = 'deleted'
              AND s.enrollment_id = e.id AND e.course_id = ag.context_id
              AND e.type IN ('StudentEnrollment', 'StudentViewEnrollment')
              AND e.workflow_state NOT IN ('completed', 'deleted')
         )
         UPDATE assignment_groups
         SET workflow_state = 'available', updated_at = $2
         WHERE id = $1
         RETURNING id, name, context_id, context_type, position, assignment_weighting_scheme,
                   created_at, updated_at, workflow_state, group_weight, cloned_item_id,
                   context_code, sis_source_id, rules, migration_id, default_assignment_name,
                   integration_data, root_account_id",
    )
    .bind(scope.stored(id)?)
    .bind(now)
    .fetch_one(&mut *scope.tx)
    .await

    }?;
    __res.id = scope.returned(__res.id)?;
    __res.context_id = scope.returned(__res.context_id)?;
    __res.cloned_item_id = scope.returned_opt(__res.cloned_item_id)?;
    __res.root_account_id = scope.returned_opt(__res.root_account_id)?;
    scope.tx.commit().await?;
    Ok(__res)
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

/// Context.find_asset_by_asset_string followed by AssetUserAccess#asset_class_name.
/// The type whitelist is Context::ASSET_TYPES. A missing or out-of-context
/// record has no class, even if its asset string has a recognized prefix.
pub async fn usage_asset_class(pool: &PgPool, row: &AssetUserAccessRow) -> Result<Option<&'static str>, sqlx::Error> {
    let Some(code) = row.asset_code.as_deref().and_then(|s| s.trim_end_matches(':').rsplit(':').next()) else {
        return Ok(None);
    };
    let Some((prefix, id)) = code.rsplit_once('_') else { return Ok(None) };
    let Ok(id) = id.parse::<i64>() else { return Ok(None) };
    let (table, class, scoped) = match prefix {
        "announcement" | "discussion_topic" => ("discussion_topics", "discussion_topic", true),
        "assessment_question" => ("assessment_questions", "assessment_question", true),
        "assessment_question_bank" => ("assessment_question_banks", "assessment_question_bank", true),
        "assignment" => ("assignments", "assignment", true),
        "assignment_group" => ("assignment_groups", "assignment_group", true),
        "attachment" => ("attachments", "attachment", true),
        "calendar_event" => ("calendar_events", "calendar_event", true),
        "collaboration" => ("collaborations", "collaboration", true),
        "content_tag" => ("content_tags", "content_tag", true),
        "context_external_tool" => ("context_external_tools", "context_external_tool", true),
        "context_module" => ("context_modules", "context_module", true),
        "discussion_entry" => ("discussion_entries", "discussion_entry", false),
        "enrollment" => ("enrollments", "enrollment", false),
        "eportfolio" => ("eportfolios", "eportfolio", false),
        "folder" => ("folders", "folder", true),
        "learning_outcome" => ("learning_outcomes", "learning_outcome", true),
        "learning_outcome_group" => ("learning_outcome_groups", "learning_outcome_group", true),
        "media_object" => ("media_objects", "media_object", true),
        "progress" => ("progresses", "progress", true),
        "quiz" => ("quizzes", "quizzes/quiz", true),
        "quiz_group" => ("quiz_groups", "quizzes/quiz_group", false),
        "quiz_question" => ("quiz_questions", "quizzes/quiz_question", false),
        "quiz_submission" => ("quiz_submissions", "quizzes/quiz_submission", false),
        "rubric" => ("rubrics", "rubric", true),
        "rubric_association" => ("rubric_associations", "rubric_association", true),
        "submission" => ("submissions", "submission", false),
        "web_conference" => ("web_conferences", "web_conference", true),
        "wiki" => ("wikis", "wiki", false),
        "wiki_page" => ("wiki_pages", "wiki_page", true),
        _ => return Ok(None),
    };
    if table == "enrollments" {
        let ty: Option<String> = sqlx::query_scalar("SELECT type FROM public.enrollments WHERE id = $1 AND course_id = $2")
            .bind(id).bind(row.context_id).fetch_optional(pool).await?;
        return Ok(match ty.as_deref() {
            Some("StudentEnrollment") => Some("student_enrollment"),
            Some("TeacherEnrollment") => Some("teacher_enrollment"),
            Some("TaEnrollment") => Some("ta_enrollment"),
            Some("ObserverEnrollment") => Some("observer_enrollment"),
            Some("DesignerEnrollment") => Some("designer_enrollment"),
            Some("StudentViewEnrollment") => Some("student_view_enrollment"),
            Some(_) => Some(class),
            None => None,
        });
    }
    if table == "discussion_topics" {
        let ty: Option<Option<String>> = sqlx::query_scalar(
            "SELECT type FROM public.discussion_topics WHERE id = $1 AND context_id = $2 AND context_type = $3",
        )
        .bind(id).bind(row.context_id).bind(&row.context_type).fetch_optional(pool).await?;
        return Ok(match ty {
            Some(Some(t)) if t == "Announcement" => Some("announcement"),
            Some(_) if prefix != "announcement" => Some(class),
            _ => None,
        });
    }
    let filter = if scoped { " AND context_id = $2 AND context_type = $3" } else { "" };
    let sql = format!("SELECT EXISTS(SELECT 1 FROM public.{table} WHERE id = $1{filter})");
    let mut q = sqlx::query_scalar::<_, bool>(&sql).bind(id);
    if scoped {
        q = q.bind(row.context_id).bind(&row.context_type);
    }
    Ok(q.fetch_one(pool).await?.then_some(class))
}

/// Active Record models for the undelete and Horizon validation responses.
/// Only names from this enum enter dynamic SQL.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RecordKind {
    LearningOutcome,
    Group, Assignment, WikiPage, DiscussionTopic, Module, Rubric, RubricAssociation, Collaboration, Enrollment, Quiz, Attachment,
}

impl RecordKind {
    fn table(self) -> &'static str {
        match self {
            Self::LearningOutcome => "learning_outcomes",
            Self::Group => "groups",
            Self::Assignment => "assignments",
            Self::WikiPage => "wiki_pages",
            Self::DiscussionTopic => "discussion_topics",
            Self::Module => "context_modules",
            Self::Rubric => "rubrics",
            Self::RubricAssociation => "rubric_associations",
            Self::Collaboration => "collaborations",
            Self::Enrollment => "enrollments",
            Self::Quiz => "quizzes",
            Self::Attachment => "attachments",
        }
    }
}

/// The ordinary Active Record JSON (with the class's serialized columns
/// decoded by the handler). Read first, including any association needed
/// by a restore callback, before saving anything.
pub async fn model_records(
    pool: &PgPool, kind: RecordKind, context: &str, cid: i64, ids: &[i64],
) -> Result<Vec<(i64, String)>, sqlx::Error> {
    let sql = match kind {
        RecordKind::Group => "SELECT g.id, (to_jsonb(g) - 'uuid' || jsonb_build_object('group_category', gc.name))::text
            FROM public.groups g LEFT JOIN public.group_categories gc ON gc.id = g.group_category_id
            WHERE g.id = ANY($1) AND g.context_id = $2 AND g.context_type = $3".to_owned(),
        RecordKind::Enrollment => "SELECT id, row_to_json(e)::text FROM public.enrollments e
            WHERE id = ANY($1) AND course_id = $2 AND $3 = 'Course' AND workflow_state <> 'deleted'".to_owned(),
        _ => format!("SELECT id, row_to_json(t)::text FROM public.{} t
            WHERE id = ANY($1) AND context_id = $2 AND context_type = $3", kind.table()),
    };
    sqlx::query_as(&sql).bind(ids).bind(cid).bind(context).fetch_all(pool).await
}

pub async fn restore_state(
    conn: &mut sqlx::PgConnection,
    kind: RecordKind,
    context: &str,
    cid: i64,
    id: i64,
    state: &str,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if kind == RecordKind::Enrollment {
        return crate::enrollments_store::update_enrollment_workflow_state(conn, id, state, Some(None), now).await;
    }
    let extra = match kind {
        RecordKind::Group => ", deleted_at = NULL",
        RecordKind::WikiPage => ", revised_at = $4",
        _ => "",
    };
    let column = if kind == RecordKind::Attachment { "file_state" } else { "workflow_state" };
    let sql = format!("UPDATE {} SET {column} = $3, updated_at = $4{extra}
                       WHERE id = $1 AND context_type = $5 AND context_id = $2 AND {column} IS DISTINCT FROM $3", kind.table());
    sqlx::query(&sql).bind(id).bind(cid).bind(state).bind(now).bind(context).execute(&mut *conn).await?;
    Ok(())
}

/// Assignment#each_submission_type, in callback order. A linked wiki
/// page is submittable only in a course using conditional release.
pub async fn submittables(pool: &PgPool, id: i64, include_pages: bool) -> Result<Vec<(RecordKind, i64)>, sqlx::Error> {
    let mut items = Vec::new();
    for kind in [RecordKind::DiscussionTopic, RecordKind::Quiz, RecordKind::WikiPage] {
        if !include_pages && kind == RecordKind::WikiPage { continue; }
        let sql = format!("SELECT id FROM public.{} WHERE assignment_id = $1 ORDER BY id LIMIT 1", kind.table());
        if let Some(child) = sqlx::query_scalar(&sql).bind(id).fetch_optional(pool).await? {
            items.push((kind, child));
        }
    }
    Ok(items)
}

pub async fn child_topics(pool: &PgPool, id: i64) -> Result<Vec<(String, i64, i64)>, sqlx::Error> {
    sqlx::query_as("SELECT context_type, context_id, id FROM public.discussion_topics WHERE root_topic_id = $1 ORDER BY id")
        .bind(id).fetch_all(pool).await
}

pub async fn deleted_course_topic(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.discussion_topics
        WHERE id = $1 AND context_type = 'Course' AND workflow_state = 'deleted')")
        .bind(id).fetch_one(pool).await
}

pub async fn student_topic_entries(pool: &PgPool, id: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM public.discussion_topics root
        JOIN public.discussion_topics t ON (CASE WHEN root.group_category_id IS NULL
          THEN t.id = root.id ELSE t.root_topic_id = root.id END)
        JOIN public.discussion_entries e ON e.discussion_topic_id = t.id AND e.workflow_state = 'active'
        JOIN public.enrollments en ON en.user_id = e.user_id AND en.type = 'StudentEnrollment'
          AND en.course_id = root.context_id AND root.context_type = 'Course'
        WHERE root.id = $1)").bind(id).fetch_one(pool).await
}

pub async fn restore_topic_sections(conn: &mut sqlx::PgConnection, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE discussion_topic_section_visibilities SET workflow_state = 'active', updated_at = $2
        WHERE id IN (SELECT DISTINCT ON(course_section_id) id FROM discussion_topic_section_visibilities
        WHERE discussion_topic_id = $1 ORDER BY course_section_id, id) AND workflow_state <> 'active'")
        .bind(id).bind(now).execute(conn).await?;
    Ok(())
}

/// Only tags deleted alongside this module are revived. ContentTag
/// mirrors the asset's visibility and (except for files and tools) title.
pub async fn restore_module_tags(conn: &mut sqlx::PgConnection, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("WITH candidates AS (
        SELECT t.id, COALESCE(a.title, w.title, d.title, q.title, t.title) AS title,
               COALESCE(a.workflow_state, w.workflow_state, d.workflow_state, q.workflow_state,
                 CASE WHEN f.file_state = 'deleted' THEN 'deleted' WHEN f.id IS NOT NULL AND NOT f.locked THEN 'active' END,
                 'unpublished') AS state
        FROM context_modules m JOIN content_tags t ON t.context_module_id = m.id
        LEFT JOIN assignments a ON t.content_type = 'Assignment' AND a.id = t.content_id
        LEFT JOIN wiki_pages w ON t.content_type = 'WikiPage' AND w.id = t.content_id
        LEFT JOIN discussion_topics d ON t.content_type = 'DiscussionTopic' AND d.id = t.content_id
        LEFT JOIN quizzes q ON t.content_type IN ('Quiz','Quizzes::Quiz') AND q.id = t.content_id
        LEFT JOIN attachments f ON t.content_type = 'Attachment' AND f.id = t.content_id
        WHERE m.id = $1 AND m.workflow_state = 'deleted' AND t.workflow_state = 'deleted'
          AND t.updated_at BETWEEN m.deleted_at - INTERVAL '5 seconds' AND m.deleted_at + INTERVAL '5 seconds')
        UPDATE content_tags t SET title = c.title, updated_at = $2,
          workflow_state = CASE WHEN c.state IN ('active','available','published') THEN 'active' ELSE 'unpublished' END
        FROM candidates c WHERE t.id = c.id AND c.state <> 'deleted'")
        .bind(id).bind(now).execute(conn).await?;
    Ok(())
}

pub async fn restore_attachment_folders(conn: &mut sqlx::PgConnection, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("WITH RECURSIVE ancestors(id, parent_folder_id) AS (
        SELECT id, parent_folder_id FROM folders WHERE id = $1 AND workflow_state = 'deleted'
        UNION SELECT f.id, f.parent_folder_id FROM folders f JOIN ancestors a ON f.id = a.parent_folder_id
              WHERE f.workflow_state = 'deleted')
        UPDATE folders SET workflow_state = 'visible', updated_at = $2 WHERE id IN (SELECT id FROM ancestors)")
        .bind(id).bind(now).execute(conn).await?;
    Ok(())
}

pub async fn restore_rubric_associations(conn: &mut sqlx::PgConnection, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE rubric_associations SET workflow_state = 'active', updated_at = $2
                WHERE rubric_id = $1 AND workflow_state = 'deleted'")
        .bind(id).bind(now).execute(conn).await?;
    Ok(())
}

pub async fn restore_assignment_links(conn: &mut sqlx::PgConnection, id: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE lti_resource_links SET workflow_state = 'active', updated_at = $2
                 WHERE context_type = 'Assignment' AND context_id = $1 AND workflow_state = 'deleted'")
        .bind(id).bind(now).execute(&mut *conn).await?;
    sqlx::query("UPDATE comment_bank_items SET workflow_state = 'active'
                 WHERE assignment_id = $1 AND workflow_state = 'deleted'")
        .bind(id).execute(&mut *conn).await?;
    sqlx::query("UPDATE content_tags SET workflow_state = 'active', updated_at = $2
                 WHERE context_type = 'Assignment' AND context_id = $1 AND content_type = 'ContextExternalTool'")
        .bind(id).bind(now).execute(&mut *conn).await?;
    Ok(())
}

/// AssignmentGroup#restore leaves earlier deletions alone.
pub async fn assignments_to_restore(pool: &PgPool, group: i64) -> Result<Vec<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT a.id FROM public.assignments a JOIN public.assignment_groups ag ON ag.id = a.assignment_group_id
                        WHERE ag.id = $1 AND a.updated_at >= ag.updated_at ORDER BY a.position, a.id")
        .bind(group).fetch_all(pool).await
}

#[derive(FromRow)]
pub struct ProfileMessage {
    pub id: i64,
    pub discussion_topic_id: i64,
    pub title: Option<String>,
    pub parent_id: Option<i64>,
    pub message: Option<String>,
    pub created_at: NaiveDateTime,
    pub read_state: String,
    pub editor_id: Option<i64>,
    pub editor_name: Option<String>,
    pub attachment_id: Option<i64>,
    pub uuid: Option<String>,
    pub display_name: Option<String>,
}

/// ContextController#roster_user filters locked topics and unreadable
/// entries before taking ten. Page through candidates in newest_first order.
pub async fn profile_messages(
    pool: &PgPool, context_type: &str, context_id: i64, author: i64, viewer: i64, offset: i64,
) -> Result<Vec<ProfileMessage>, sqlx::Error> {
    sqlx::query_as("SELECT e.id, e.discussion_topic_id, t.title, e.parent_id, e.message, e.created_at,
        COALESCE(p.workflow_state, 'unread') AS read_state, e.editor_id, u.short_name AS editor_name,
        a.id AS attachment_id, a.uuid, a.display_name
        FROM public.discussion_entries e
        JOIN public.discussion_topics t ON t.id = e.discussion_topic_id
        LEFT JOIN public.discussion_entry_participants p ON p.discussion_entry_id = e.id AND p.user_id = $3
        LEFT JOIN public.users u ON u.id = e.editor_id
        LEFT JOIN public.attachments a ON a.id = e.attachment_id
        WHERE t.context_type = $5 AND t.context_id = $1 AND t.workflow_state <> 'deleted'
          AND (t.anonymous_state IS NULL OR t.anonymous_state = 'partial_anonymity')
          AND e.workflow_state = 'active' AND e.user_id = $2 AND NOT e.is_anonymous_author
        ORDER BY e.created_at DESC, e.id DESC LIMIT 25 OFFSET $4")
        .bind(context_id).bind(author).bind(viewer).bind(offset).bind(context_type).fetch_all(pool).await
}
