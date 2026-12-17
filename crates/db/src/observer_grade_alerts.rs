//! `Submission#create_alert` / `#create_alert_on_post` (`create_assignment_grade_alerts`):
//! an `ObserverAlert` for each observer whose grade threshold the new score passed.
//!
//! The alert's title is translated in the request's locale, so a grading write
//! pushes a [`GradeAlert`] event (`module_events`) and the web layer inserts it.

use chrono::NaiveDateTime;
use sqlx::PgPool;

/// One submission's `create_assignment_grade_alerts(prev_percentage, percentage)`.
#[derive(Clone, Debug)]
pub struct GradeAlert {
    pub student_id: i64,
    pub assignment_id: i64,
    /// `Assignment` or `SubAssignment` (the alert's polymorphic context)
    pub context_type: &'static str,
    pub course_id: i64,
    /// `submission.grade`, interpolated into the title
    pub grade: Option<String>,
    /// `action_date`; `nil` fails validation and Rails logs and skips it
    pub graded_at: Option<crate::civil_date::WideTime>,
    pub prev_percentage: Option<f64>,
    pub percentage: Option<f64>,
}

/// `Submission#create_alert`: the alert a save with a new score owes, if any.
#[allow(clippy::too_many_arguments)]
pub fn on_save(
    student_id: i64,
    assignment_id: i64,
    context_type: &'static str,
    course_id: i64,
    points_possible: Option<f64>,
    grader_id: Option<i64>,
    prev_score: Option<f64>,
    score: Option<f64>,
    grade: Option<&str>,
    graded_at: Option<crate::civil_date::WideTime>,
    hide_grade_from_student: bool,
) -> Option<GradeAlert> {
    // `saved_change_to_score? && grader_id && !autograded? && points_possible > 0`
    let pp = points_possible.filter(|p| *p > 0.0)?;
    if prev_score == score || grader_id.is_none_or(|g| g < 0) || hide_grade_from_student {
        return None;
    }
    Some(GradeAlert {
        student_id,
        assignment_id,
        context_type,
        course_id,
        grade: grade.map(str::to_string),
        graded_at,
        prev_percentage: prev_score.map(|s| s / pp * 100.0),
        percentage: score.map(|s| s / pp * 100.0),
    })
}

/// `String#to_i`: optional leading whitespace and sign, then digits (single
/// underscores between them); 0 when there are none.
fn ruby_to_i(s: Option<&str>) -> i64 {
    let s = s.unwrap_or("").trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let (neg, rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let b = rest.as_bytes();
    let mut n: i64 = 0;
    for (i, &c) in b.iter().enumerate() {
        if c.is_ascii_digit() {
            n = n.saturating_mul(10).saturating_add(i64::from(c - b'0'));
        } else if c == b'_' && i > 0 && b[i - 1].is_ascii_digit() && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            continue;
        } else {
            break;
        }
    }
    if neg { -n } else { n }
}

/// `ObserverAlertThreshold#did_pass_threshold`.
fn did_pass_threshold(alert_type: &str, threshold: Option<&str>, prev: Option<f64>, new: Option<f64>) -> bool {
    let t = ruby_to_i(threshold) as f64;
    let Some(new) = new else { return false };
    if alert_type.contains("high") {
        prev.is_none_or(|p| p < t) && new > t
    } else if alert_type.contains("low") {
        prev.is_none_or(|p| p > t) && new < t
    } else {
        false
    }
}

/// The thresholds `create_assignment_grade_alerts` reads, in the heap order
/// Rails reads them (no ORDER BY), that the new score passed.
pub async fn passed_thresholds(pool: &PgPool, alert: &GradeAlert) -> Result<Vec<(i64, i64, String)>, sqlx::Error> {
    let rows: Vec<(i64, i64, String, Option<String>)> = sqlx::query_as(
        "SELECT id, observer_id, alert_type, threshold FROM public.observer_alert_thresholds
         WHERE workflow_state <> 'deleted' AND user_id = $1
           AND alert_type IN ('assignment_grade_high', 'assignment_grade_low')",
    )
    .bind(alert.student_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter(|(_, _, ty, t)| did_pass_threshold(ty, t.as_deref(), alert.prev_percentage, alert.percentage))
        .map(|(id, observer, ty, _)| (id, observer, ty))
        .collect())
}

/// The assignment's title and its course's `course_code`, `locale` and `account_id`.
pub async fn names(pool: &PgPool, assignment_id: i64) -> Result<Option<(String, String, Option<String>, i64)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT COALESCE(a.title, ''), COALESCE(c.course_code, ''), c.locale, c.account_id
         FROM public.assignments a JOIN public.courses c ON c.id = a.context_id
         WHERE a.id = $1",
    )
    .bind(assignment_id)
    .fetch_optional(pool)
    .await
}

/// The rest of `create_assignment_grade_alerts` for one passed threshold:
/// `observer.observer_enrollments.active.where(course_id:, associated_user:)`,
/// then `ObserverAlert.create!`. A `nil` `graded_at` fails `action_date`'s
/// presence validation, which Rails rescues and logs.
pub async fn create(
    pool: &PgPool,
    alert: &GradeAlert,
    threshold: (i64, i64, &str),
    title: &str,
    now: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let (threshold_id, observer_id, alert_type) = threshold;
    let observing: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM public.enrollments
         WHERE user_id = $1 AND type = 'ObserverEnrollment' AND workflow_state <> 'deleted'
           AND course_id = $2 AND associated_user_id = $3)",
    )
    .bind(observer_id)
    .bind(alert.course_id)
    .bind(alert.student_id)
    .fetch_one(pool)
    .await?;
    let Some(action_date) = alert.graded_at.filter(|_| observing) else {
        return Ok(false);
    };
    { let mut scope = crate::shards::WriteScope::for_parent(pool, alert.student_id).await?; let __r = sqlx::query(
        "INSERT INTO observer_alerts
           (observer_alert_threshold_id, context_type, context_id, alert_type, workflow_state,
            action_date, title, created_at, updated_at, user_id, observer_id)
         VALUES ($1, $2, $3, $4, 'unread', $5::text::timestamp, $6, $7, $7, $8, $9)",
    )
    .bind(threshold_id)
    .bind(alert.context_type)
    .bind(scope.stored(alert.assignment_id)?)
    .bind(alert_type)
    .bind(action_date.pg_literal())
    .bind(title)
    .bind(now)
    .bind(scope.stored(alert.student_id)?)
    .bind(observer_id)
    .execute(&mut *scope.tx)
    .await?; scope.tx.commit().await?; __r };
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_i_like_ruby() {
        assert_eq!(ruby_to_i(Some("50")), 50);
        assert_eq!(ruby_to_i(Some(" 7.9x")), 7);
        assert_eq!(ruby_to_i(Some("1_000")), 1000);
        assert_eq!(ruby_to_i(Some("-3")), -3);
        assert_eq!(ruby_to_i(Some("abc")), 0);
        assert_eq!(ruby_to_i(None), 0);
    }

    #[test]
    fn thresholds() {
        assert!(did_pass_threshold("assignment_grade_high", Some("80"), None, Some(90.0)));
        assert!(!did_pass_threshold("assignment_grade_high", Some("80"), Some(85.0), Some(90.0)));
        assert!(did_pass_threshold("assignment_grade_low", Some("50"), Some(60.0), Some(40.0)));
        assert!(!did_pass_threshold("assignment_grade_low", Some("50"), None, None));
    }
}
