//! The part of `routes::groups_collab::memberships` other areas use; the rest is in
//! rust/crates/web-groups/src/routes/groups_collab/memberships.rs.

use canvas_db::groups_collab_store::{self as gdb, GroupMembershipRow, GroupRow};

use super::random_u64;
use crate::api::Fallback;

/// `GroupMembership#destroy` (soft delete) and its callbacks: group touch,
/// leadership sync and due dates. What it doesn't port refuses before any write.
pub async fn remove_membership(
    pool: &canvas_db::PgPool,
    group: &GroupRow,
    mem: &GroupMembershipRow,
    now: chrono::NaiveDateTime,
) -> Result<GroupMembershipRow, Fallback> {
    let due_date_assignments = due_date_assignments(pool, group).await?;
    let cat = match group.group_category_id {
        Some(cid) => gdb::find_active_group_category(pool, cid).await?,
        None => None,
    };
    let mut tx = pool.begin().await?;
    let deleted = gdb::update_group_membership(&mut tx, mem.id, "deleted", mem.moderator, now).await?;
    gdb::touch_groups(&mut tx, &[group.id], now).await?;
    gdb::sync_group_leadership(
        &mut tx,
        group.id,
        cat.as_ref().and_then(|c| c.auto_leader.as_deref()),
        random_u64(),
        now,
    )
    .await?;
    tx.commit().await?;
    if mem.workflow_state != "deleted" {
        update_cached_due_dates(pool, group, &due_date_assignments, mem.user_id, None, now).await?;
    }
    Ok(deleted)
}

/// `GroupMembership#update_cached_due_dates` after its `workflow_state`
/// changed: the recompute, then `User.touch_and_clear_cache_keys([user])`.
/// `executing` is the request under `with_executing_user(@current_user)`:
/// its user audits due date changes, written in its `Time.zone`.
pub async fn update_cached_due_dates(
    pool: &canvas_db::PgPool,
    group: &GroupRow,
    assignments: &[i64],
    user_id: i64,
    executing: Option<&crate::ctx::Ctx>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    if group.group_category_id.is_none() || group.context_type != "Course" {
        return Ok(());
    }
    let executing_user = executing.and_then(|c| c.login.as_ref()).map(|l| l.user.id);
    let zone = match executing {
        Some(ctx) if executing_user.is_some() && !assignments.is_empty() => {
            Some(crate::time_parse::request_zone(ctx).await.map_err(Fallback::after_write)?)
        }
        _ => None,
    };
    let iso8601 = |t: chrono::NaiveDateTime| match &zone {
        Some(zone) => crate::page::env_helpers::iso8601_in(zone, t),
        None => t.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    };
    let run = canvas_db::groups_slm::MembershipSlm {
        course_id: group.context_id,
        root_account_id: group.root_account_id,
        assignment_ids: assignments,
        user_ids: &[user_id],
        process_cache: true,
        executing_user,
    };
    canvas_db::groups_slm::recompute(pool, &run, &iso8601, now).await.map_err(Fallback::after_write)?;
    if group.non_collaborative {
        // `process_cache_for_{wiki_pages,discussion_topics,quizzes,context_modules}`
        let targets = gdb::diff_tag_override_targets(pool, group.id).await?;
        gdb::touch_diff_tag_override_targets(pool, &targets, now).await?;
    }
    canvas_db::users_rows::touch_user(pool, user_id, now).await?;
    Ok(())
}

/// `GroupMembership#update_cached_due_dates` for a course group: the
/// assignments it recomputes (empty when it does nothing).
pub async fn due_date_assignments(pool: &canvas_db::PgPool, group: &gdb::GroupRow) -> Result<Vec<i64>, Fallback> {
    let Some(cat_id) = group.group_category_id.filter(|_| group.context_type == "Course") else {
        return Ok(Vec::new());
    };
    // a differentiation tag recomputes its overrides' assignments
    Ok(if group.non_collaborative {
        gdb::diff_tag_override_targets(pool, group.id).await?.assignments
    } else {
        canvas_db::gradebook_rows::group_category_due_date_assignments(pool, group.context_id, cat_id).await?
    })
}
