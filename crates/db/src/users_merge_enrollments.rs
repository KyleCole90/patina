//! `UserMerge#into`'s enrollment steps (`populate_past_lti_ids`,
//! `move_enrollments`) for a source user whose enrollments are plain
//! (no observer links) and may conflict with the target in several course
//! sections. [`plan`] reads before any write. [`write_move`] runs inside the merge's
//! transaction, issuing Rails' own queries where it reads rows without
//! ORDER BY, so both see the same heap order.

use chrono::NaiveDateTime;
use sqlx::{FromRow, PgConnection, PgPool};

/// The enrollment `state` a conflict's surviving target row gets back from
/// `EnrollmentState.force_recalculation` (the caller computes it).
#[derive(Clone, Debug)]
pub struct Recalc {
    pub enrollment_id: i64,
    pub root_account_id: i64,
    pub state: String,
    pub started_at: Option<NaiveDateTime>,
    pub valid_until: Option<NaiveDateTime>,
    pub restricted: bool,
}

/// One duplicate enrollment pair (`handle_conflicts(:user_id)`).
#[derive(Clone, Debug)]
pub struct Conflict {
    pub kind: String,
    pub role_id: i64,
    pub section_id: i64,
    /// `enrollment_keeper(scope)`.
    pub keeper: ConflictRow,
    /// The pair's other row.
    pub other: ConflictRow,
    /// When the keeper is the source's: the target row's recalculated state.
    pub recalc: Option<Recalc>,
}

#[derive(Clone, Debug, FromRow)]
pub struct ConflictRow {
    pub id: i64,
    pub user_id: i64,
    pub workflow_state: String,
    pub course_id: i64,
    pub root_account_id: i64,
}

#[derive(Clone, Debug)]
pub struct Plan {
    /// `populate_past_lti_ids`: the courses of the source's enrollments, in
    /// `distinct_on(:course_id)` order, that neither user has a past id for.
    pub past_lti_courses: Vec<i64>,
    pub from_uuid: Option<String>,
    pub from_lti_id: Option<String>,
    pub from_lti_context_id: Option<String>,
    pub conflicts: Vec<Conflict>,
}

/// Why the source's enrollments can't merge here, if they can't: observer
/// links or enrollment callbacks in other controllers.
pub async fn blocker(pool: &PgPool, from: i64, target: i64) -> Result<Option<&'static str>, sqlx::Error> {
    let observers: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments WHERE associated_user_id IN ($1, $2)
                          OR (user_id = $1 AND (associated_user_id IS NOT NULL OR type = 'ObserverEnrollment')))",
    )
    .bind(from)
    .bind(target)
    .fetch_one(pool)
    .await?;
    if observers {
        return Ok(Some("user merge observer enrollments"));
    }
    // `Enrollment#destroy` beyond its rows, scores and state
    let side: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM public.enrollments e WHERE e.user_id = $1 AND EXISTS (
                          SELECT 1 FROM public.assignments a WHERE a.context_type = 'Course' AND a.context_id = e.course_id AND a.workflow_state <> 'deleted'
                          UNION ALL SELECT 1 FROM public.web_conferences w WHERE w.context_type = 'Course' AND w.context_id = e.course_id
                          UNION ALL SELECT 1 FROM public.appointment_group_contexts g WHERE g.context_type = 'Course' AND g.context_id = e.course_id
                          UNION ALL SELECT 1 FROM public.allocation_rules r WHERE r.course_id = e.course_id AND r.workflow_state <> 'deleted'))",
    )
    .bind(from)
    .fetch_one(pool)
    .await?;
    if side {
        return Ok(Some("user merge enrollment course side effects"));
    }
    Ok(None)
}

/// `conflict_scope(:user_id).where(user_id: users)`: the duplicate groups.
async fn conflict_groups(pool: &PgPool, from: i64, target: i64) -> Result<Vec<(String, i64, i64, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT type, role_id, course_section_id, COUNT(*) FROM public.enrollments WHERE user_id IN ($1, $2)
         GROUP BY type, role_id, course_section_id, associated_user_id HAVING COUNT(*) > 1",
    )
    .bind(from)
    .bind(target)
    .fetch_all(pool)
    .await
}

/// `enrollment_conflicts(e, :user_id, users)` as a relation: no ORDER BY.
const SCOPE: &str = "SELECT id, user_id, workflow_state, course_id, root_account_id FROM public.enrollments
     WHERE type = $1 AND role_id = $2 AND course_section_id = $3 AND user_id IN ($4, $5) AND associated_user_id IS NULL";

/// `enrollment_keeper(scope)`: Rails' ORDER BY, ties left to Postgres.
const KEEPER: &str = " ORDER BY CASE WHEN workflow_state='active' THEN 1
                          WHEN workflow_state='invited' THEN 2
                          WHEN workflow_state='creation_pending' THEN 3
                          WHEN workflow_state='completed' THEN 4
                          WHEN workflow_state='rejected' THEN 5
                          WHEN workflow_state='inactive' THEN 6
                          WHEN workflow_state='deleted' THEN 7
                          ELSE 8
                          END, updated_at DESC LIMIT 1";

/// The caller recalculates each target enrollment the source promotes.
pub async fn plan(
    pool: &PgPool,
    from: &crate::users_rows::MergeUserRow,
    target: i64,
) -> Result<Result<Plan, &'static str>, sqlx::Error> {
    if let Some(why) = blocker(pool, from.id, target).await? {
        return Ok(Err(why));
    }
    if from.uuid.is_none() || from.lti_id.is_none() {
        return Ok(Err("user merge source without LTI ids"));
    }
    // `Enrollment.where(user_id: from).distinct_on("course_id")`
    let past_lti_courses: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT ON (course_id) course_id FROM public.enrollments WHERE user_id = $1 ORDER BY course_id",
    )
    .bind(from.id)
    .fetch_all(pool)
    .await?;
    let groups = conflict_groups(pool, from.id, target).await?;
    let mut conflicts = Vec::with_capacity(groups.len());
    for (kind, role_id, section_id, _) in &groups {
        let rows: Vec<ConflictRow> = sqlx::query_as(SCOPE)
            .bind(kind)
            .bind(role_id)
            .bind(section_id)
            .bind(from.id)
            .bind(target)
            .fetch_all(pool)
            .await?;
        if rows.len() != 2 || rows[0].user_id == rows[1].user_id {
            return Ok(Err("user merge enrollment conflict shape"));
        }
        let keeper: ConflictRow = sqlx::query_as(&format!("{SCOPE}{KEEPER}"))
            .bind(kind)
            .bind(role_id)
            .bind(section_id)
            .bind(from.id)
            .bind(target)
            .fetch_one(pool)
            .await?;
        let other = rows.iter().find(|r| r.id != keeper.id).cloned().expect("two rows");
        conflicts.push(Conflict { kind: kind.clone(), role_id: *role_id, section_id: *section_id, keeper, other, recalc: None });
    }
    Ok(Ok(Plan {
        past_lti_courses,
        from_uuid: from.uuid.clone(),
        from_lti_id: from.lti_id.clone(),
        from_lti_context_id: from.lti_context_id.clone(),
        conflicts,
    }))
}

/// `populate_past_lti_ids`: `UserPastLtiId.bulk_insert_objects`.
pub async fn write_past_lti_ids(conn: &mut PgConnection, plan: &Plan, target: i64) -> Result<(), sqlx::Error> {
    for course in &plan.past_lti_courses {
        sqlx::query(
            "INSERT INTO public.user_past_lti_ids (user_id, context_id, context_type, user_uuid, user_lti_id, user_lti_context_id)
             SELECT $1, $2, 'Course', $3, $4, $5
             WHERE NOT EXISTS (SELECT 1 FROM public.user_past_lti_ids
                                WHERE user_id = $1 AND context_type = 'Course' AND context_id = $2)",
        )
        .bind(target)
        .bind(course)
        .bind(&plan.from_uuid)
        .bind(&plan.from_lti_id)
        .bind(&plan.from_lti_context_id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// `build_more_data(objects)`: one record each, all with the first object's
/// user as `previous_user_id` (`user ||= o.user_id`).
async fn records(conn: &mut PgConnection, md: i64, rows: &[(i64, i64, String)]) -> Result<(), sqlx::Error> {
    let Some(first_user) = rows.first().map(|r| r.1) else {
        return Ok(());
    };
    for (id, _, ws) in rows {
        sqlx::query(
            "INSERT INTO public.user_merge_data_records (user_merge_data_id, context_id, previous_user_id, context_type, previous_workflow_state)
             VALUES ($1, $2, $3, 'Enrollment', $4)",
        )
        .bind(md)
        .bind(id)
        .bind(first_user)
        .bind(ws)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// `Enrollment#destroy`: deleted, its state and scores with it.
async fn destroy_enrollment(conn: &mut PgConnection, e: &ConflictRow, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    use crate::enrollments_store as es;
    // Enrollment#audit_groups_for_deleted_enrollments drops the
    // student's memberships when their last section goes away.
    if !matches!(e.workflow_state.as_str(), "deleted" | "rejected") {
        let groups: Vec<i64> = sqlx::query_scalar(
            "UPDATE public.group_memberships m SET workflow_state = 'deleted', updated_at = $4
             FROM public.groups g WHERE m.group_id = g.id AND m.user_id = $1 AND m.workflow_state = 'accepted'
               AND g.context_type = 'Course' AND g.context_id = $2 AND g.workflow_state <> 'deleted'
               AND NOT EXISTS (SELECT 1 FROM public.enrollments WHERE course_id = $2 AND user_id = $1
                               AND type = 'StudentEnrollment' AND id <> $3 AND workflow_state NOT IN ('deleted','rejected'))
             RETURNING m.group_id",
        ).bind(e.user_id).bind(e.course_id).bind(e.id).bind(now).fetch_all(&mut *conn).await?;
        crate::groups_collab_store::touch_groups(conn, &groups, now).await?;
    }
    es::update_enrollment_workflow_state(&mut *conn, e.id, "deleted", None, now).await?;
    es::upsert_enrollment_state(&mut *conn, e.id, e.root_account_id, "deleted", None, None, false, now).await?;
    es::delete_student_allocation_rules(&mut *conn, e.user_id, e.course_id).await?;
    es::soft_delete_enrollment_scores(&mut *conn, e.id, now).await?;
    es::touch_user(&mut *conn, e.user_id, now).await?;
    Ok(())
}

/// `move_enrollments` (the `:user_id` pass; the `:associated_user_id` pass
/// has nothing to do for these users).
pub async fn write_move(conn: &mut PgConnection, md: i64, plan: &Plan, from: i64, target: i64, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    for c in &plan.conflicts {
        let scope: Vec<(i64, i64, String)> = sqlx::query_as(
            "SELECT id, user_id, workflow_state FROM public.enrollments
             WHERE type = $1 AND role_id = $2 AND course_section_id = $3 AND user_id IN ($4, $5) AND associated_user_id IS NULL",
        )
        .bind(&c.kind)
        .bind(c.role_id)
        .bind(c.section_id)
        .bind(from)
        .bind(target)
        .fetch_all(&mut *conn)
        .await?;
        if c.keeper.user_id == from {
            // the target's row takes the keeper's state, which is recalculated,
            // and the source's keeper goes
            records(&mut *conn, md, &scope).await?;
            sqlx::query("UPDATE public.enrollments SET workflow_state = $2 WHERE id = $1")
                .bind(c.other.id)
                .bind(&c.keeper.workflow_state)
                .execute(&mut *conn)
                .await?;
            sqlx::query(
                "UPDATE public.enrollment_states SET lock_version = COALESCE(lock_version, 0) + 1, state_is_current = false WHERE enrollment_id = $1",
            )
            .bind(c.other.id)
            .execute(&mut *conn)
            .await?;
            if let Some(r) = &c.recalc {
                crate::enrollments_store::upsert_enrollment_state(
                    &mut *conn, r.enrollment_id, r.root_account_id, &r.state, r.started_at, r.valid_until, r.restricted, now,
                )
                .await?;
            }
            destroy_enrollment(&mut *conn, &c.keeper, now).await?;
        } else if c.other.workflow_state != "deleted" {
            // `scope.active.where.not(id: keeper).where(user_id: from).destroy_all`
            records(&mut *conn, md, &[(c.other.id, c.other.user_id, c.other.workflow_state.clone())]).await?;
            destroy_enrollment(&mut *conn, &c.other, now).await?;
        }
    }
    // `Enrollment.active.where(user_id: from)`
    let to_move: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT id, user_id, workflow_state FROM public.enrollments WHERE (enrollments.workflow_state<>'deleted') AND user_id = $1",
    )
    .bind(from)
    .fetch_all(&mut *conn)
    .await?;
    records(&mut *conn, md, &to_move).await?;
    let ids: Vec<i64> = to_move.iter().map(|r| r.0).collect();
    sqlx::query("UPDATE public.enrollments SET user_id = $2, updated_at = $3 WHERE id = ANY($1)")
        .bind(&ids)
        .bind(target)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// SplitUsers also moves enrollments created since the merge through a
/// restored SIS login. Check the related callbacks before splitting anyone.
pub async fn split_needs_callbacks(pool: &PgPool, md: i64, source: i64, restored: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "WITH records AS (SELECT * FROM public.user_merge_data_records WHERE user_merge_data_id = $1),
              affected AS (
                SELECT e.id, e.course_id, e.workflow_state, r.previous_workflow_state
                FROM public.enrollments e LEFT JOIN records r ON r.context_type = 'Enrollment' AND r.context_id = e.id
                WHERE r.id IS NOT NULL OR (e.user_id <> $3 AND e.sis_pseudonym_id IN
                   (SELECT context_id FROM records WHERE context_type = 'Pseudonym')))
         SELECT EXISTS (
           SELECT 1 FROM affected a JOIN public.scores s ON a.id = s.enrollment_id
                     WHERE a.previous_workflow_state <> a.workflow_state
           UNION ALL SELECT 1 FROM public.submissions s JOIN affected a USING (course_id) WHERE s.user_id = $2
           UNION ALL SELECT 1 FROM public.quiz_submissions qs JOIN public.quizzes q ON q.id = qs.quiz_id
                      JOIN affected a ON a.course_id = q.context_id WHERE qs.user_id = $2
           UNION ALL SELECT 1 FROM records r JOIN public.account_users au ON au.id = r.context_id
                      WHERE r.context_type = 'AccountUser' AND r.previous_workflow_state <> au.workflow_state)",
    ).bind(md).bind(source).bind(restored).fetch_one(pool).await
}

/// The enrollment rows that SplitUsers#restore_workflow_states_from_records
/// saves after moving the logins, including the target of a merge conflict.
pub async fn changed_states(pool: &PgPool, md: i64) -> Result<Vec<(i64, i64, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.course_id, e.id, r.previous_workflow_state
         FROM public.user_merge_data_records r JOIN public.enrollments e ON r.context_id = e.id
         WHERE r.user_merge_data_id = $1 AND r.context_type = 'Enrollment'
           AND r.previous_workflow_state <> e.workflow_state ORDER BY r.id",
    ).bind(md).fetch_all(pool).await
}

/// SplitUsers#move_records_to_old_user, after the submission and workflow
/// callback checks. Restore old enrollments first so they win conflicts
/// with rows created through one of the moved logins after the merge.
pub async fn split(
    conn: &mut PgConnection, md: i64, source: i64, restored: i64, logins: &[i64], now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let old: Vec<i64> = sqlx::query_scalar(
        "SELECT context_id FROM public.user_merge_data_records
         WHERE user_merge_data_id = $1 AND context_type = 'Enrollment' AND previous_user_id = $2",
    ).bind(md).bind(restored).fetch_all(&mut *conn).await?;
    for existing in [true, false] {
        let courses: Vec<i64> = sqlx::query_scalar(
            "UPDATE public.enrollments e SET user_id = $1, updated_at = $2
             WHERE user_id <> $1 AND CASE WHEN $3 THEN e.id = ANY($4)
             ELSE e.id <> ALL($4) AND e.sis_pseudonym_id = ANY($5) END
             AND NOT EXISTS (SELECT 1 FROM public.enrollments t WHERE t.user_id = $1
                 AND t.course_section_id = e.course_section_id AND t.type = e.type AND t.role_id = e.role_id)
             RETURNING course_id",
        ).bind(restored).bind(now).bind(existing).bind(&old).bind(logins).fetch_all(&mut *conn).await?;
        if !courses.is_empty() {
            transfer_enrollment_data(conn, source, restored, &courses).await?;
        }
        if existing {
            sqlx::query(
                "UPDATE public.enrollments e SET associated_user_id = $3, updated_at = $4
                 FROM public.user_merge_data_records r WHERE r.user_merge_data_id = $1 AND r.context_type = 'Enrollment'
                 AND r.context_id = e.id AND r.previous_user_id NOT IN ($2,$3)
                 AND e.type = 'ObserverEnrollment' AND e.associated_user_id = $2
                 AND NOT EXISTS (SELECT 1 FROM public.enrollments t WHERE t.user_id = e.user_id
                    AND t.course_section_id = e.course_section_id AND t.type = e.type AND t.role_id = e.role_id
                    AND t.associated_user_id = $3)",
            ).bind(md).bind(source).bind(restored).bind(now).execute(&mut *conn).await?;
        }
    }
    sqlx::query(
        "UPDATE public.account_users SET user_id = $2 WHERE user_id <> $2 AND id IN (
            SELECT context_id FROM public.user_merge_data_records WHERE user_merge_data_id = $1
            AND context_type = 'AccountUser' AND previous_user_id = $2)",
    ).bind(md).bind(restored).execute(&mut *conn).await?;
    Ok(())
}

/// The scopes in SplitUsers::ENROLLMENT_DATA_UPDATES without submissions
/// (the preflight above excludes those and their rubric assessments).
async fn transfer_enrollment_data(
    conn: &mut PgConnection, source: i64, restored: i64, courses: &[i64],
) -> Result<(), sqlx::Error> {
    const COURSE: &str = "context_type = 'Course' AND context_id = ANY($3)";
    const COURSE_OR_GROUP: &str = "(context_type = 'Course' AND context_id = ANY($3)) OR
        (context_type = 'Group' AND context_id IN (SELECT id FROM public.groups WHERE context_type = 'Course' AND context_id = ANY($3)))";
    let entries = format!("discussion_topic_id IN (SELECT id FROM public.discussion_topics WHERE {COURSE_OR_GROUP})");
    for (table, column, scope) in [
        ("asset_user_accesses", "user_id", COURSE_OR_GROUP),
        ("calendar_events", "user_id", COURSE_OR_GROUP),
        ("collaborations", "user_id", COURSE_OR_GROUP),
        ("discussion_entries", "user_id", entries.as_str()),
        ("discussion_entries", "editor_id", entries.as_str()),
        ("discussion_topics", "user_id", COURSE_OR_GROUP),
        ("discussion_topics", "editor_id", COURSE_OR_GROUP),
        ("page_views", "user_id", COURSE),
        ("submission_comments", "author_id", "context_id = ANY($3)"),
        ("web_conference_participants", "user_id", "web_conference_id IN (
             SELECT id FROM public.web_conferences WHERE context_type = 'Course' AND context_id = ANY($3))"),
        ("web_conferences", "user_id", COURSE),
        ("wiki_pages", "user_id", "wiki_id IN (SELECT wiki_id FROM public.courses WHERE id = ANY($3))"),
    ] {
        sqlx::query(&format!("UPDATE public.{table} SET {column} = $2 WHERE {column} = $1 AND ({scope})"))
            .bind(source).bind(restored).bind(courses).execute(&mut *conn).await?;
    }
    sqlx::query(
        "UPDATE public.context_module_progressions SET user_id = $2, lock_version = COALESCE(lock_version,0)+1
         WHERE user_id = $1 AND context_module_id IN (SELECT id FROM public.context_modules WHERE context_id = ANY($3))
           AND context_module_id NOT IN (SELECT context_module_id FROM public.context_module_progressions WHERE user_id = $2)",
    ).bind(source).bind(restored).bind(courses).execute(&mut *conn).await?;
    Ok(())
}
