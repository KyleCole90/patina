//! The part of `routes::courses::w16_b2` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/courses/w16_b2.rs.

#[path = "grade_export.rs"]
pub mod grade_export;
use canvas_db::courses_rows as cdb;
use crate::api::Fallback;

pub async fn account_offline_web_export_enabled(
    pool: &canvas_db::PgPool,
    account_id: i64,
) -> Result<bool, Fallback> {
    let chain = canvas_db::files_store::account_chain(pool, account_id).await?;
    let mut found = false;
    for acc in chain.iter().rev() {
        let s = canvas_policy::facts::Settings::parse(acc.settings.as_deref());
        if let Some((val, locked)) = s.inheritable("enable_offline_web_export") {
            if locked {
                return Ok(val);
            }
            found = val;
        }
    }
    Ok(found)
}

/// `WebZipExportHelper#course_allow_web_export_download?`'s two halves:
/// `@context.account.enable_offline_web_export?` and the course's own
/// setting, which defaults to the account's.
pub async fn offline_web_export_enabled(
    pool: &canvas_db::PgPool,
    course_id: i64,
    account_id: i64,
) -> Result<(bool, bool), Fallback> {
    let acct_enabled = account_offline_web_export_enabled(pool, account_id).await?;
    let course_full = cdb::course_by_id(pool, course_id)
        .await?
        .ok_or(Fallback::NOT_FOUND)?;
    let cset = canvas_policy::facts::Settings::parse(course_full.settings.as_deref());
    let course_enabled = if cset.get("enable_offline_web_export").is_some() {
        cset.truthy("enable_offline_web_export")
    } else {
        acct_enabled
    };
    Ok((acct_enabled, course_enabled))
}
