//! The part of `routes::courses::writes` other areas use; the rest is in
//! rust/crates/web-courses/src/routes/courses/writes.rs.

use canvas_core::yaml::Value as YamlVal;
use canvas_db::courses_rows as cdb;
use chrono::NaiveDateTime;
use crate::api::Fallback;

pub async fn save_syllabus_versions_in(
    conn: &mut canvas_db::PgConnection,
    course_id: i64,
    old_body: Option<&str>,
    user_id: impl Into<Option<i64>>,
    leading: &[&str],
    now: NaiveDateTime,
    zone: &crate::routes::calendar::tz::CalTz,
) -> Result<(), Fallback> {
    let row = cdb::course_version_row(conn, course_id).await?;
    let attachments = canvas_db::assignment_versions::attachment_association_rows(&mut *conn, "Course", course_id).await?;
    if !row.has_versions && old_body.is_some_and(|b| !b.is_empty()) {
        // `versions.create` directly: no `on_create` user_id, no versioned associations
        let original = course_version_yaml(&row, old_body, None, leading, zone, None)?;
        cdb::insert_course_version(conn, course_id, &original, 5, now).await?;
    }
    let current = course_version_yaml(&row, row.syllabus_body.as_deref(), user_id.into(), leading, zone, Some(attachments))
        .map_err(crate::api::Fallback::after_write)?;
    cdb::insert_course_version(conn, course_id, &current, 5, now).await?;
    Ok(())
}

/// `attributes.except(...)` (ActiveRecord lists the attributes an action read
/// or wrote first), plus `user_id` from the `on_create` hook.
pub fn course_version_yaml(
    r: &cdb::CourseVersionRow,
    body: Option<&str>,
    user_id: Option<i64>,
    leading: &[&str],
    zone: &crate::routes::calendar::tz::CalTz,
    associations: Option<Vec<Vec<(String, YamlVal)>>>,
) -> Result<String, Fallback> {
    let s = |v: &Option<String>| v.clone().map_or(YamlVal::Nil, YamlVal::Str);
    let b = |v: Option<bool>| v.map_or(YamlVal::Nil, YamlVal::Bool);
    let i = |v: Option<i32>| v.map_or(YamlVal::Nil, |n| YamlVal::Int(n as i64));
    let settings = match r.settings.as_deref().filter(|x| !x.trim().is_empty()) {
        None => YamlVal::Nil,
        Some(raw) => crate::api::raised::yaml(raw)?,
    };
    // column order; `leading` names the attributes the action touched first
    let pairs: Vec<(&str, YamlVal)> = vec![
        ("name", s(&r.name)),
        ("group_weighting_scheme", s(&r.group_weighting_scheme)),
        ("start_at", r.start_at.map_or(YamlVal::Nil, canvas_db::assignment_versions::yaml_time)),
        ("conclude_at", r.conclude_at.map_or(YamlVal::Nil, canvas_db::assignment_versions::yaml_time)),
        ("is_public", b(r.is_public)),
        ("allow_student_wiki_edits", b(r.allow_student_wiki_edits)),
        ("show_public_context_messages", b(r.show_public_context_messages)),
        ("syllabus_body", body.map_or(YamlVal::Nil, |x| YamlVal::Str(x.to_string()))),
        ("allow_student_forum_attachments", b(r.allow_student_forum_attachments)),
        ("default_wiki_editing_roles", s(&r.default_wiki_editing_roles)),
        ("allow_student_organized_groups", b(r.allow_student_organized_groups)),
        ("course_code", s(&r.course_code)),
        ("default_view", s(&r.default_view)),
        ("open_enrollment", b(r.open_enrollment)),
        ("tab_configuration", r.tab_configuration.as_deref().map(crate::api::raised::yaml).transpose()?.unwrap_or(YamlVal::Nil)),
        ("allow_wiki_comments", b(r.allow_wiki_comments)),
        ("turnitin_comments", s(&r.turnitin_comments)),
        ("self_enrollment", b(r.self_enrollment)),
        ("license", s(&r.license)),
        ("restrict_enrollments_to_course_dates", b(r.restrict_enrollments_to_course_dates)),
        ("locale", s(&r.locale)),
        ("settings", settings),
        ("public_description", s(&r.public_description)),
        ("self_enrollment_code", s(&r.self_enrollment_code)),
        ("self_enrollment_limit", i(r.self_enrollment_limit)),
        ("time_zone", s(&r.time_zone)),
        ("show_announcements_on_home_page", b(r.show_announcements_on_home_page)),
        ("home_page_announcement_limit", i(r.home_page_announcement_limit)),
        ("grade_passback_setting", s(&r.grade_passback_setting)),
        ("template", b(r.template)),
        ("homeroom_course", b(r.homeroom_course)),
        ("sync_enrollments_from_homeroom", b(r.sync_enrollments_from_homeroom)),
        ("horizon_course", b(r.horizon_course)),
        ("content_library", b(r.content_library)),
    ];
    let mut attrs = canvas_db::assignment_versions::RowAttrs::from_parts(
        "courses", 0, pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect(), associations,
    );
    attrs.in_zone(&zone.iana, |t| zone.utc_to_local(t));
    let mut text = attrs.version_yaml(leading);
    // A course version can have only one timestamp. Psych only anchors
    // Time.zone if another timestamp refers to the same zone.
    if !text.contains("\n  zone: *1\n") {
        text = text.replacen("\n  zone: &1 !ruby/object:", "\n  zone: !ruby/object:", 1);
    }
    if let Some(u) = user_id {
        text.push_str(&format!("user_id: {u}\n"));
    }
    Ok(text)
}
/// Attributes `restore_version` touches first.
pub const RESTORE_VERSION_LEADING: &[&str] =
    &["syllabus_body", "group_weighting_scheme", "allow_student_wiki_edits", "default_view", "template", "locale"];
