//! simply_versioned rows for `Quizzes::Quiz` (`versioned_associations:
//! [:attachment_associations]`, no `keep`): every save that changes more than
//! `updated_at` writes `attributes.to_yaml` as the next version.
//!
//! A caller takes a [`snapshot`] before it writes (a row this can't version
//! errors there, before anything is written) and calls [`after_save`] once
//! the row is saved.

use chrono::NaiveDateTime;
use sqlx::PgPool;

use crate::assignment_versions::{self as av, RowAttrs, VersionError};

fn error(e: VersionError) -> sqlx::Error {
    match e {
        VersionError::Db(e) => e,
        VersionError::Unsupported(r) => sqlx::Error::Protocol(r.into()),
    }
}

/// The quiz's attributes as a save would version them.
pub async fn snapshot(pool: &PgPool, quiz_id: i64) -> Result<RowAttrs, sqlx::Error> {
    av::load_table_attrs(pool, "quizzes", quiz_id).await.map_err(error)
}

/// `set_defaults`' `self.last_assignment_id = assignment_id_was if
/// assignment_id_was`, which every save of a loaded quiz runs.
pub async fn set_last_assignment_id(pool: &PgPool, before: &RowAttrs) -> Result<(), sqlx::Error> {
    let mut scope = crate::shards::WriteScope::for_parent(pool, before.id).await?;
    if let Some(canvas_core::yaml::Value::Int(was)) = before.get("assignment_id") {
        sqlx::query("UPDATE quizzes SET last_assignment_id = $2 WHERE id = $1")
            .bind(scope.stored(before.id)?)
            .bind(*was)
            .execute(&mut *scope.tx)
            .await?;
    }
    scope.tx.commit().await?;
    Ok(())
}

/// Finish a save: `set_defaults`' `last_assignment_id`, then version the
/// quiz if the save changed it (`before` is `None` for a new record).
/// Returns the saved attributes, the next save's `before`.
pub async fn after_save(
    pool: &PgPool,
    before: Option<&RowAttrs>,
    quiz_id: i64,
    now: NaiveDateTime,
) -> Result<RowAttrs, sqlx::Error> {
    after_save_leading(pool, before, quiz_id, now, &[]).await
}

/// [`after_save`] with `leading` attributes first in the version yaml.
pub async fn after_save_leading(
    pool: &PgPool,
    before: Option<&RowAttrs>,
    quiz_id: i64,
    now: NaiveDateTime,
    leading: &[&str],
) -> Result<RowAttrs, sqlx::Error> {
    after_save_in_zone(pool, before, quiz_id, now, leading, |_| {}).await
}

/// Like after_save_leading, with the request's Time.zone applied to the
/// version snapshot. Keep UTC for comparing old and new attributes.
pub async fn after_save_in_zone(
    pool: &PgPool,
    before: Option<&RowAttrs>,
    quiz_id: i64,
    now: NaiveDateTime,
    leading: &[&str],
    in_zone: impl FnOnce(&mut RowAttrs),
) -> Result<RowAttrs, sqlx::Error> {
    if let Some(b) = before {
        set_last_assignment_id(pool, b).await?;
    }
    let mut after = snapshot(pool, quiz_id).await?;
    if before.is_some_and(|b| b.same_except_updated_at(&after)) {
        return Ok(after);
    }
    in_zone(&mut after);
    let yaml = match before {
        Some(_) => after.version_yaml(leading),
        None => after.new_record_version_yaml(),
    };
    crate::quizzes_store::insert_quiz_version(pool, quiz_id, &yaml, now).await?;
    Ok(after)
}

/// A new record's first version from attributes the caller adjusted to what
/// Rails held in memory at that save.
pub async fn insert_first(pool: &PgPool, attrs: &RowAttrs, now: NaiveDateTime) -> Result<(), sqlx::Error> {
    crate::quizzes_store::insert_quiz_version(pool, attrs.id, &attrs.new_record_version_yaml(), now).await
}
