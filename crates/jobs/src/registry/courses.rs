//! Course and course section PerformableMethod jobs.
use super::Call;
use crate::ruby::{RubyValue as R, yaml};
use crate::worker::{Env, JobError};
use canvas_db::{courses_rows, grade_calculator, gradebook_rows};
use chrono::{NaiveDate, TimeDelta};

pub(super) const TAGS: &[&str] = &[
    "Course#expire_pending_grade_publishing_statuses",
    "Course#remap_enrollment_roles",
    "Course#touch_content_if_public_visibility_changed",
    "Course#recompute_student_scores_without_send_later",
    "CourseSection#remove_from_gradebook_filters",
    "CourseSection.carry_over_course_favorites",
];

fn integer(value: &R) -> Result<i64, JobError> {
    match value {
        R::Int(id) => Ok(*id),
        R::Str(s) => s.parse().map_err(|_| JobError::new("Invalid ID")),
        _ => Err(JobError::new("Expected an ID")),
    }
}

fn option<'a>(value: Option<&'a R>, name: &str) -> Option<&'a R> {
    match value? {
        R::Hash(fields) | R::HashWithIndifferentAccess(fields) => {
            fields.iter().find_map(|(key, value)| {
                matches!(key, R::Symbol(k) | R::Str(k) if k == name).then_some(value)
            })
        }
        _ => None,
    }
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    if call.tag == "CourseSection.carry_over_course_favorites" {
        let [R::Array(users), R::Int(old), R::Int(new)] = call.args.as_slice() else {
            return Err(JobError::new("Expected user IDs and two course IDs"));
        };
        let users = users.iter().map(integer).collect::<Result<Vec<_>, _>>()?;
        let root: i64 =
            sqlx::query_scalar("SELECT root_account_id FROM public.courses WHERE id = $1")
                .bind(new)
                .fetch_optional(env.pool)
                .await?
                .ok_or_else(|| JobError::not_found("Course"))?;
        let favorites: Vec<i64> = sqlx::query_scalar(
            "SELECT user_id FROM public.favorites WHERE user_id = ANY($1)
                 AND context_type = 'Course' AND context_id = $2 ORDER BY id",
        )
        .bind(users)
        .bind(old)
        .fetch_all(env.pool)
        .await?;
        for user in favorites {
            canvas_db::dashboard_rows::create_or_find_favorite(
                env.pool,
                user,
                "Course",
                *new,
                root,
                env.now(),
            )
            .await?;
        }
        return Ok(());
    }
    let R::ActiveRecord { class, id } = &call.receiver else {
        return Err(JobError::new("Expected a course or section record"));
    };
    let id = *id;
    if class == "CourseSection" && call.method == "remove_from_gradebook_filters" {
        return clear_section_filter(env, id, call.shard_id.unwrap_or(0)).await;
    }
    if class != "Course" {
        return Err(JobError::new("Expected a course record"));
    }
    let mut tx = env.pool.begin().await?;
    let (name, root): (Option<String>, i64) =
        sqlx::query_as("SELECT name, root_account_id FROM public.courses WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| JobError::not_found("Course"))?;
    let now = env.now();
    match call.method.as_str() {
        "expire_pending_grade_publishing_statuses" => {
            let [R::Time(t)] = call.args.as_slice() else {
                return Err(JobError::new("Expected last_publish_attempt_at"));
            };
            let attempt = NaiveDate::from_ymd_opt(t.year, t.month.into(), t.day.into())
                .and_then(|date| {
                    date.and_hms_micro_opt(t.hour.into(), t.min.into(), t.sec.into(), t.nsec / 1000)
                })
                .and_then(|dt| dt.checked_sub_signed(TimeDelta::seconds(t.utc_offset.into())))
                .ok_or_else(|| JobError::new("Invalid last_publish_attempt_at"))?;
            sqlx::query(
                "UPDATE public.enrollments SET grade_publishing_status = 'error', grade_publishing_message = 'Timed out.'
                 WHERE course_id = $1 AND type = 'StudentEnrollment'
                   AND workflow_state NOT IN ('rejected', 'completed', 'deleted', 'inactive')
                   AND grade_publishing_status IN ('pending','publishing') AND last_publish_attempt_at = $2",
            )
            .bind(id).bind(attempt).execute(&mut *tx).await?;
        }
        "remap_enrollment_roles" => {
            let [R::Hash(roles)] = call.args.as_slice() else {
                return Err(JobError::new("Expected role map"));
            };
            for (old, new) in roles {
                sqlx::query(
                    "UPDATE public.enrollments SET role_id = $3, updated_at = $4
                     WHERE course_id = $1 AND workflow_state <> 'deleted' AND role_id = $2",
                )
                .bind(id)
                .bind(integer(old)?)
                .bind(integer(new)?)
                .bind(now)
                .execute(&mut *tx)
                .await?;
            }
        }
        "touch_content_if_public_visibility_changed" => {
            let changes = match call.args.as_slice() {
                [] => None,
                [v @ (R::Hash(_) | R::HashWithIndifferentAccess(_))] => Some(v),
                _ => return Err(JobError::new("Expected visibility changes")),
            };
            if matches!(changes, Some(R::Hash(h)) if !h.is_empty())
                && matches!(call.field("kwargs"), Some(R::Hash(h)) if !h.is_empty())
            {
                return Err(JobError::new("Only send one hash"));
            }
            if ["is_public", "is_public_to_auth_users"].iter().any(|key| {
                !matches!(
                    option(changes, key).or_else(|| call.keyword(key)),
                    None | Some(R::Nil | R::Bool(false))
                )
            }) {
                sqlx::query("SELECT id FROM public.courses WHERE id = $1 FOR UPDATE")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                let wiki = courses_rows::ensure_course_wiki_in_tx(
                    &mut tx,
                    id,
                    name.as_deref().unwrap_or(""),
                    root,
                    now,
                )
                .await?;
                courses_rows::touch_course_public_content(&mut tx, id, Some(wiki), now).await?;
            }
        }
        "recompute_student_scores_without_send_later" => {
            tx.commit().await?;
            let mut students = gradebook_rows::admin_visible_student_ids(env.pool, id).await?;
            match call.args.first() {
                None | Some(R::Nil) => {}
                Some(R::Array(ids)) if ids.is_empty() => {}
                Some(R::Array(ids)) => {
                    let selected = ids
                        .iter()
                        .map(integer)
                        .collect::<Result<std::collections::HashSet<_>, _>>()?;
                    students.retain(|s| selected.contains(s));
                }
                Some(value) => {
                    let selected = integer(value)?;
                    students.retain(|s| *s == selected);
                }
            }
            let get = |name| {
                call.keyword(name)
                    .or_else(|| option(call.args.get(1), name))
            };
            let opts = grade_calculator::RecomputeOptions {
                grading_period_id: get("grading_period_id")
                    .filter(|v| **v != R::Nil)
                    .map(integer)
                    .transpose()?,
                update_all_grading_period_scores: !matches!(
                    get("update_all_grading_period_scores"),
                    Some(R::Bool(false) | R::Nil)
                ),
                ..Default::default()
            };
            grade_calculator::recompute_final_score(env.pool, &students, id, now, opts).await?;
            return Ok(());
        }
        _ => return Err(JobError::new(format!("Unregistered job: {}", call.tag))),
    }
    tx.commit().await?;
    Ok(())
}

fn clear_filter(value: &mut yaml::Value, section: &str) -> bool {
    use yaml::Value as V;
    fn entry<'a>(v: &'a mut V, key: &str) -> Option<&'a mut V> {
        let (V::Hash(entries) | V::HashWithIndifferentAccess(entries)) = v else {
            return None;
        };
        entries
            .iter_mut()
            .find_map(|(k, v)| matches!(k, V::Str(s) if s == key).then_some(v))
    }
    let Some(id) = entry(value, "filter_rows_by").and_then(|row| entry(row, "section_id")) else {
        return false;
    };
    if !matches!(id, V::Str(s) if s == section) {
        return false;
    }
    *id = V::Nil;
    true
}

async fn clear_section_filter(env: &Env<'_>, section: i64, shard: i64) -> Result<(), JobError> {
    let course: i64 =
        sqlx::query_scalar("SELECT course_id FROM public.course_sections WHERE id = $1")
            .bind(section)
            .fetch_optional(env.pool)
            .await?
            .ok_or_else(|| JobError::not_found("CourseSection"))?;
    let sub_key = (shard * canvas_core::id::IDS_PER_SHARD + course).to_string();
    let mut last = 0_i64;
    let section = section.to_string();
    loop {
        let mut tx = env.pool.begin().await?;
        let rows: Vec<(i64, String)> = sqlx::query_as(
            "SELECT id, value FROM public.user_preference_values
             WHERE key = 'gradebook_settings' AND sub_key = $1 AND id > $2 ORDER BY id LIMIT 1000 FOR UPDATE",
        )
        .bind(&sub_key).bind(last).fetch_all(&mut *tx).await?;
        let done = rows.len() < 1000;
        for (id, raw) in rows {
            last = id;
            let mut value = yaml::decode(&raw).map_err(|e| JobError::new(e.ruby_message()))?;
            if clear_filter(&mut value, &section) {
                sqlx::query("UPDATE public.user_preference_values SET value = $2 WHERE id = $1")
                    .bind(id)
                    .bind(yaml::encode(&value))
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        if done {
            return Ok(());
        }
    }
}

pub(super) async fn on_permanent_failure(
    _: &Env<'_>,
    _: &Call,
    _: &JobError,
) -> Result<(), sqlx::Error> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_filter_only_clears_matching_string_ids() {
        for (input, changed) in [
            ("'42'", true),
            ("42", false),
            ("'43'", false),
            ("null", false),
        ] {
            let mut value = yaml::decode(&format!(
                "---\nfilter_rows_by:\n  section_id: {input}\n  group_id: 3\n"
            ))
            .unwrap();
            let before = value.clone();
            assert_eq!(clear_filter(&mut value, "42"), changed);
            if changed {
                let filters = value.get("filter_rows_by").unwrap();
                assert_eq!(filters.get("section_id"), Some(&yaml::Value::Nil));
                assert_eq!(filters.get("group_id"), Some(&yaml::Value::Int(3)));
            } else {
                assert_eq!(value, before);
            }
        }
    }
}

#[cfg(test)]
use crate::queue;
#[cfg(test)]
const EXPECTED_TABLES: usize = 16;
#[cfg(test)]
#[path = "../../../../scripts/jobs-courses/compare.rs"]
mod parity;
