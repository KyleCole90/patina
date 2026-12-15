//! Shared MasterCourses (Blueprint Course) web helpers: API restriction JSON,
//! child-content restriction checks, downstream-change marking, and blueprint
//! course eligibility messages.

use canvas_db::master_courses::{
    self as mdb, BlueprintStatus, EditType, LockType, RestrictedModel, RestrictionVal,
    Restrictions, MIGRATION_ID_PREFIX,
};
use canvas_db::PgPool;
use chrono::NaiveDateTime;
use serde_json::{Map, Value, json};

use crate::file_store::md5_hex;

/// Convert `Restrictions` into a `serde_json::Map` preserving key order.
pub fn restrictions_to_json(r: &Restrictions) -> Map<String, Value> {
    let mut m = Map::new();
    for (k, v) in &r.entries {
        let jv = match v {
            RestrictionVal::Nil => Value::Null,
            RestrictionVal::Bool(b) => Value::Bool(*b),
            RestrictionVal::Int(i) => Value::from(*i),
            RestrictionVal::Str(s) => Value::String(s.clone()),
        };
        m.insert(k.clone(), jv);
    }
    m
}

/// Exact port of `MasterCourses::Restrictor#master_course_api_restriction_data(course_status)`.
pub fn master_course_api_restriction_data(
    status: BlueprintStatus,
    is_child_content: bool,
    child_restrictions: &Restrictions,
    master_restrictions: Option<&Restrictions>,
    model: RestrictedModel,
) -> Map<String, Value> {
    let mut hash = Map::new();
    if status == BlueprintStatus::Child && is_child_content {
        hash.insert("is_master_course_child_content".into(), Value::Bool(true));
        let is_restricted = child_restrictions.editing_restricted(model, EditType::Any);
        hash.insert("restricted_by_master_course".into(), Value::Bool(is_restricted));
        if is_restricted {
            hash.insert(
                "master_course_restrictions".into(),
                Value::Object(restrictions_to_json(child_restrictions)),
            );
        }
    } else if status == BlueprintStatus::Master {
        if let Some(mr) = master_restrictions {
            hash.insert("is_master_course_master_content".into(), Value::Bool(true));
            let is_restricted = mr.any_truthy();
            hash.insert("restricted_by_master_course".into(), Value::Bool(is_restricted));
            if is_restricted {
                hash.insert(
                    "master_course_restrictions".into(),
                    Value::Object(restrictions_to_json(mr)),
                );
            }
        }
    }
    hash
}

/// Async DB-backed helper for `MasterCourses::Restrictor#master_course_api_restriction_data`.
pub async fn load_api_restriction_data(
    pool: &PgPool,
    course_id: i64,
    status: BlueprintStatus,
    content_type: &str,
    content_id: i64,
    migration_id: Option<&str>,
    model: RestrictedModel,
) -> Result<Map<String, Value>, canvas_db::Error> {
    match status {
        BlueprintStatus::None => Ok(Map::new()),
        BlueprintStatus::Child => {
            if !mdb::is_child_content(migration_id) {
                return Ok(Map::new());
            }
            let child_r = mdb::child_content_restrictions(pool, migration_id).await?;
            Ok(master_course_api_restriction_data(
                status,
                true,
                &child_r,
                None,
                model,
            ))
        }
        BlueprintStatus::Master => {
            let Some(tpl) = mdb::full_template_for(pool, course_id).await? else {
                return Ok(Map::new());
            };
            let empty = Restrictions::empty();
            let master_r = mdb::master_content_tag_restrictions_by_content(
                pool,
                tpl.id,
                content_type,
                &[content_id],
            )
            .await?
            .remove(&content_id)
            .unwrap_or_default();
            Ok(master_course_api_restriction_data(
                status,
                false,
                &empty,
                Some(&master_r),
                model,
            ))
        }
    }
}

/// `MasterCourses::MasterTemplate#migration_id_for`
pub fn migration_id_for(shard_label: &str, template_id: i64, global_asset_string: &str) -> String {
    format!(
        "{MIGRATION_ID_PREFIX}{shard_label}_{template_id}_{}",
        md5_hex(global_asset_string.as_bytes())
    )
}

/// Exact port of `CoursesHelper#why_cant_i_enable_master_course(course)`.
pub fn why_cant_i_enable_master_course(
    is_master: bool,
    is_child: bool,
    has_real_students: bool,
    has_observers: bool,
) -> Option<&'static str> {
    if is_master {
        return None;
    }
    if is_child {
        Some("Course is already associated with a blueprint")
    } else if has_real_students {
        Some("Cannot have a blueprint course with students")
    } else if has_observers {
        Some("Cannot have a blueprint course with observers")
    } else {
        None
    }
}

/// Check if updating `changed_cols` on a record with `migration_id` violates MasterCourse locks.
/// Returns `Ok(Some("cannot change column(s): ... - locked by Master Course"))` if blocked.
pub async fn check_child_write_restrictions(
    pool: &PgPool,
    migration_id: Option<&str>,
    model: RestrictedModel,
    changed_cols: &[&str],
) -> Result<Option<String>, canvas_db::Error> {
    if !mdb::is_child_content(migration_id) || changed_cols.is_empty() {
        return Ok(None);
    }
    let restrictions = mdb::child_content_restrictions(pool, migration_id).await?;
    Ok(restrictions.locked_error_message(model, changed_cols))
}

/// Check `object.editing_restricted?(edit_type)` for a record with `migration_id`.
pub async fn is_editing_restricted(
    pool: &PgPool,
    migration_id: Option<&str>,
    model: RestrictedModel,
    edit_type: EditType,
) -> Result<bool, canvas_db::Error> {
    if !mdb::is_child_content(migration_id) {
        return Ok(false);
    }
    let restrictions = mdb::child_content_restrictions(pool, migration_id).await?;
    Ok(restrictions.editing_restricted(model, edit_type))
}

/// If `migration_id` is child content, record changed restricted columns on its `ChildContentTag`.
pub async fn mark_downstream_if_child(
    pool: &PgPool,
    content_type: &str,
    content_id: i64,
    migration_id: Option<&str>,
    model: RestrictedModel,
    changed_cols: &[&str],
    deleted: bool,
    now: NaiveDateTime,
) -> Result<bool, canvas_db::Error> {
    if !mdb::is_child_content(migration_id) {
        return Ok(false);
    }
    mdb::mark_downstream_changes(pool, content_type, content_id, model, changed_cols, deleted, now)
        .await
}

/// If `owner_migration_id` is child content, record collection pseudocolumns on the owner's `ChildContentTag`.
pub async fn mark_collection_downstream_if_child(
    pool: &PgPool,
    owner_content_type: &str,
    owner_content_id: i64,
    owner_migration_id: Option<&str>,
    child_model: RestrictedModel,
    changed_cols: &[&str],
    is_create_or_destroy: bool,
    now: NaiveDateTime,
) -> Result<bool, canvas_db::Error> {
    if !mdb::is_child_content(owner_migration_id) {
        return Ok(false);
    }
    mdb::mark_collection_downstream_changes(
        pool,
        owner_content_type,
        owner_content_id,
        child_model,
        changed_cols,
        is_create_or_destroy,
        now,
    )
    .await
}

/// `::Api::Errors::Reporter.to_json(errors)` format for a `:base` restriction error.
pub fn locked_error_reporter_json(msg: &str) -> Value {
    json!({
        "errors": {
            "base": [{
                "attribute": Value::Null,
                "message": msg,
                "type": msg,
            }]
        }
    })
}

/// ActiveModel `errors.as_json` format (`render json: @obj.errors, status: :bad_request`).
/// Canvas overrides `ActiveModel::Errors#as_json` to delegate to `Api::Errors::Reporter.to_json`.
pub fn locked_error_active_model_json(msg: &str) -> Value {
    locked_error_reporter_json(msg)
}

/// `CoursePacesController` format (`render json: { success: false, errors: @pace.errors.full_messages }`).
pub fn locked_error_full_messages_json(msg: &str) -> Value {
    json!({ "success": false, "errors": [msg] })
}

/// `ContentTag#check_for_restricted_content_changes`:
/// true if updating a module item's `title` is blocked because its associated content
/// is blueprint child content with `:content` locked.
pub async fn content_tag_title_locked(
    pool: &PgPool,
    content_type: Option<&str>,
    content_id: Option<i64>,
) -> Result<bool, canvas_db::Error> {
    let (Some(ct), Some(cid)) = (content_type, content_id) else {
        return Ok(false);
    };
    let model = match ct {
        "Assignment" => RestrictedModel::Assignment,
        "Attachment" => RestrictedModel::Attachment,
        "DiscussionTopic" | "Announcement" => RestrictedModel::DiscussionTopic,
        "Quizzes::Quiz" => RestrictedModel::Quiz,
        "WikiPage" => RestrictedModel::WikiPage,
        "ContextExternalTool" => RestrictedModel::ContextExternalTool,
        _ => return Ok(false),
    };
    let mid = mdb::content_migration_id(pool, ct, cid).await?;
    is_editing_restricted(pool, mid.as_deref(), model, EditType::Only(LockType::Content)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn api_restriction_data_child_and_master() {
        let locked = Restrictions::from_bools(vec![("content".into(), true)]);
        let unlocked = Restrictions::from_bools(vec![("content".into(), false)]);
        let empty = Restrictions::empty();

        // Child content, restricted
        let d = master_course_api_restriction_data(
            BlueprintStatus::Child,
            true,
            &locked,
            None,
            RestrictedModel::Assignment,
        );
        assert_eq!(
            Value::Object(d),
            json!({
                "is_master_course_child_content": true,
                "restricted_by_master_course": true,
                "master_course_restrictions": { "content": true }
            })
        );

        // Child content, unlocked
        let d = master_course_api_restriction_data(
            BlueprintStatus::Child,
            true,
            &unlocked,
            None,
            RestrictedModel::Assignment,
        );
        assert_eq!(
            Value::Object(d),
            json!({
                "is_master_course_child_content": true,
                "restricted_by_master_course": false
            })
        );

        // Non-child content in child course -> empty
        let d = master_course_api_restriction_data(
            BlueprintStatus::Child,
            false,
            &locked,
            None,
            RestrictedModel::Assignment,
        );
        assert!(d.is_empty());

        // Master content, empty restrictions -> not restricted
        let d = master_course_api_restriction_data(
            BlueprintStatus::Master,
            false,
            &empty,
            Some(&empty),
            RestrictedModel::Assignment,
        );
        assert_eq!(
            Value::Object(d),
            json!({
                "is_master_course_master_content": true,
                "restricted_by_master_course": false
            })
        );

        // Master content, restricted
        let d = master_course_api_restriction_data(
            BlueprintStatus::Master,
            false,
            &empty,
            Some(&locked),
            RestrictedModel::Assignment,
        );
        assert_eq!(
            Value::Object(d),
            json!({
                "is_master_course_master_content": true,
                "restricted_by_master_course": true,
                "master_course_restrictions": { "content": true }
            })
        );
    }

    #[test]
    fn why_cant_i_enable_order() {
        assert_eq!(why_cant_i_enable_master_course(true, true, true, true), None);
        assert_eq!(
            why_cant_i_enable_master_course(false, true, true, true),
            Some("Course is already associated with a blueprint")
        );
        assert_eq!(
            why_cant_i_enable_master_course(false, false, true, true),
            Some("Cannot have a blueprint course with students")
        );
        assert_eq!(
            why_cant_i_enable_master_course(false, false, false, true),
            Some("Cannot have a blueprint course with observers")
        );
        assert_eq!(why_cant_i_enable_master_course(false, false, false, false), None);
    }
}
