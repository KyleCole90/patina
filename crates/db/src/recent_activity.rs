//! `Enrollment::RecentActivity` (`app/models/enrollment/recent_activity.rb`)
//! and the course-context enrollment lookup from `ApplicationController#get_context`.

use canvas_core::id::GlobalId;
use chrono::{NaiveDateTime, TimeDelta, Timelike};
use sqlx::{FromRow, PgPool};

use crate::settings;

/// Default `enrollment_last_activity_at_threshold` (`2.minutes`).
pub const DEFAULT_LAST_THRESHOLD_SECS: i64 = 120;
/// Default `enrollment_total_activity_time_threshold` (`10.minutes`).
pub const DEFAULT_TOTAL_THRESHOLD_SECS: i64 = 600;

/// `@context_enrollment` loaded in `ApplicationController#get_context` when
/// `@context` is a `Course`.
#[derive(Clone, Debug, PartialEq, Eq, FromRow)]
pub struct ContextEnrollment {
    pub id: i64,
    pub course_id: i64,
    pub user_id: i64,
    pub last_activity_at: Option<NaiveDateTime>,
}

/// Resolves `params[:course_id]` against `Course.active` (`workflow_state <> 'deleted'`)
/// following `Api::SIS_MAPPINGS["courses"]`.
pub async fn resolve_active_course_id(
    pool: &PgPool,
    raw: &str,
    root_account_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    if let Some(gid) = GlobalId::parse(s) {
        let Some(id) = crate::shards::relative_id(pool, gid.0).await? else {
            return Ok(None);
        };
        return sqlx::query_scalar(
            "SELECT id FROM courses
             WHERE id = $1 AND workflow_state <> 'deleted'
             LIMIT 1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await;
    }
    let Some((col, val)) = parse_course_sis(s) else {
        return Ok(None);
    };
    let sql = match col {
        "sis_source_id" => {
            "SELECT id FROM courses
             WHERE sis_source_id = $1 AND root_account_id = $2 AND workflow_state <> 'deleted'
             LIMIT 1"
        }
        "integration_id" => {
            "SELECT id FROM courses
             WHERE integration_id = $1 AND root_account_id = $2 AND workflow_state <> 'deleted'
             LIMIT 1"
        }
        "lti_context_id" => {
            "SELECT id FROM courses
             WHERE lti_context_id = $1 AND root_account_id = $2 AND workflow_state <> 'deleted'
             LIMIT 1"
        }
        "uuid" => {
            "SELECT id FROM courses
             WHERE uuid = $1 AND root_account_id = $2 AND workflow_state <> 'deleted'
             LIMIT 1"
        }
        _ => return Ok(None),
    };
    sqlx::query_scalar(sql)
        .bind(val)
        .bind(root_account_id)
        .fetch_optional(pool)
        .await
}

/// Resolves `params[:section_id]` (`get_course_from_section` + `get_context` on `Course.active`).
pub async fn resolve_section_active_course_id(
    pool: &PgPool,
    raw: &str,
    root_account_id: i64,
) -> Result<Option<i64>, sqlx::Error> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    if let Some(gid) = GlobalId::parse(s) {
        let Some(id) = crate::shards::relative_id(pool, gid.0).await? else {
            return Ok(None);
        };
        return sqlx::query_scalar(
            "SELECT c.id
             FROM course_sections cs
             INNER JOIN courses c ON c.id = cs.course_id
             WHERE cs.id = $1 AND c.workflow_state <> 'deleted'
             LIMIT 1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await;
    }
    let Some((col, val)) = parse_section_sis(s) else {
        return Ok(None);
    };
    let sql = match col {
        "sis_source_id" => {
            "SELECT c.id
             FROM course_sections cs
             INNER JOIN courses c ON c.id = cs.course_id
             WHERE cs.sis_source_id = $1 AND cs.root_account_id = $2
               AND c.workflow_state <> 'deleted'
             LIMIT 1"
        }
        "integration_id" => {
            "SELECT c.id
             FROM course_sections cs
             INNER JOIN courses c ON c.id = cs.course_id
             WHERE cs.integration_id = $1 AND cs.root_account_id = $2
               AND c.workflow_state <> 'deleted'
             LIMIT 1"
        }
        _ => return Ok(None),
    };
    sqlx::query_scalar(sql)
        .bind(val)
        .bind(root_account_id)
        .fetch_optional(pool)
        .await
}

/// `@context.enrollments.where(user_id: @current_user).joins(:enrollment_state)
///   .order(Enrollment.state_by_date_rank_sql, Enrollment.type_rank_sql).first`
///
/// `Course#enrollments` scopes out `workflow_state = 'deleted'`.
pub async fn find_context_enrollment(
    pool: &PgPool,
    course_id: i64,
    user_id: i64,
) -> Result<Option<ContextEnrollment>, sqlx::Error> {
    sqlx::query_as(
        "SELECT e.id, e.course_id, e.user_id, e.last_activity_at
         FROM enrollments e
         INNER JOIN enrollment_states es ON es.enrollment_id = e.id
         WHERE e.course_id = $1
           AND e.user_id = $2
           AND e.workflow_state <> 'deleted'
         ORDER BY
           CASE
             WHEN es.restricted_access THEN 3
             WHEN es.state = 'active' THEN 0
             WHEN es.state IN ('invited', 'creation_pending', 'pending_active', 'pending_invited') THEN 1
             WHEN es.state = 'completed' THEN 2
             WHEN es.state = 'inactive' THEN 3
             WHEN es.state = 'rejected' THEN 4
             WHEN es.state = 'deleted' THEN 5
             ELSE 6
           END,
           CASE e.type
             WHEN 'TeacherEnrollment' THEN 0
             WHEN 'TaEnrollment' THEN 1
             WHEN 'DesignerEnrollment' THEN 2
             WHEN 'StudentEnrollment' THEN 3
             WHEN 'StudentViewEnrollment' THEN 4
             WHEN 'ObserverEnrollment' THEN 5
             ELSE 6
           END
         LIMIT 1",
    )
    .bind(course_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
}

/// `Enrollment::RecentActivity#record!(as_of)`.
///
/// Returns `Ok(true)` if the update query ran, `Ok(false)` if skipped by the throttle.
pub async fn record(
    pool: &PgPool,
    enrollment: &ContextEnrollment,
    as_of: NaiveDateTime,
) -> Result<bool, sqlx::Error> {
    let as_of = truncate_micros(as_of);
    let last_threshold = read_threshold(
        pool,
        "enrollment_last_activity_at_threshold",
        DEFAULT_LAST_THRESHOLD_SECS,
    )
    .await?;
    let total_threshold = read_threshold(
        pool,
        "enrollment_total_activity_time_threshold",
        DEFAULT_TOTAL_THRESHOLD_SECS,
    )
    .await?;

    let decision = decide(enrollment.last_activity_at, as_of, last_threshold, total_threshold);
    let Some(action) = decision else {
        return Ok(false);
    };
    let cutoff = as_of - TimeDelta::seconds(last_threshold);

    match action {
        UpdateAction::LastOnly => {
            // `Enrollment::RecentActivity#all_enrollments_scope` runs on `Shard.current` (login shard).
            { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query(
                "UPDATE enrollments
                 SET last_activity_at = $1
                 WHERE id IN (
                   SELECT id FROM enrollments
                   WHERE course_id = $2
                     AND user_id = $3
                     AND (last_activity_at IS NULL OR last_activity_at < $4)
                   ORDER BY id
                   FOR NO KEY UPDATE
                 )",
            )
            .bind(as_of)
            .bind(enrollment.course_id)
            .bind(enrollment.user_id)
            .bind(cutoff)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        }
        UpdateAction::IncrementTotal { elapsed_secs } => {
            let max_total: i64 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(total_activity_time), 0)::bigint
                 FROM enrollments
                 WHERE course_id = $1 AND user_id = $2",
            )
            .bind(enrollment.course_id)
            .bind(enrollment.user_id)
            .fetch_one(pool)
            .await?;
            let new_total = max_total
                .saturating_add(elapsed_secs)
                .clamp(i32::MIN as i64, i32::MAX as i64) as i32;

            { let mut scope = crate::shards::WriteScope::for_parent(pool, 0).await?; let __r = sqlx::query(
                "UPDATE enrollments
                 SET last_activity_at = $1, total_activity_time = $2
                 WHERE id IN (
                   SELECT id FROM enrollments
                   WHERE course_id = $3
                     AND user_id = $4
                     AND (last_activity_at IS NULL OR last_activity_at < $5)
                   ORDER BY id
                   FOR NO KEY UPDATE
                 )",
            )
            .bind(as_of)
            .bind(new_total)
            .bind(enrollment.course_id)
            .bind(enrollment.user_id)
            .bind(cutoff)
            .execute(&mut *scope.tx)
            .await?; scope.tx.commit().await?; __r };
        }
    }
    Ok(true)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UpdateAction {
    LastOnly,
    IncrementTotal { elapsed_secs: i64 },
}

fn decide(
    last_activity_at: Option<NaiveDateTime>,
    as_of: NaiveDateTime,
    last_threshold_secs: i64,
    total_threshold_secs: i64,
) -> Option<UpdateAction> {
    let last_thresh = TimeDelta::seconds(last_threshold_secs);
    let total_thresh = TimeDelta::seconds(total_threshold_secs);
    let Some(last) = last_activity_at else {
        return Some(UpdateAction::LastOnly);
    };
    let delta = as_of - last;
    if delta < last_thresh {
        return None;
    }
    if delta < total_thresh {
        Some(UpdateAction::IncrementTotal {
            elapsed_secs: delta.num_seconds(),
        })
    } else {
        Some(UpdateAction::LastOnly)
    }
}

async fn read_threshold(
    pool: &PgPool,
    name: &str,
    default: i64,
) -> Result<i64, sqlx::Error> {
    Ok(match settings::get(pool, name).await? {
        Some(v) => ruby_to_i(&v),
        None => default,
    })
}

/// Truncates sub-microsecond nanoseconds to match Postgres `timestamp without time zone`
/// and Ruby `Time#usec`.
fn truncate_micros(t: NaiveDateTime) -> NaiveDateTime {
    let nanos = (t.nanosecond() / 1_000) * 1_000;
    t.with_nanosecond(nanos).unwrap_or(t)
}

/// Ruby `String#to_i`: strips leading whitespace, optional `+`/`-`, reads decimal
/// digits, returns `0` when no leading integer is present.
pub fn ruby_to_i(s: &str) -> i64 {
    let bytes = s.trim_start().as_bytes();
    if bytes.is_empty() {
        return 0;
    }
    let (neg, rest) = match bytes[0] {
        b'-' => (true, &bytes[1..]),
        b'+' => (false, &bytes[1..]),
        _ => (false, bytes),
    };
    let end = rest
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if end == 0 {
        return 0;
    }
    let digits = std::str::from_utf8(&rest[..end]).unwrap_or("0");
    let parsed = digits.parse::<i64>().unwrap_or(i64::MAX);
    if neg {
        parsed.saturating_neg()
    } else {
        parsed
    }
}

fn parse_course_sis(s: &str) -> Option<(&'static str, String)> {
    if let Some(rest) = s.strip_prefix("hex:") {
        let (prefix, hex) = rest.split_once(':')?;
        let col = match prefix {
            "sis_course_id" => "sis_source_id",
            "sis_integration_id" => "integration_id",
            "lti_context_id" => "lti_context_id",
            _ => return None,
        };
        return decode_hex_utf8(hex).map(|v| (col, v));
    }
    if let Some(val) = s.strip_prefix("uuid:") {
        return (val.len() >= 36).then(|| ("uuid", val.to_string()));
    }
    let (prefix, val) = s.split_once(':')?;
    if val.is_empty() {
        return None;
    }
    let col = match prefix {
        "sis_course_id" => "sis_source_id",
        "sis_integration_id" => "integration_id",
        "lti_context_id" => "lti_context_id",
        _ => return None,
    };
    Some((col, val.to_string()))
}

fn parse_section_sis(s: &str) -> Option<(&'static str, String)> {
    if let Some(rest) = s.strip_prefix("hex:") {
        let (prefix, hex) = rest.split_once(':')?;
        let col = match prefix {
            "sis_section_id" => "sis_source_id",
            "sis_integration_id" => "integration_id",
            _ => return None,
        };
        return decode_hex_utf8(hex).map(|v| (col, v));
    }
    let (prefix, val) = s.split_once(':')?;
    if val.is_empty() {
        return None;
    }
    let col = match prefix {
        "sis_section_id" => "sis_source_id",
        "sis_integration_id" => "integration_id",
        _ => return None,
    };
    Some((col, val.to_string()))
}

fn decode_hex_utf8(hex: &str) -> Option<String> {
    if hex.is_empty() || hex.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for pair in hex.as_bytes().chunks_exact(2) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn ts(h: u32, m: u32, s: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 11, 24)
            .unwrap()
            .and_hms_opt(h, m, s)
            .unwrap()
    }

    #[test]
    fn decide_matches_rails_thresholds() {
        // First access: last_activity_at is NULL -> sets last_activity_at only
        assert_eq!(decide(None, ts(10, 0, 0), 120, 600), Some(UpdateAction::LastOnly));
        // Within last_threshold (1m < 2m) -> throttled
        assert_eq!(decide(Some(ts(10, 0, 0)), ts(10, 1, 0), 120, 600), None);
        // 119s < 120s -> throttled
        assert_eq!(decide(Some(ts(10, 0, 0)), ts(10, 1, 59), 120, 600), None);
        // Exactly at last_threshold (2m) and < 10m -> increment by 120s
        assert_eq!(
            decide(Some(ts(10, 0, 0)), ts(10, 2, 0), 120, 600),
            Some(UpdateAction::IncrementTotal { elapsed_secs: 120 })
        );
        // Between 2m and 10m (3m) -> increment by 180s
        assert_eq!(
            decide(Some(ts(10, 0, 0)), ts(10, 3, 0), 120, 600),
            Some(UpdateAction::IncrementTotal { elapsed_secs: 180 })
        );
        // Exactly at total_threshold (10m) -> LastOnly (strict `< total_threshold`)
        assert_eq!(
            decide(Some(ts(10, 0, 0)), ts(10, 10, 0), 120, 600),
            Some(UpdateAction::LastOnly)
        );
        // Past total_threshold (30m) -> LastOnly
        assert_eq!(
            decide(Some(ts(10, 0, 0)), ts(10, 30, 0), 120, 600),
            Some(UpdateAction::LastOnly)
        );
    }

    #[test]
    fn ruby_to_i_parses_like_ruby() {
        assert_eq!(ruby_to_i("120"), 120);
        assert_eq!(ruby_to_i("  600  "), 600);
        assert_eq!(ruby_to_i("0"), 0);
        assert_eq!(ruby_to_i("-5"), -5);
        assert_eq!(ruby_to_i("30s"), 30);
        assert_eq!(ruby_to_i(""), 0);
        assert_eq!(ruby_to_i("abc"), 0);
    }

    #[test]
    fn sis_course_and_section_parsing() {
        assert_eq!(
            parse_course_sis("sis_course_id:CS101"),
            Some(("sis_source_id", "CS101".into()))
        );
        assert_eq!(
            parse_course_sis("hex:sis_course_id:4353313031"),
            Some(("sis_source_id", "CS101".into()))
        );
        assert_eq!(
            parse_course_sis("sis_integration_id:INT-1"),
            Some(("integration_id", "INT-1".into()))
        );
        assert_eq!(
            parse_course_sis("lti_context_id:ctx-1"),
            Some(("lti_context_id", "ctx-1".into()))
        );
        assert_eq!(
            parse_section_sis("sis_section_id:SEC-A"),
            Some(("sis_source_id", "SEC-A".into()))
        );
        assert_eq!(parse_course_sis("sis_course_id:"), None);
        assert_eq!(parse_course_sis("unknown:123"), None);
    }
}
