//! DifferentiationTag::Jobs::Workers::TagOverrideConverterWorker.perform.
use crate::job_handlers::Call;
use canvas_jobs::ruby::RubyValue as R;
use canvas_jobs::worker::{Env, JobError};
use chrono::{NaiveDate, NaiveDateTime};
use sqlx::{PgConnection, PgPool};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
struct LearningObjectRef {
    set_id: Option<i64>,
    assignment_id: Option<i64>,
    quiz_id: Option<i64>,
    discussion_topic_id: Option<i64>,
    wiki_page_id: Option<i64>,
    context_module_id: Option<i64>,
}

#[derive(Debug, Clone)]
struct TagOverrideRow {
    id: i64,
    set_id: i64,
    assignment_id: Option<i64>,
    assignment_version: Option<i32>,
    quiz_id: Option<i64>,
    wiki_page_id: Option<i64>,
    discussion_topic_id: Option<i64>,
    attachment_id: Option<i64>,
    context_module_id: Option<i64>,
    due_at: Option<NaiveDateTime>,
    all_day: Option<bool>,
    all_day_date: Option<NaiveDate>,
    unlock_at: Option<NaiveDateTime>,
    lock_at: Option<NaiveDateTime>,
    unassign_item: Option<bool>,
    parent_override_id: Option<i64>,
    root_account_id: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConcreteKind {
    Assignment(i64),
    Quiz(i64),
    DiscussionTopic(i64),
    WikiPage(i64),
    ContextModule(i64),
}

impl ConcreteKind {
    fn col(self) -> (&'static str, i64) {
        match self {
            Self::Assignment(id) => ("assignment_id", id),
            Self::Quiz(id) => ("quiz_id", id),
            Self::DiscussionTopic(id) => ("discussion_topic_id", id),
            Self::WikiPage(id) => ("wiki_page_id", id),
            Self::ContextModule(id) => ("context_module_id", id),
        }
    }
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let Some(R::ActiveRecord { class, id: course_id }) = call.args.first() else {
        return Err(JobError::new("Expected Course argument"));
    };
    if class != "Course" {
        return Err(JobError::new("Expected Course argument"));
    }
    let pool = env.pool;
    let now = env.now();

    let progress_id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM public.progresses
         WHERE context_type = 'Course' AND context_id = $1
           AND tag = 'convert_tag_overrides_to_adhoc_overrides'
           AND workflow_state IN ('queued', 'running')
         ORDER BY id ASC LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(pool)
    .await?;
    let Some(progress_id) = progress_id else {
        return Err(JobError::new(format!(
            "No job progress found for course {course_id}"
        )));
    };

    let rows: Vec<(
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
    )> = sqlx::query_as(
        "SELECT DISTINCT ao.set_id, ao.assignment_id, ao.quiz_id,
                ao.discussion_topic_id, ao.wiki_page_id, ao.context_module_id
         FROM public.assignment_overrides ao
         JOIN public.groups g ON g.id = ao.set_id AND ao.set_type = 'Group'
         WHERE ao.workflow_state = 'active'
           AND g.context_type = 'Course' AND g.context_id = $1
           AND g.non_collaborative = TRUE",
    )
    .bind(course_id)
    .fetch_all(pool)
    .await?;

    let learning_objects: Vec<LearningObjectRef> = rows
        .into_iter()
        .map(|(set_id, assignment_id, quiz_id, discussion_topic_id, wiki_page_id, context_module_id)| {
            LearningObjectRef {
                set_id,
                assignment_id,
                quiz_id,
                discussion_topic_id,
                wiki_page_id,
                context_module_id,
            }
        })
        .collect();

    let total = learning_objects.len();
    let mut converted = 0usize;

    sqlx::query(
        "UPDATE public.progresses SET workflow_state = 'running', completion = 0, updated_at = $2 WHERE id = $1",
    )
    .bind(progress_id)
    .bind(now)
    .execute(pool)
    .await?;

    for slice in learning_objects.chunks(25) {
        for obj in slice {
            let concrete = resolve_concrete(pool, obj).await?;
            let Some(kind) = concrete else {
                destroy_orphaned(pool, obj, now).await?;
                continue;
            };
            convert_one(pool, *course_id, kind, now).await?;
            converted += 1;
        }
        let pct = if total > 0 {
            ((converted as f64 / total as f64) * 100.0).round()
        } else {
            100.0
        };
        sqlx::query("UPDATE public.progresses SET completion = $2, updated_at = $3 WHERE id = $1")
            .bind(progress_id)
            .bind(pct)
            .bind(now)
            .execute(pool)
            .await?;
    }

    sqlx::query(
        "UPDATE public.progresses SET workflow_state = 'completed', completion = 100, updated_at = $2 WHERE id = $1",
    )
    .bind(progress_id)
    .bind(now)
    .execute(pool)
    .await?;

    Ok(())
}

async fn resolve_concrete(
    pool: &PgPool,
    obj: &LearningObjectRef,
) -> Result<Option<ConcreteKind>, sqlx::Error> {
    if let Some(id) = obj.assignment_id {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM public.assignments WHERE id = $1 AND workflow_state NOT IN ('deleted', 'deleting'))",
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        return Ok(ok.then_some(ConcreteKind::Assignment(id)));
    }
    if let Some(id) = obj.quiz_id {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM public.quizzes WHERE id = $1 AND workflow_state <> 'deleted')",
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        return Ok(ok.then_some(ConcreteKind::Quiz(id)));
    }
    if let Some(id) = obj.discussion_topic_id {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM public.discussion_topics WHERE id = $1 AND workflow_state <> 'deleted')",
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        return Ok(ok.then_some(ConcreteKind::DiscussionTopic(id)));
    }
    if let Some(id) = obj.wiki_page_id {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM public.wiki_pages WHERE id = $1 AND workflow_state <> 'deleted')",
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        return Ok(ok.then_some(ConcreteKind::WikiPage(id)));
    }
    if let Some(id) = obj.context_module_id {
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM public.context_modules WHERE id = $1 AND workflow_state <> 'deleted')",
        )
        .bind(id)
        .fetch_one(pool)
        .await?;
        return Ok(ok.then_some(ConcreteKind::ContextModule(id)));
    }
    Ok(None)
}

async fn destroy_orphaned(
    pool: &PgPool,
    obj: &LearningObjectRef,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM public.assignment_overrides
         WHERE workflow_state = 'active' AND set_type = 'Group'
           AND set_id IS NOT DISTINCT FROM $1
           AND assignment_id IS NOT DISTINCT FROM $2
           AND quiz_id IS NOT DISTINCT FROM $3
           AND discussion_topic_id IS NOT DISTINCT FROM $4
           AND wiki_page_id IS NOT DISTINCT FROM $5
           AND context_module_id IS NOT DISTINCT FROM $6
         ORDER BY id ASC LIMIT 1",
    )
    .bind(obj.set_id)
    .bind(obj.assignment_id)
    .bind(obj.quiz_id)
    .bind(obj.discussion_topic_id)
    .bind(obj.wiki_page_id)
    .bind(obj.context_module_id)
    .fetch_optional(pool)
    .await?;
    if let Some(oid) = id {
        soft_delete_overrides(pool, &[oid], now).await?;
    }
    Ok(())
}

async fn load_tag_overrides(
    pool: &PgPool,
    kind: ConcreteKind,
) -> Result<Vec<TagOverrideRow>, sqlx::Error> {
    let (col, obj_id) = kind.col();
    let sql = format!(
        "SELECT ao.id, ao.set_id, ao.assignment_id, ao.assignment_version, ao.quiz_id, ao.wiki_page_id,
                ao.discussion_topic_id, ao.attachment_id, ao.context_module_id,
                ao.due_at, ao.all_day, ao.all_day_date, ao.unlock_at, ao.lock_at,
                ao.unassign_item, ao.parent_override_id, ao.root_account_id
         FROM public.assignment_overrides ao
         JOIN public.groups g ON g.id = ao.set_id
         WHERE ao.{col} = $1 AND ao.workflow_state = 'active'
           AND ao.set_type = 'Group' AND g.non_collaborative = TRUE
         ORDER BY ao.id ASC"
    );
    #[derive(sqlx::FromRow)]
    struct RawTagRow {
        id: i64,
        set_id: Option<i64>,
        assignment_id: Option<i64>,
        assignment_version: Option<i32>,
        quiz_id: Option<i64>,
        wiki_page_id: Option<i64>,
        discussion_topic_id: Option<i64>,
        attachment_id: Option<i64>,
        context_module_id: Option<i64>,
        due_at: Option<NaiveDateTime>,
        all_day: Option<bool>,
        all_day_date: Option<NaiveDate>,
        unlock_at: Option<NaiveDateTime>,
        lock_at: Option<NaiveDateTime>,
        unassign_item: Option<bool>,
        parent_override_id: Option<i64>,
        root_account_id: Option<i64>,
    }
    let rows: Vec<RawTagRow> = sqlx::query_as(&sql).bind(obj_id).fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .filter_map(|r| {
            Some(TagOverrideRow {
                id: r.id,
                set_id: r.set_id?,
                assignment_id: r.assignment_id,
                assignment_version: r.assignment_version,
                quiz_id: r.quiz_id,
                wiki_page_id: r.wiki_page_id,
                discussion_topic_id: r.discussion_topic_id,
                attachment_id: r.attachment_id,
                context_module_id: r.context_module_id,
                due_at: r.due_at,
                all_day: r.all_day,
                all_day_date: r.all_day_date,
                unlock_at: r.unlock_at,
                lock_at: r.lock_at,
                unassign_item: r.unassign_item,
                parent_override_id: r.parent_override_id,
                root_account_id: r.root_account_id,
            })
        })
        .collect())
}

async fn students_in_groups(pool: &PgPool, group_ids: &[i64]) -> Result<BTreeSet<i64>, sqlx::Error> {
    if group_ids.is_empty() {
        return Ok(BTreeSet::new());
    }
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT gm.user_id FROM public.group_memberships gm
         WHERE gm.group_id = ANY($1) AND gm.workflow_state = 'accepted'",
    )
    .bind(group_ids)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

async fn students_already_overridden(
    pool: &PgPool,
    kind: ConcreteKind,
) -> Result<BTreeSet<i64>, sqlx::Error> {
    let (col, obj_id) = kind.col();
    let sql = format!(
        "SELECT aos.user_id
         FROM public.assignment_override_students aos
         JOIN public.assignment_overrides ao ON ao.id = aos.assignment_override_id
         WHERE ao.{col} = $1 AND ao.workflow_state = 'active'
           AND ao.set_type = 'ADHOC' AND aos.workflow_state = 'active'"
    );
    let ids: Vec<i64> = sqlx::query_scalar(&sql).bind(obj_id).fetch_all(pool).await?;
    Ok(ids.into_iter().collect())
}

async fn convert_one(
    pool: &PgPool,
    course_id: i64,
    kind: ConcreteKind,
    now: NaiveDateTime,
) -> Result<(), JobError> {
    let tag_overrides = load_tag_overrides(pool, kind).await?;
    if tag_overrides.is_empty() {
        return Ok(());
    }

    // Checkpointed discussion assignment?
    if let ConcreteKind::Assignment(aid) = kind {
        let sub_rows: Vec<(i64, String)> = sqlx::query_as(
            "SELECT id, sub_assignment_tag FROM public.assignments
             WHERE parent_assignment_id = $1 AND workflow_state NOT IN ('deleted', 'deleting')
               AND sub_assignment_tag IN ('reply_to_topic', 'reply_to_entry')",
        )
        .bind(aid)
        .fetch_all(pool)
        .await?;
        let topic_sub = sub_rows.iter().find(|(_, t)| t == "reply_to_topic").map(|(i, _)| *i);
        let entry_sub = sub_rows.iter().find(|(_, t)| t == "reply_to_entry").map(|(i, _)| *i);
        if let (Some(topic_id), Some(entry_id)) = (topic_sub, entry_sub) {
            return convert_checkpointed(pool, course_id, aid, topic_id, entry_id, &tag_overrides, now)
                .await;
        }
    }

    match kind {
        ConcreteKind::ContextModule(cm_id) => {
            let group_ids: Vec<i64> = tag_overrides.iter().map(|o| o.set_id).collect();
            let in_tags = students_in_groups(pool, &group_ids).await?;
            let existing = students_already_overridden(pool, kind).await?;
            let to_override: Vec<i64> = in_tags.difference(&existing).copied().collect();
            let mut tx = pool.begin().await?;
            if !to_override.is_empty() {
                insert_adhoc_override(
                    &mut tx,
                    &AdhocSpec {
                        context_module_id: Some(cm_id),
                        root_account_id: tag_overrides.first().and_then(|o| o.root_account_id),
                        ..Default::default()
                    },
                    &to_override,
                    now,
                )
                .await?;
            }
            let ids: Vec<i64> = tag_overrides.iter().map(|o| o.id).collect();
            soft_delete_overrides_tx(&mut tx, &ids, now).await?;
            tx.commit().await?;
        }
        _ => {
            // Sort by due_at (Assignment/Quiz) or lock_at (DiscussionTopic/WikiPage):
            // Ruby sort_overrides places nil at the end before .reverse, so nils come FIRST after reverse!
            let sort_by_due = matches!(kind, ConcreteKind::Assignment(_) | ConcreteKind::Quiz(_));
            let mut non_nil: Vec<&TagOverrideRow> = Vec::new();
            let mut with_nil: Vec<&TagOverrideRow> = Vec::new();
            for o in &tag_overrides {
                let key = if sort_by_due { o.due_at } else { o.lock_at };
                if key.is_some() {
                    non_nil.push(o);
                } else {
                    with_nil.push(o);
                }
            }
            non_nil.sort_by_key(|o| if sort_by_due { o.due_at } else { o.lock_at });
            non_nil.extend(with_nil);
            non_nil.reverse();

            let mut already = students_already_overridden(pool, kind).await?;
            let mut prepared: Vec<(&TagOverrideRow, Vec<i64>)> = Vec::new();
            for o in non_nil {
                let in_tag = students_in_groups(pool, &[o.set_id]).await?;
                let mut picked = Vec::new();
                for uid in in_tag {
                    if already.insert(uid) {
                        picked.push(uid);
                    }
                }
                if !picked.is_empty() {
                    prepared.push((o, picked));
                }
            }

            let mut tx = pool.begin().await?;
            for (o, student_ids) in prepared {
                insert_adhoc_override(
                    &mut tx,
                    &AdhocSpec {
                        assignment_id: o.assignment_id,
                        assignment_version: o.assignment_version,
                        quiz_id: o.quiz_id,
                        wiki_page_id: o.wiki_page_id,
                        discussion_topic_id: o.discussion_topic_id,
                        attachment_id: o.attachment_id,
                        context_module_id: o.context_module_id,
                        due_at: o.due_at,
                        all_day: o.all_day,
                        all_day_date: o.all_day_date,
                        unlock_at: o.unlock_at,
                        lock_at: o.lock_at,
                        unassign_item: o.unassign_item.unwrap_or(false),
                        parent_override_id: o.parent_override_id,
                        root_account_id: o.root_account_id,
                        title: None,
                    },
                    &student_ids,
                    now,
                )
                .await?;
            }
            let ids: Vec<i64> = tag_overrides.iter().map(|o| o.id).collect();
            soft_delete_overrides_tx(&mut tx, &ids, now).await?;
            tx.commit().await?;
        }
    }
    Ok(())
}

async fn convert_checkpointed(
    pool: &PgPool,
    course_id: i64,
    parent_id: i64,
    topic_id: i64,
    entry_id: i64,
    parent_overrides: &[TagOverrideRow],
    now: NaiveDateTime,
) -> Result<(), JobError> {
    let group_ids: Vec<i64> = parent_overrides.iter().map(|o| o.set_id).collect();
    let in_tags = students_in_groups(pool, &group_ids).await?;
    let existing = students_already_overridden(pool, ConcreteKind::Assignment(parent_id)).await?;
    let students_to_override: BTreeSet<i64> = in_tags.difference(&existing).copied().collect();

    let topic_overrides = load_tag_overrides(pool, ConcreteKind::Assignment(topic_id)).await?;
    let entry_overrides = load_tag_overrides(pool, ConcreteKind::Assignment(entry_id)).await?;

    let mut tx = pool.begin().await?;
    if !students_to_override.is_empty() {
        // Filter to students enrolled in the course
        let s_vec: Vec<i64> = students_to_override.iter().copied().collect();
        let valid_students: BTreeSet<i64> = sqlx::query_scalar(
            "SELECT DISTINCT user_id FROM public.enrollments
             WHERE course_id = $1 AND type IN ('StudentEnrollment', 'StudentViewEnrollment')
               AND workflow_state <> 'deleted' AND user_id = ANY($2)",
        )
        .bind(course_id)
        .bind(&s_vec)
        .fetch_all(&mut *tx)
        .await?
        .into_iter()
        .collect();

        // Map each student -> set of group_ids they belong to
        let gm_rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT user_id, group_id FROM public.group_memberships
             WHERE workflow_state = 'accepted' AND group_id = ANY($1) AND user_id = ANY($2)",
        )
        .bind(&group_ids)
        .bind(&s_vec)
        .fetch_all(&mut *tx)
        .await?;
        let mut by_user: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
        for (uid, gid) in gm_rows {
            if valid_students.contains(&uid) {
                by_user.entry(uid).or_default().push(gid);
            }
        }

        // Group students by (topic_due, entry_due, unlock_at, lock_at, unassign_item)
        #[derive(PartialEq, Eq, PartialOrd, Ord)]
        struct DatesKey {
            topic_due: Option<NaiveDateTime>,
            entry_due: Option<NaiveDateTime>,
            unlock_at: Option<NaiveDateTime>,
            lock_at: Option<NaiveDateTime>,
            unassign: bool,
        }
        let latest = |vals: Vec<Option<NaiveDateTime>>| -> Option<NaiveDateTime> {
            // sort_overrides puts nils first after reverse
            if vals.iter().any(Option::is_none) {
                None
            } else {
                vals.into_iter().flatten().max()
            }
        };
        let mut grouped: BTreeMap<DatesKey, Vec<i64>> = BTreeMap::new();
        for (uid, gids) in by_user {
            let t_dues: Vec<_> = topic_overrides
                .iter()
                .filter(|o| gids.contains(&o.set_id))
                .map(|o| o.due_at)
                .collect();
            let e_dues: Vec<_> = entry_overrides
                .iter()
                .filter(|o| gids.contains(&o.set_id))
                .map(|o| o.due_at)
                .collect();
            let unlocks: Vec<_> = parent_overrides
                .iter()
                .filter(|o| gids.contains(&o.set_id))
                .map(|o| o.unlock_at)
                .collect();
            let locks: Vec<_> = parent_overrides
                .iter()
                .filter(|o| gids.contains(&o.set_id))
                .map(|o| o.lock_at)
                .collect();
            let unassign = gids.len() == 1
                && topic_overrides
                    .iter()
                    .find(|o| o.set_id == gids[0])
                    .and_then(|o| o.unassign_item)
                    .unwrap_or(false);
            let key = DatesKey {
                topic_due: latest(t_dues),
                entry_due: latest(e_dues),
                unlock_at: latest(unlocks),
                lock_at: latest(locks),
                unassign,
            };
            grouped.entry(key).or_default().push(uid);
        }

        for (key, uids) in grouped {
            let root_account_id = parent_overrides.first().and_then(|o| o.root_account_id);
            let parent_ver = parent_overrides.first().and_then(|o| o.assignment_version);
            let topic_ver = topic_overrides.first().and_then(|o| o.assignment_version);
            let entry_ver = entry_overrides.first().and_then(|o| o.assignment_version);
            let parent_oid = insert_adhoc_override(
                &mut tx,
                &AdhocSpec {
                    assignment_id: Some(parent_id),
                    assignment_version: parent_ver,
                    unlock_at: key.unlock_at,
                    lock_at: key.lock_at,
                    unassign_item: key.unassign,
                    root_account_id,
                    ..Default::default()
                },
                &uids,
                now,
            )
            .await?;
            insert_adhoc_override(
                &mut tx,
                &AdhocSpec {
                    assignment_id: Some(topic_id),
                    assignment_version: topic_ver,
                    due_at: key.topic_due,
                    all_day: key.topic_due.map(|_| false),
                    all_day_date: key.topic_due.map(|d| d.date()),
                    unlock_at: key.unlock_at,
                    lock_at: key.lock_at,
                    unassign_item: key.unassign,
                    parent_override_id: Some(parent_oid),
                    root_account_id,
                    ..Default::default()
                },
                &uids,
                now,
            )
            .await?;
            insert_adhoc_override(
                &mut tx,
                &AdhocSpec {
                    assignment_id: Some(entry_id),
                    assignment_version: entry_ver,
                    due_at: key.entry_due,
                    all_day: key.entry_due.map(|_| false),
                    all_day_date: key.entry_due.map(|d| d.date()),
                    unlock_at: key.unlock_at,
                    lock_at: key.lock_at,
                    unassign_item: key.unassign,
                    parent_override_id: Some(parent_oid),
                    root_account_id,
                    ..Default::default()
                },
                &uids,
                now,
            )
            .await?;
        }
    }

    let mut del_ids: Vec<i64> = parent_overrides.iter().map(|o| o.id).collect();
    del_ids.extend(topic_overrides.iter().map(|o| o.id));
    del_ids.extend(entry_overrides.iter().map(|o| o.id));
    soft_delete_overrides_tx(&mut tx, &del_ids, now).await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Default)]
struct AdhocSpec {
    assignment_id: Option<i64>,
    assignment_version: Option<i32>,
    quiz_id: Option<i64>,
    wiki_page_id: Option<i64>,
    discussion_topic_id: Option<i64>,
    attachment_id: Option<i64>,
    context_module_id: Option<i64>,
    due_at: Option<NaiveDateTime>,
    all_day: Option<bool>,
    all_day_date: Option<NaiveDate>,
    unlock_at: Option<NaiveDateTime>,
    lock_at: Option<NaiveDateTime>,
    unassign_item: bool,
    parent_override_id: Option<i64>,
    root_account_id: Option<i64>,
    title: Option<String>,
}

async fn insert_override_version(
    conn: &mut PgConnection,
    oid: i64,
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let max_num: Option<i32> = sqlx::query_scalar(
        "SELECT MAX(number) FROM public.versions
         WHERE versionable_type = 'AssignmentOverride' AND versionable_id = $1",
    )
    .bind(oid)
    .fetch_one(&mut *conn)
    .await?;
    let next = max_num.unwrap_or(0) + 1;
    let table = canvas_db::assignment_versions::versions_table(oid);
    let yaml = format!("---\nid: {oid}\n");
    let sql = format!(
        "INSERT INTO public.{table} (versionable_id, versionable_type, number, yaml, created_at)
         VALUES ($1, 'AssignmentOverride', $2, $3, $4)"
    );
    sqlx::query(&sql)
        .bind(oid)
        .bind(next)
        .bind(&yaml)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn insert_adhoc_override(
    conn: &mut PgConnection,
    spec: &AdhocSpec,
    student_ids: &[i64],
    now: NaiveDateTime,
) -> Result<i64, sqlx::Error> {
    let title = spec.title.as_deref().unwrap_or("No Title");
    let oid: i64 = sqlx::query_scalar(
        "INSERT INTO public.assignment_overrides
         (assignment_id, assignment_version, quiz_id, wiki_page_id, discussion_topic_id,
          attachment_id, context_module_id, set_type, title, due_at, due_at_overridden,
          all_day, all_day_date, unlock_at, unlock_at_overridden,
          lock_at, lock_at_overridden, unassign_item, parent_override_id, root_account_id,
          workflow_state, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'ADHOC', $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, 'active', $20, $20)
         RETURNING id",
    )
    .bind(spec.assignment_id)
    .bind(spec.assignment_version)
    .bind(spec.quiz_id)
    .bind(spec.wiki_page_id)
    .bind(spec.discussion_topic_id)
    .bind(spec.attachment_id)
    .bind(spec.context_module_id)
    .bind(title)
    .bind(spec.due_at)
    .bind(spec.due_at.is_some())
    .bind(spec.all_day)
    .bind(spec.all_day_date)
    .bind(spec.unlock_at)
    .bind(spec.unlock_at.is_some())
    .bind(spec.lock_at)
    .bind(spec.lock_at.is_some())
    .bind(spec.unassign_item)
    .bind(spec.parent_override_id)
    .bind(spec.root_account_id)
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;

    if let (Some(due_at), Some(root_id)) = (spec.due_at, spec.root_account_id) {
        if spec.assignment_id.is_some() && due_at > now {
            sqlx::query(
                "INSERT INTO public.scheduled_smart_alerts
                 (context_type, alert_type, context_id, due_at, root_account_id, created_at, updated_at)
                 VALUES ('AssignmentOverride', 'due_date_reminder', $1, $2, $3, $4, $4)",
            )
            .bind(oid)
            .bind(due_at)
            .bind(root_id)
            .bind(now)
            .execute(&mut *conn)
            .await?;
        }
    }
    insert_override_version(conn, oid, now).await?;

    for uid in student_ids {
        sqlx::query(
            "INSERT INTO public.assignment_override_students
             (assignment_override_id, user_id, workflow_state,
              assignment_id, quiz_id, wiki_page_id, discussion_topic_id,
              attachment_id, context_module_id, created_at, updated_at)
             VALUES ($1, $2, 'active', $3, $4, $5, $6, $7, $8, $9, $9)",
        )
        .bind(oid)
        .bind(uid)
        .bind(spec.assignment_id)
        .bind(spec.quiz_id)
        .bind(spec.wiki_page_id)
        .bind(spec.discussion_topic_id)
        .bind(spec.attachment_id)
        .bind(spec.context_module_id)
        .bind(now)
        .execute(&mut *conn)
        .await?;
    }
    Ok(oid)
}

async fn soft_delete_overrides(
    pool: &PgPool,
    ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    let mut tx = pool.begin().await?;
    soft_delete_overrides_tx(&mut tx, ids, now).await?;
    tx.commit().await
}

async fn soft_delete_overrides_tx(
    conn: &mut PgConnection,
    ids: &[i64],
    now: NaiveDateTime,
) -> Result<(), sqlx::Error> {
    if ids.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE public.assignment_overrides SET workflow_state = 'deleted', updated_at = $2
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE public.assignment_override_students SET workflow_state = 'deleted', updated_at = $2
         WHERE assignment_override_id = ANY($1) AND workflow_state = 'active'",
    )
    .bind(ids)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "DELETE FROM public.scheduled_smart_alerts
         WHERE context_type = 'AssignmentOverride' AND context_id = ANY($1)",
    )
    .bind(ids)
    .execute(&mut *conn)
    .await?;
    for &oid in ids {
        insert_override_version(conn, oid, now).await?;
    }
    Ok(())
}
