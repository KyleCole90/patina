//! The part of `routes::accounts::web_update` other areas use; the rest is in
//! rust/crates/web-accounts/src/routes/accounts/web_update.rs.

use chrono::NaiveDateTime;
use crate::api::Fallback;

/// `Account.inheritable_settings`, in Rails' order.
pub const INHERITABLE_SETTINGS: &[&str] = &[
    "csp_inherited_data", "sis_syncing", "sis_default_grade_export", "sis_require_assignment_due_date",
    "sis_assignment_name_length", "sis_assignment_name_length_input", "restrict_quantitative_data",
    "restrict_student_future_view", "restrict_student_future_listing", "restrict_student_past_view",
    "enable_offline_web_export", "disable_rce_media_uploads", "allow_gradebook_show_first_last_names",
    "lock_all_announcements", "default_dashboard_view", "usage_rights_required", "rce_favorite_tool_ids",
    "top_nav_favorite_tool_ids", "enable_as_k5_account", "use_classic_font_in_k5", "default_due_time",
    "conditional_release", "enable_course_paces", "allow_observers_in_appointment_groups",
    "default_allow_observer_signup", "allow_assign_to_differentiation_tags", "horizon_account",
    "decimal_separator", "thousand_separator", "early_access_program",
];

/// A new account: `Account.invalidate_inherited_caches` for every
/// inheritable setting, which all count as changed on create.
pub async fn invalidate_inherited_caches_on_create(
    pool: &canvas_db::PgPool,
    account_id: i64,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_core::yaml::RubyValue;
    let keys = INHERITABLE_SETTINGS.iter().map(|k| RubyValue::Symbol((*k).into())).collect();
    enqueue_invalidate_inherited_caches(pool, account_id, keys, now).await
}

/// `invalidate_caches_if_changed` after a save that changed one inheritable setting.
pub async fn invalidate_inherited_setting(
    pool: &canvas_db::PgPool,
    account_id: i64,
    key: &str,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    debug_assert!(INHERITABLE_SETTINGS.contains(&key));
    enqueue_invalidate_inherited_caches(pool, account_id, vec![canvas_core::yaml::RubyValue::Symbol(key.into())], now).await
}

pub async fn enqueue_invalidate_inherited_caches(
    pool: &canvas_db::PgPool,
    account_id: i64,
    keys: Vec<canvas_core::yaml::RubyValue>,
    now: NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_jobs::ruby::{self as rjob, PerformableMethod, RubyJob, RubyOptions};
    let global_id = canvas_core::id::GlobalId(crate::routes::speedgrader::common::global_id(pool, account_id).await?);
    // queued from an Account instance onto the class: an outside sender
    let mut pm = PerformableMethod::on_class("Account", "invalidate_inherited_caches").sender(rjob::Sender::Other);
    pm.args = vec![canvas_core::yaml::RubyValue::ActiveRecord { class: "Account".into(), id: global_id.local() }, canvas_core::yaml::RubyValue::Array(keys)];
    let opts = RubyOptions {
        singleton: Some(format!("Account.invalidate_inherited_caches_{}", global_id.0)),
        shard_id: rjob::shard_id_from_default(global_id.shard()),
        ..Default::default()
    };
    let mut conn = pool.acquire().await.map_err(Fallback::after_write)?;
    rjob::enqueue(&mut conn, &RubyJob::PerformableMethod(pm), &opts, now)
        .await
        .map_err(Fallback::after_write)?;
    Ok(())
}
