//! `Checkpoints::DiscussionCheckpointCreatorService` and `UpdaterService`,
//! with the `DateOverride*Service`s for ADHOC, section and course dates.

pub use canvas_web_core::routes::assignments::checkpoints::*;

use canvas_db::assignments_store as store;
use chrono::NaiveDateTime;

use crate::api::{Call, Fallback};

/// `CheckpointedDiscussionOverrideConverter`: each differentiation tag
/// override on the parent becomes an ADHOC date on both checkpoints (with
/// that checkpoint's tag dates) for the tag's students not already in an
/// ADHOC override, then every tag override is destroyed. Students in multiple
/// tags share an override only when all four effective dates match.
pub(crate) async fn convert_checkpointed_tag_overrides(
    call: &Call,
    course_id: i64,
    root_account_id: i64,
    parent_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let tag_ovs = store::find_tag_overrides_for_object(pool, "assignment_id", parent_id).await?;
    if tag_ovs.is_empty() {
        return Ok(());
    }
    check_checkpoints_supported(pool, course_id).await?;
    let topic = required_checkpoint(pool, parent_id, REPLY_TO_TOPIC).await?;
    let entry = required_checkpoint(pool, parent_id, REPLY_TO_ENTRY).await?;
    let topic_dates = store::find_tag_overrides_for_object(pool, "assignment_id", topic.id).await?;
    let entry_dates = store::find_tag_overrides_for_object(pool, "assignment_id", entry.id).await?;
    let overridden = store::adhoc_overridden_student_ids(pool, "assignment_id", parent_id).await?;
    let mut members: Vec<(i64, Vec<i64>)> = Vec::new();
    for t in &tag_ovs {
        let Some(gid) = t.set_id else { continue };
        members.push((gid, store::accepted_group_member_ids(pool, gid).await?));
    }
    let mut tags = std::collections::BTreeMap::<i64, Vec<i64>>::new();
    for (group, students) in &members {
        for &student in students.iter().filter(|id| !overridden.contains(id)) {
            tags.entry(student).or_default().push(*group);
        }
    }
    let mut dates = Vec::new();
    for (gid, m) in &members {
        let students: Vec<i64> = m.iter().copied().filter(|u| tags.get(u).is_some_and(|ids| ids.len() == 1)).collect();
        if students.is_empty() {
            continue;
        }
        let mut pair = Vec::new();
        for rows in [&topic_dates, &entry_dates] {
            let t = rows.iter().find(|t| t.set_id == Some(*gid));
            pair.push(CheckpointOverride {
                id: None,
                set_type: "ADHOC",
                set_id: None,
                student_ids: students.clone(),
                due_at: t.and_then(|t| t.due_at).map(Into::into),
                unlock_at: t.and_then(|t| t.unlock_at).map(Into::into),
                lock_at: t.and_then(|t| t.lock_at).map(Into::into),
                unassign_item: t.is_some_and(|t| t.unassign_item),
                absent: [false; 3],
            });
        }
        dates.push(pair);
    }
    let singles = dates.len();
    for (student, groups) in tags.into_iter().filter(|(_, groups)| groups.len() > 1) {
        // TagOverrideConverter#sort_overrides places nil ahead of the
        // latest date. Availability comes from the parent assignment.
        let latest = |rows: &[store::TagOverrideRow], field: fn(&store::TagOverrideRow) -> Option<NaiveDateTime>, name: &str| {
            rows.iter().filter(|row| row.set_id.is_some_and(|g| groups.contains(&g)))
                .map(field).map(|d| d.map(crate::time_parse::WideTime::from)).max_by_key(|date| (date.is_none(), *date)).ok_or_else(|| Fallback::nil_method(name))
        };
        let unlock_at = latest(&tag_ovs, |o| o.unlock_at, "unlock_at")?;
        let lock_at = latest(&tag_ovs, |o| o.lock_at, "lock_at")?;
        let due = [latest(&topic_dates, |o| o.due_at, "due_at")?, latest(&entry_dates, |o| o.due_at, "due_at")?];
        if let Some(pair) = dates[singles..].iter_mut().find(|pair| {
            pair[0].unlock_at == unlock_at && pair[0].lock_at == lock_at && [pair[0].due_at, pair[1].due_at] == due
        }) {
            for o in pair {
                o.student_ids.push(student);
            }
        } else {
            dates.push(due.into_iter().map(|due_at| CheckpointOverride {
                id: None, set_type: "ADHOC", set_id: None, student_ids: vec![student],
                due_at, unlock_at, lock_at, unassign_item: false, absent: [false; 3],
            }).collect());
        }
    }
    let check = [CheckpointInput {
        tag: REPLY_TO_TOPIC,
        points_possible: None,
        due_at: None,
        unlock_at: None,
        lock_at: None,
        replies_required: 1,
        only_visible: false,
        overrides: dates.iter().flatten().map(clone_override).collect(),
    }];
    check_new_overrides(pool, course_id, &check).await?;
    for pair in &dates {
        for (c, o) in [&topic, &entry].into_iter().zip(pair) {
            let published = c.c_workflow_state == "published";
            create_checkpoint_override(pool, course_id, root_account_id, c.id, parent_id, published, o, now).await?;
        }
    }
    // the parent's, then each checkpoint's (a parent's destroy takes its children)
    for owner in [parent_id, topic.id, entry.id] {
        for t in store::find_tag_overrides_for_object(pool, "assignment_id", owner).await? {
            destroy_override(pool, t.id, Some("assignment_id"), now).await?;
        }
    }
    recompute_checkpoint_due_dates(call, course_id, root_account_id, topic.id, parent_id, now).await.map_err(Fallback::after_write)?;
    recompute_checkpoint_due_dates(call, course_id, root_account_id, entry.id, parent_id, now).await.map_err(Fallback::after_write)
}

fn clone_override(o: &CheckpointOverride) -> CheckpointOverride {
    CheckpointOverride {
        id: o.id,
        set_type: o.set_type,
        set_id: o.set_id,
        student_ids: o.student_ids.clone(),
        due_at: o.due_at,
        unlock_at: o.unlock_at,
        lock_at: o.lock_at,
        unassign_item: o.unassign_item,
        absent: o.absent,
    }
}
