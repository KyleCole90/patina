//! ConditionalRelease::MigrationService and the override import shared by
//! AssignmentImporter and QuizImporter.
use super::{ImportState, JobError, NaiveDateTime, PgPool, V, is_truthy, parse_ts};
use crate::cartridge::export::ExportSelection;
use canvas_db::assignment_versions as av;
use canvas_db::assignments_store::{self as store, ObjectOverrideWrite, OverrideObjectTarget};
use canvas_web_core::routes::assignments::overrides::version_override;
use canvas_web_core::routes::assignments::{all_day_interpretation, fancy_midnight};
use serde_json::json;
use std::collections::HashMap;

pub(in crate::cartridge) async fn export_rules(
    pool: &PgPool,
    course: i64,
    selection: &ExportSelection,
    keys: &HashMap<i64, String>,
    key: impl Fn(i64) -> String,
) -> Result<Option<String>, JobError> {
    if !crate::cartridge::cc_course::conditional_release(pool, course).await? {
        return Ok(None);
    }
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id,trigger_assignment_id FROM conditional_release_rules
         WHERE course_id=$1 AND deleted_at IS NULL ORDER BY id",
    )
    .bind(course)
    .fetch_all(pool)
    .await?;
    let translated =
        |id| json!({"$canvas_assignment_id": keys.get(&id).cloned().unwrap_or_else(|| key(id))});
    let mut rules = Vec::new();
    for (rule, trigger) in rows {
        if selection.is_selective
            && !keys
                .get(&trigger)
                .is_some_and(|k| selection.export_object("assignments", k, false))
        {
            continue;
        }
        let ranges: Vec<(i64,Option<f64>,Option<f64>)> = sqlx::query_as(
            "SELECT id,lower_bound::float8,upper_bound::float8 FROM conditional_release_scoring_ranges
             WHERE rule_id=$1 AND deleted_at IS NULL ORDER BY position,id")
            .bind(rule).fetch_all(pool).await?;
        let mut scoring_ranges = Vec::new();
        for (range, lower, upper) in ranges {
            let sets: Vec<Vec<i64>> = sqlx::query_scalar(
                "SELECT ARRAY(SELECT a.assignment_id FROM conditional_release_assignment_set_associations a
                              WHERE a.assignment_set_id=s.id AND a.deleted_at IS NULL ORDER BY a.position,a.id)
                 FROM conditional_release_assignment_sets s WHERE s.scoring_range_id=$1
                   AND s.deleted_at IS NULL ORDER BY s.position,s.id")
                .bind(range).fetch_all(pool).await?;
            let sets: Vec<_> = sets.into_iter().map(|ids| json!({
                "assignment_set_associations": ids.into_iter().map(translated).collect::<Vec<_>>()
            })).collect();
            scoring_ranges
                .push(json!({"lower_bound":lower,"upper_bound":upper,"assignment_sets":sets}));
        }
        rules.push(
            json!({"trigger_assignment_id":translated(trigger),"scoring_ranges":scoring_ranges}),
        );
    }
    Ok((!rules.is_empty()).then(|| json!({"native":true,"rules":rules}).to_string()))
}

fn items<'a>(v: &'a V, field: &str) -> &'a [V] {
    v.get(field)
        .and_then(V::as_array)
        .map_or(&[], Vec::as_slice)
}

pub(super) async fn import_rules(
    pool: &PgPool,
    state: &ImportState,
    data: &V,
) -> Result<(), JobError> {
    let Some(content) = data.pointer("/external_content/conditional_release") else {
        return Ok(());
    };
    let native = is_truthy(content.get("native"));
    let trigger_key = if native {
        "trigger_assignment_id"
    } else {
        "trigger_assignment"
    };
    let assoc_key = if native {
        "assignment_set_associations"
    } else {
        "assignments"
    };
    // Earlier selective imports can supply an assignment absent from this package.
    let mut ids = state.assignments.clone();
    let prior: Vec<(String, i64)> = sqlx::query_as(
        "SELECT migration_id,id FROM assignments WHERE context_type='Course' AND context_id=$1
         AND migration_id IS NOT NULL ORDER BY id",
    )
    .bind(state.context_id)
    .fetch_all(pool)
    .await?;
    for (key, id) in prior {
        ids.entry(key).or_insert(id);
    }
    let resolve = |value: &V| {
        ids.get(value.get("$canvas_assignment_id")?.as_str()?)
            .copied()
    };
    let root = state.root_account_id;
    let now = state.now;
    'rules: for rule in items(content, "rules") {
        let Some(trigger) = resolve(&rule[trigger_key]) else {
            continue;
        };
        let mut tx = pool.begin().await?;
        let existing: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM conditional_release_rules WHERE course_id=$1 AND trigger_assignment_id=$2
             AND deleted_at IS NULL ORDER BY id LIMIT 1 FOR UPDATE")
            .bind(state.context_id).bind(trigger).fetch_optional(&mut *tx).await?;
        let rule_id = if let Some(id) = existing {
            sqlx::query(
                "WITH ranges AS (
                   UPDATE conditional_release_scoring_ranges SET deleted_at=$2,updated_at=$2
                   WHERE rule_id=$1 AND deleted_at IS NULL RETURNING id
                 ), sets AS (
                   UPDATE conditional_release_assignment_sets SET deleted_at=$2,updated_at=$2
                   WHERE scoring_range_id IN (SELECT id FROM ranges) AND deleted_at IS NULL RETURNING id
                 )
                 UPDATE conditional_release_assignment_set_associations SET deleted_at=$2,updated_at=$2
                 WHERE assignment_set_id IN (SELECT id FROM sets) AND deleted_at IS NULL")
                .bind(id).bind(now).execute(&mut *tx).await?;
            id
        } else {
            sqlx::query_scalar(
                "INSERT INTO conditional_release_rules (course_id,trigger_assignment_id,root_account_id,created_at,updated_at)
                 VALUES ($1,$2,$3,$4,$4) RETURNING id")
                .bind(state.context_id).bind(trigger).bind(root).bind(now).fetch_one(&mut *tx).await?
        };
        for (i, range) in items(rule, "scoring_ranges").iter().enumerate() {
            let bound = |v: &V| v.as_f64().or_else(|| v.as_str()?.parse::<f64>().ok());
            let lower = bound(&range["lower_bound"]);
            let upper = bound(&range["upper_bound"]);
            if lower.or(upper).is_none()
                || lower
                    .into_iter()
                    .chain(upper)
                    .any(|n| n < 0.0 || !n.is_finite())
                || lower.zip(upper).is_some_and(|(l, u)| l > u)
            {
                continue 'rules;
            }
            let range_id: i64 = sqlx::query_scalar(
                "INSERT INTO conditional_release_scoring_ranges
                 (rule_id,lower_bound,upper_bound,position,root_account_id,created_at,updated_at)
                 VALUES ($1,$2::text::numeric,$3::text::numeric,$4,$5,$6,$6) RETURNING id",
            )
            .bind(rule_id)
            .bind(lower.map(|n| json!(n).to_string()))
            .bind(upper.map(|n| json!(n).to_string()))
            .bind(i as i32 + 1)
            .bind(root)
            .bind(now)
            .fetch_one(&mut *tx)
            .await?;
            for (j, set) in items(range, "assignment_sets").iter().enumerate() {
                let set_id: i64 = sqlx::query_scalar(
                    "INSERT INTO conditional_release_assignment_sets
                     (scoring_range_id,position,root_account_id,created_at,updated_at)
                     VALUES ($1,$2,$3,$4,$4) RETURNING id",
                )
                .bind(range_id)
                .bind(j as i32 + 1)
                .bind(root)
                .bind(now)
                .fetch_one(&mut *tx)
                .await?;
                let mut seen = std::collections::HashSet::new();
                for (k, assignment) in items(set, assoc_key).iter().filter_map(resolve).enumerate()
                {
                    if assignment == trigger || !seen.insert(assignment) {
                        continue 'rules;
                    }
                    sqlx::query(
                        "INSERT INTO conditional_release_assignment_set_associations
                         (assignment_set_id,assignment_id,position,root_account_id,created_at,updated_at)
                         VALUES ($1,$2,$3,$4,$5,$5)")
                        .bind(set_id).bind(assignment).bind(k as i32+1).bind(root).bind(now).execute(&mut *tx).await?;
                }
            }
        }
        tx.commit().await?;
    }
    Ok(())
}

fn timestamp(value: &V) -> Option<NaiveDateTime> {
    if let Some(ms) = value.as_i64().or_else(|| value.as_str()?.parse().ok()) {
        return chrono::DateTime::from_timestamp(ms / 1000, 0)
            .filter(|_| ms >= 1000)
            .map(|d| d.naive_utc());
    }
    parse_ts(value.as_str().map(|s| s.trim_end_matches(" UTC")))
}

pub(super) enum Owner {
    Assignment(i64),
    Quiz(i64),
}

fn set_id(o: &V) -> Option<i64> {
    o["set_id"]
        .as_i64()
        .or_else(|| o["set_id"].as_str()?.parse().ok())
}

fn enabled(o: &V, conditional_release: bool) -> bool {
    conditional_release || o["set_type"] != "Noop" || set_id(o) != Some(1)
}

pub(super) fn has_overrides(item: &V, conditional_release: bool) -> bool {
    items(item, "assignment_overrides")
        .iter()
        .any(|o| enabled(o, conditional_release))
}

pub(super) async fn overrides(
    pool: &PgPool,
    state: &mut ImportState,
    item: &V,
    owner: Owner,
) -> Result<bool, JobError> {
    let list = items(item, "assignment_overrides");
    if list.is_empty()
        && !is_truthy(item.get("has_group_category"))
        && !(item["submission_types"] == "wiki_page" && state.conditional_release)
    {
        return Ok(true);
    }
    let (column, id) = match owner {
        Owner::Assignment(id) => ("assignment_id", id),
        Owner::Quiz(id) => ("quiz_id", id),
    };
    let mut added = false;
    for o in list {
        let kind = o["set_type"].as_str().unwrap_or("ADHOC");
        let set_id = set_id(o);
        if !enabled(o, state.conditional_release) {
            continue;
        }
        let target = match owner {
            Owner::Assignment(id) => {
                let quiz = store::find_quiz_for_assignment(pool, id).await?;
                let version = av::max_version_number(pool, "Assignment", id).await?.max(1);
                OverrideObjectTarget::Assignment {
                    id,
                    version,
                    quiz_id: quiz.map(|q| q.0),
                    quiz_version: quiz.map(|q| q.1.max(1)),
                }
            }
            Owner::Quiz(id) => {
                let (assignment_id,version,assignment_version):(Option<i64>,i32,Option<i32>) = sqlx::query_as(
                    "SELECT q.assignment_id,
                     (SELECT COALESCE(MAX(number),1)::int FROM versions WHERE versionable_type='Quizzes::Quiz' AND versionable_id=q.id),
                     CASE WHEN q.assignment_id IS NOT NULL THEN
                       (SELECT COALESCE(MAX(number),1)::int FROM versions WHERE versionable_type='Assignment' AND versionable_id=q.assignment_id)
                     END FROM quizzes q WHERE id=$1").bind(id).fetch_one(pool).await?;
                OverrideObjectTarget::Quiz {
                    id,
                    version,
                    assignment_id,
                    assignment_version,
                }
            }
        };
        // Concrete sets are local ids, never migration ids. Do not attach
        // another course's sections or groups when reading a foreign CC.
        let title: Option<String> = match kind {
            "Noop" | "ADHOC" if kind == "Noop" || set_id.is_none() => {
                Some(o["title"].as_str().unwrap_or("No Title").into())
            }
            "Course" if set_id==Some(state.context_id) => store::course_name_by_id(pool,state.context_id).await?,
            "CourseSection" => sqlx::query_scalar("SELECT name FROM course_sections WHERE id=$1 AND course_id=$2")
                .bind(set_id).bind(state.context_id).fetch_optional(pool).await?,
            "Group" => sqlx::query_scalar("SELECT g.name FROM groups g JOIN assignments a ON a.group_category_id=g.group_category_id
                WHERE g.id=$1 AND g.context_type='Course' AND g.context_id=$2 AND a.id=$3")
                .bind(set_id).bind(state.context_id).bind(target.fk_cols().0).fetch_optional(pool).await?,
            _ => None,
        };
        let Some(title) = title else {
            let name = item["title"].as_str().unwrap_or("");
            let message = format!("Import Error: Assignment - \"{name}\"");
            super::add_migration_issue(pool, state.cm_id, &message, "warning", None, state.now)
                .await?;
            return Ok(false);
        };
        let rows = store::active_overrides_for_object_with_modules(pool, column, id, &[]).await?;
        let old = rows
            .iter()
            .find(|r| r.set_type.as_deref() == Some(kind) && r.set_id == set_id);
        let date = |field: &str, prev: Option<NaiveDateTime>| match o.get(field) {
            Some(value) => timestamp(value),
            None => prev,
        };
        let due = date("due_at", old.and_then(|r| r.due_at)).map(fancy_midnight);
        let (all_day, all_day_date) = all_day_interpretation(
            due,
            old.and_then(|r| r.due_at),
            old.and_then(|r| r.all_day).unwrap_or(false),
            old.and_then(|r| r.all_day_date),
        );
        let input = ObjectOverrideWrite {
            target,
            root_account_id: Some(state.root_account_id),
            set_type: kind,
            set_id,
            title: &title,
            due_at: due,
            due_at_overridden: o.get("due_at").is_some()
                || old.is_some_and(|r| r.due_at_overridden),
            all_day: if o.get("due_at").is_some() {
                Some(all_day)
            } else {
                old.and_then(|r| r.all_day)
            },
            all_day_date,
            unlock_at: date("unlock_at", old.and_then(|r| r.unlock_at)),
            unlock_at_overridden: o.get("unlock_at").is_some()
                || old.is_some_and(|r| r.unlock_at_overridden),
            lock_at: date("lock_at", old.and_then(|r| r.lock_at)).map(fancy_midnight),
            lock_at_overridden: o.get("lock_at").is_some()
                || old.is_some_and(|r| r.lock_at_overridden),
            unassign_item: old.is_some_and(|r| r.unassign_item),
            student_ids: None,
            now: state.now,
        };
        let before = if let Some(r) = old {
            Some(
                av::load_override_attrs(pool, r.id)
                    .await
                    .map_err(|e| JobError::new(format!("{e:?}")))?,
            )
        } else {
            None
        };
        let row = match old {
            Some(r) => store::update_object_override(pool, r.id, &input).await?,
            None => store::create_object_override(pool, &input).await?,
        };
        if old.is_some() {
            // AssignmentOverride#default_values refreshes the version links on
            // every save, even when the override already existed.
            let (_, assignment_version, _, quiz_version, _, _) = target.fk_cols();
            sqlx::query("UPDATE assignment_overrides SET assignment_version=$2, quiz_version=$3 WHERE id=$1")
                .bind(row.id).bind(assignment_version).bind(quiz_version).execute(pool).await?;
        }
        if let Some(before) = before.as_ref() {
            version_override(pool, row.id, Some((before, &["title"])), &super::CalTz::utc(), &[], state.now)
                .await
                .map_err(|e| JobError::new(format!("{e:?}")))?;
        } else {
            let attrs = av::load_override_attrs(pool, row.id).await.map_err(|e| JobError::new(format!("{e:?}")))?;
            av::insert_typed_version_now(pool, "AssignmentOverride", row.id, &attrs.imported_override_yaml(), av::OVERRIDE_KEEP, state.now).await?;
        }
        if old.and_then(|r| r.due_at) != row.due_at
            && let Some(assignment) = row.assignment_id
            && canvas_db::checkpoint_writes::assignment_workflow_state(pool, assignment)
                .await?
                .as_deref()
                == Some("published")
            && canvas_db::quizzes_store::course_active_now(pool, state.context_id, state.now)
                .await?
        {
            store::sync_due_date_smart_alert_for_type(
                pool,
                "AssignmentOverride",
                row.id,
                state.root_account_id,
                row.due_at,
                state.now,
            )
            .await?;
        }
        state.record_imported("AssignmentOverride", row.id);
        added = true;
    }
    let wiki = item["submission_types"] == "wiki_page" && state.conditional_release;
    let visible = ((added || wiki) && item.get("only_visible_to_overrides").is_some())
        .then(|| is_truthy(item.get("only_visible_to_overrides")));
    match owner {
        Owner::Quiz(_) => {
            if let Some(value) = visible {
                sqlx::query("UPDATE quizzes SET only_visible_to_overrides=$2 WHERE id=$1")
                    .bind(id)
                    .bind(value)
                    .execute(pool)
                    .await?;
            }
        }
        Owner::Assignment(_) => {
            // AssignmentImporter saves once before importing overrides, then
            // applies visibility and the group category on the second save.
            let category = group_category(pool, state, item).await?;
            let result = sqlx::query(
                "UPDATE assignments SET only_visible_to_overrides=COALESCE($2,only_visible_to_overrides),
                group_category_id=COALESCE($3,group_category_id) WHERE id=$1 AND
                (($2 IS NOT NULL AND only_visible_to_overrides IS DISTINCT FROM $2)
                OR ($3 IS NOT NULL AND group_category_id IS DISTINCT FROM $3)
                )",
            )
            .bind(id).bind(visible).bind(category).execute(pool).await?;
            // A group-less page has no position to apply on the second save.
            if (added && !(wiki && state.wiki_page_no_group)) || result.rows_affected() > 0 {
                let attrs = av::load_attrs(pool, id)
                    .await
                    .map_err(|e| JobError::new(format!("{e:?}")))?;
                let mut leading = vec![];
                if added {
                    leading.push("updated_at");
                } else {
                    if category.is_some() {
                        leading.push("group_category_id");
                    }
                    leading.extend(super::ASSIGNMENT_SAVE_FIELDS);
                }
                av::insert_version_now(pool, id, &attrs.version_yaml(&leading), state.now).await?;
            }
        }
    }
    Ok(true)
}

async fn group_category(
    pool: &PgPool,
    state: &ImportState,
    a: &V,
) -> Result<Option<i64>, JobError> {
    if !is_truthy(a.get("has_group_category")) {
        return Ok(None);
    }
    let name = a["group_category"].as_str().unwrap_or("Project Groups");
    let fallback = if state.preserve_group_categories {
        name
    } else {
        "Project Groups"
    };
    let id: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM group_categories WHERE context_type='Course' AND context_id=$1
         AND deleted_at IS NULL AND NOT non_collaborative AND name IN ($2,$3)
         ORDER BY (name=$2) DESC,id LIMIT 1",
    )
    .bind(state.context_id)
    .bind(name)
    .bind(fallback)
    .fetch_optional(pool)
    .await?;
    if id.is_some() {
        return Ok(id);
    }
    let id:i64 = sqlx::query_scalar(
        "INSERT INTO group_categories(context_type,context_id,name,root_account_id,non_collaborative,created_at,updated_at)
         VALUES ('Course',$1,$2,$3,false,$4,$4) RETURNING id")
        .bind(state.context_id).bind(fallback).bind(state.root_account_id).bind(state.now).fetch_one(pool).await?;
    Ok(Some(id))
}
