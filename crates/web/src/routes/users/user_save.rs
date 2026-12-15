//! `User#save`'s `before_save` callbacks for a save that changes other
//! columns: `infer_defaults`, `set_sis_stickiness` and `assign_uuid`.
//! `record_acceptance_of_terms` and the `after_save` callbacks act only on
//! attributes these saves never set (`@terms_of_use`, `workflow_state`,
//! `@self_enrollment_course`).

use canvas_db::PgPool;
use canvas_db::users::SaveRow;
use canvas_serializers::user::{last_name_first, name_parts};

/// The user's columns once `before_save` ran; `None` for a missing user.
pub(crate) async fn before_save(pool: &PgPool, id: i64) -> Result<Option<SaveRow>, canvas_db::Error> {
    before_save_with_name(pool, id, None).await
}

pub(super) async fn before_save_with_name(
    pool: &PgPool, id: i64, name: Option<&str>,
) -> Result<Option<SaveRow>, canvas_db::Error> {
    let Some(mut u) = canvas_db::users::save_row(pool, id).await? else { return Ok(None) };
    let was = u.clone();
    let name_was = u.name.clone();
    if let Some(name) = name {
        u.name = Some(name.to_owned());
    }
    if u.name.as_deref() == Some("User") {
        u.name = None;
    }
    if u.name.is_none() {
        // `short_name || email || default_name || t("User")`: `User#short_name`
        // is the column, else the (now nil) name; "" is truthy in Ruby
        u.name = Some(match u.short_name.clone() {
            Some(s) => s,
            None => canvas_db::users::email(pool, id).await?.unwrap_or_else(|| "User".to_string()),
        });
    }
    if u.short_name.as_deref() == Some("") {
        u.short_name = None;
    }
    // `self.short_name ||= self.name` reads `super || name`, which is set
    let sortable_was = u.sortable_name.clone();
    // The `User#sortable_name` reader stores `last_name_first(name)` in a
    // NULL column, so the `== ""` check already changes it.
    let mut sortable_changed = true;
    match u.sortable_name.as_deref() {
        None => u.sortable_name = Some(last_name_first(u.name.as_deref(), None, false)),
        Some("") => u.sortable_name = None,
        Some(_) => sortable_changed = false,
    }
    if !sortable_changed
        && u.name != name_was
        && let Some(sortable) = u.sortable_name.as_deref()
    {
        let (g, s, x) = name_parts(Some(sortable), true);
        if name_was.as_deref() == Some([g, s, x].into_iter().flatten().collect::<Vec<_>>().join(" ").as_str()) {
            u.sortable_name = None;
        }
    }
    if u.sortable_name.is_none() {
        u.sortable_name = Some(last_name_first(u.name.as_deref(), sortable_was.as_deref(), true));
    }
    u.reminder_time_for_due_dates.get_or_insert(48 * 3600);
    u.reminder_time_for_grading.get_or_insert(0);
    if !matches!(u.initial_enrollment_type.as_deref(), Some("student" | "teacher" | "ta" | "observer")) {
        u.initial_enrollment_type = None;
    }
    // `set_sis_stickiness`: the sticky fields this save changed join the stuck ones
    let stuck_was: std::collections::BTreeSet<&str> = ruby_split_comma(was.stuck_sis_fields.as_deref().unwrap_or(""));
    let mut stuck = stuck_was.clone();
    for (field, changed) in [
        ("name", u.name != was.name),
        ("short_name", u.short_name != was.short_name),
        ("sortable_name", u.sortable_name != was.sortable_name),
    ] {
        if changed {
            stuck.insert(field);
        }
    }
    if stuck != stuck_was {
        u.stuck_sis_fields = Some(stuck.into_iter().collect::<Vec<_>>().join(","));
    }
    if u.lti_id.is_none() {
        u.lti_id = Some(super::profile_api::random_uuid_v4());
    }
    if u.uuid.is_none() {
        u.uuid = Some(super::profile_api::securish_uuid());
    }
    Ok(Some(u))
}

/// `String#split(",")`: trailing empty fields dropped.
fn ruby_split_comma(s: &str) -> std::collections::BTreeSet<&str> {
    s.trim_end_matches(',').split_terminator(',').collect()
}

/// `user.update_attribute(:browser_locale, locale)`.
pub(crate) async fn set_browser_locale(pool: &PgPool, id: i64, locale: &str, now: chrono::NaiveDateTime) -> Result<(), canvas_db::Error> {
    let Some(cols) = before_save(pool, id).await? else { return Ok(()) };
    canvas_db::users::set_browser_locale(pool, id, locale, &cols, now).await
}

/// `user.save!` after a change to `preferences` (the YAML given).
pub(crate) async fn set_preferences(pool: &PgPool, id: i64, yaml: &str, now: chrono::NaiveDateTime) -> Result<(), canvas_db::Error> {
    let Some(cols) = before_save(pool, id).await? else { return Ok(()) };
    canvas_db::users::set_preferences(pool, id, yaml, &cols, now).await
}
