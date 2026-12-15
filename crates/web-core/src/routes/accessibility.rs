//! The part of `routes::accessibility` other areas use; the rest is in
//! rust/crates/web-modules/src/routes/accessibility.rs.



/// The `SystemStackError` Ruby's checker raises past its walk depth, which
/// `HtmlChecker` does not rescue; the scan row Rails saved first stays.
pub fn check_raised(u: canvas_a11y::Unsupported) -> Fallback {
    // write-safety: Rails' 500 page, never a proxy (callers commit first)
    Fallback::raised("SystemStackError", u.0.to_string())
}

/// `ResourceScannerService#scan_resource` rescues the insert of a path
/// exceeding the varchar limit. It has already removed rescannable issues
/// and checked the course limit, but the bulk create rolls back as a unit.
pub async fn path_error(
    pool: &canvas_db::PgPool,
    course: i64,
    scan: i64,
    issues: &[canvas_a11y::Issue],
    now: NaiveDateTime,
) -> Result<Option<String>, Fallback> {
    use canvas_core::yaml::{self, Value as Y};
    if !issues.iter().any(|i| i.path.chars().count() > 1024) {
        return Ok(None);
    }
    let (name, _) = canvas_db::notify_store::course_names(pool, course).await?;
    let cause = "ERROR:  value too long for type character varying(1024)\n";
    let message = format!("PG::StringDataRightTruncation: {cause} caused by {cause}");
    let data = yaml::encode(&Y::Hash(vec![
        (Y::Str("progress_id".into()), Y::Int(scan)),
        (Y::Str("course_id".into()), Y::Int(course)),
        (Y::Str("course_name".into()), Y::Str(name)),
        (Y::Str("exception_message".into()), Y::Str(message.clone())),
        (Y::Str("hostname".into()), Y::Str(api::error_report::hostname())),
        (Y::Str("pid".into()), Y::Int(std::process::id().into())),
    ]));
    let id = canvas_db::auth_error_reports::insert_captured(
        pool, "resource_accessibility_scan", &message, &api::error_report::unknown_email(), None, &data, now,
    ).await?;
    Ok(Some(id.to_string()))
}
use chrono::NaiveDateTime;
use serde_json::Value;
use crate::api;
use crate::api::Fallback;
