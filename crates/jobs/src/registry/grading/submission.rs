use super::{Call, Env, JobError, R};
use canvas_db::{submission_callbacks as callbacks, submissions_grading::load_submission_by_id};

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match (&call.receiver, call.args.as_slice()) {
        (R::ActiveRecord { class, id }, []) if class == "Submission" => {
            if !save_count(env, *id, false).await? {
                return Err(JobError::not_found(class));
            }
        }
        (
            R::ActiveRecord { class, id },
            [
                R::ActiveRecord {
                    class: asset,
                    id: assignment,
                },
            ],
        ) if class == "Course" && asset == "Assignment" => {
            let found: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM public.courses WHERE id = $1)
                AND EXISTS(SELECT FROM public.assignments WHERE id = $2)",
            )
            .bind(id)
            .bind(assignment)
            .fetch_one(env.pool)
            .await?;
            if !found {
                return Err(JobError::not_found("Course or Assignment"));
            }
            sqlx::query(
                "DELETE FROM public.ignores WHERE asset_type = 'Assignment' AND asset_id = $1
                        AND purpose = 'grading' AND permanent = FALSE",
            )
            .bind(assignment)
            .execute(env.pool)
            .await?;
        }
        _ => return Err(JobError::new("Invalid submission job")),
    }
    Ok(())
}

// Split before removing tags. A break separates words, an inline tag doesn't.
fn word_count(body: &str) -> i32 {
    let mut rest = body;
    let mut segment = String::new();
    while let Some((before, after)) = rest.split_once("<br") {
        segment.push_str(before);
        let end = after.trim_start_matches([' ', '\t', '\r', '\n', '\x0c', '\x0b']);
        if let Some(next) = end.strip_prefix("/>").or_else(|| end.strip_prefix('>')) {
            segment.push('\n');
            rest = next;
        } else {
            segment.push_str("<br");
            rest = after;
        }
    }
    segment.push_str(rest);
    canvas_a11y::sanitize::strip_tags(&segment)
        .split(|ch: char| {
            !(ch.is_ascii_alphanumeric()
                || matches!(ch, '_' | '’' | '\'' | '-' | '\u{c0}'..='\u{1fff}'))
        })
        .filter(|s| !s.is_empty())
        .count() as i32
}

pub(super) async fn save_count(env: &Env<'_>, id: i64, zero: bool) -> Result<bool, sqlx::Error> {
    let Some(sub) = load_submission_by_id(env.pool, id).await? else {
        return Ok(false);
    };
    let count = if zero {
        0
    } else {
        sub.body.as_deref().map_or(0, word_count)
    };
    let now = env.now();
    let was_missing = sub.submission_type.is_some() && sub.submitted_at.is_none();
    let attempt = if sub.submission_type.is_some() {
        Some((sub.attempt.unwrap_or(0) + i32::from(was_missing)).max(1))
    } else {
        sub.attempt
    };
    let changed = sub.body_word_count != Some(count) || was_missing || attempt != sub.attempt;
    if changed {
        sqlx::query("UPDATE public.submissions SET body_word_count = $2, updated_at = $3, attempt = $4,
                     submitted_at = CASE WHEN $5 THEN updated_at ELSE submitted_at END WHERE id = $1")
            .bind(id).bind(count).bind(now).bind(attempt).bind(was_missing).execute(env.pool).await?;
    }
    let changes = callbacks::SavedChanges {
        body_changed: false,
        attempt_changed: attempt != sub.attempt,
        suspend_assignment_callbacks: false,
        skip_update_assignment: false,
    };
    let Some(saved) = load_submission_by_id(env.pool, id).await? else {
        return Ok(false);
    };
    callbacks::touch_user(env.pool, saved.user_id, now).await?;
    callbacks::enqueue_after_save_jobs(
        env.pool,
        &saved,
        saved.course_id,
        saved.root_account_id.unwrap_or_default(),
        &changes,
        now,
    )
    .await?;
    let leading = &["body_word_count", "workflow_state", "grade"];
    callbacks::send_to_stream(env.pool, &saved, leading, now).await?;
    if changed {
        canvas_db::submissions_grading::refresh_current_submission_version(env.pool, id, leading).await?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::word_count;
    #[test]
    fn submission_words_follow_tinymce_ranges_and_rails_sanitization() {
        assert_eq!(word_count("foo<span>bar</span><br />baz"), 2);
        assert_eq!(
            word_count(
                "<p>one two-three</p><br/>café &amp; 冬 <b>four</b> &#39;five <script>h</script>"
            ),
            6
        );
        assert_eq!(word_count("a&lt;b&gt;c"), 5);
    }
}

/// Course#refresh_content_participation_counts refreshes existing counters only.
pub(super) async fn refresh_counts(env: &Env<'_>, course: i64) -> Result<(), JobError> {
    let rows: Vec<(i64, i64, String)> = sqlx::query_as(
        "SELECT id, user_id, content_type FROM public.content_participation_counts
         WHERE context_type='Course' AND context_id=$1",
    )
    .bind(course)
    .fetch_all(env.pool)
    .await?;
    for (id, user, kind) in rows {
        let unread = if kind == "Submission" {
            canvas_db::submissions_rows::compute_unread_submission_count(env.pool, course, user).await?
        } else {
            0
        };
        sqlx::query(
            "UPDATE public.content_participation_counts SET unread_count=$2, updated_at=$3
             WHERE id=$1 AND unread_count IS DISTINCT FROM $2",
        )
        .bind(id)
        .bind(unread)
        .bind(env.now())
        .execute(env.pool)
        .await?;
    }
    Ok(())
}
