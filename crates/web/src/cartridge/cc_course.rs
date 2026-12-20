//! `CC::CanvasResource#create_course_settings` and `#create_context_info`.
use super::bx::Bx;
use canvas_core::yaml::RubyValue as R;
use canvas_db::courses_rows::{AccountChainRow, account_chain};
use canvas_jobs::worker::{Env, JobError};
use canvas_web_core::routes::migrations as settings;
use sqlx::Row;

/// Course attributes `create_course_settings` writes, in
/// `Course.clonable_attributes - COURSE_NO_COPY_ATTS` order plus the three it
/// appends. Settings read with `disable_setting_defaults`.
enum Att {
    Str,
    Bool,
    Int,
    Setting,
    Inherited,
    GradingStandardEnabled,
    StorageQuota,
}

const ATTS: &[(&str, Att)] = &[
    ("group_weighting_scheme", Att::Str),
    ("is_public", Att::Bool),
    ("is_public_to_auth_users", Att::Setting),
    ("public_syllabus", Att::Setting),
    ("public_syllabus_to_auth", Att::Setting),
    ("files_visibility", Att::Setting),
    ("allow_student_wiki_edits", Att::Bool),
    ("show_public_context_messages", Att::Bool),
    ("syllabus_course_summary", Att::Setting),
    ("allow_student_forum_attachments", Att::Setting),
    ("lock_all_announcements", Att::Inherited),
    ("default_wiki_editing_roles", Att::Str),
    ("allow_student_organized_groups", Att::Bool),
    ("default_view", Att::Str),
    ("show_total_grade_as_points", Att::Setting),
    ("allow_final_grade_override", Att::Setting),
    ("open_enrollment", Att::Bool),
    ("filter_speed_grader_by_student_group", Att::Setting),
    ("allow_wiki_comments", Att::Bool),
    ("turnitin_comments", Att::Str),
    ("self_enrollment", Att::Bool),
    ("license", Att::Str),
    ("indexed", Att::Bool),
    ("locale", Att::Str),
    ("hide_final_grade", Att::Setting),
    ("hide_distribution_graphs", Att::Setting),
    ("allow_student_anonymous_discussion_topics", Att::Setting),
    ("allow_student_discussion_topics", Att::Setting),
    ("allow_student_discussion_editing", Att::Setting),
    ("allow_student_discussion_reporting", Att::Setting),
    ("organize_epub_by_content_type", Att::Setting),
    ("show_announcements_on_home_page", Att::Bool),
    ("home_page_announcement_limit", Att::Int),
    ("enable_offline_web_export", Att::Setting),
    ("usage_rights_required", Att::Inherited),
    ("restrict_student_future_view", Att::Inherited),
    ("restrict_student_past_view", Att::Inherited),
    ("restrict_enrollments_to_course_dates", Att::Bool),
    ("homeroom_course", Att::Bool),
    ("course_color", Att::Setting),
    ("alt_name", Att::Setting),
    ("restrict_quantitative_data", Att::Setting),
    ("horizon_course", Att::Bool),
    ("career_learning_library_only", Att::Bool),
    ("conditional_release", Att::Inherited),
    ("default_due_time", Att::Inherited),
    ("content_library", Att::Bool),
    ("grading_standard_enabled", Att::GradingStandardEnabled),
    ("storage_quota", Att::StorageQuota),
];

/// `Account::DEFAULT_STORAGE_QUOTA`
const DEFAULT_STORAGE_QUOTA: i64 = 500_000_000;

/// Ruby `to_s` of a settings value; nil is `None`.
pub(super) fn rv_s(v: &R) -> Option<String> {
    match v {
        R::Nil => None,
        R::Bool(b) => Some(b.to_string()),
        R::Int(i) => Some(i.to_string()),
        R::BigInt(i) => Some(i.to_string()),
        R::UInt(i) => Some(i.to_string()),
        R::Float(f) => Some(super::bx::rf(*f)),
        R::Str(s) | R::Symbol(s) | R::BigDecimal(s) => Some(s.clone()),
        other => Some(format!("{other:?}")),
    }
}

/// `Account#calculate_inherited_setting`: the last explicitly set value down
/// the chain (root first), stopping at a locked one. `(value, locked)`.
fn inherited(chain: &[AccountChainRow], key: &str) -> (Option<R>, bool) {
    let mut out: (Option<R>, bool) = (None, false);
    for acct in chain.iter().rev() {
        let entries = settings::yaml_hash_entries(acct.settings.as_deref());
        let Some(cur) = settings::hash_get(&entries, key) else { continue };
        let (val, locked) = match cur {
            R::Nil => continue,
            R::Hash(h) | R::HashWithIndifferentAccess(h) => {
                let locked = settings::hash_get(h, "locked").is_some_and(|l| !matches!(l, R::Nil | R::Bool(false)));
                (settings::hash_get(h, "value").cloned(), locked)
            }
            v => (Some(v.clone()), false),
        };
        out = (val, locked);
        if locked {
            break;
        }
    }
    out
}

fn inherited_default(key: &str) -> Option<R> {
    // every inheritable course setting here is a boolean defaulting to false,
    // except default_due_time (no default)
    (key != "default_due_time").then_some(R::Bool(false))
}

pub(super) struct CourseSettings {
    pub xml: String,
    /// the course's own grading standard, added to the export
    pub grading_standard_key: Option<String>,
}

pub(super) async fn course_settings_xml(
    env: &Env<'_>,
    course_id: i64,
    migration_id: &str,
    tab_configuration: Option<String>,
    key: &(dyn Fn(&str) -> String + Sync),
) -> Result<CourseSettings, JobError> {
    let c = sqlx::query("SELECT * FROM courses WHERE id = $1")
        .bind(course_id)
        .fetch_one(env.pool)
        .await?;
    let account_id: i64 = c.get("account_id");
    let root_account_id: i64 = c.get("root_account_id");
    let chain = account_chain(env.pool, account_id).await?;
    let entries = settings::yaml_hash_entries(c.get::<Option<String>, _>("settings").as_deref());
    let setting = |k: &str| settings::hash_get(&entries, k).filter(|v| !matches!(v, R::Nil)).cloned();
    let grading_standard_id: Option<i64> = c.get("grading_standard_id");

    let mut x = Bx::instruct();
    x.open_canvas("course", Some(migration_id));
    x.opt_s("title", c.get::<Option<String>, _>("name").as_deref());
    x.opt_s("course_code", c.get::<Option<String>, _>("course_code").as_deref());
    let dt = |col: &str| c.get::<Option<chrono::NaiveDateTime>, _>(col).map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string());
    x.opt_s("start_at", dt("start_at").as_deref());
    x.opt_s("conclude_at", dt("conclude_at").as_deref());
    if let Some(tc) = tab_configuration {
        x.s("tab_configuration", &tc);
    }
    // image_url / banner_image_url are settings appended after the list; image_id
    // and banner_image_id write an identifierref here.
    let mut extra: Vec<&str> = Vec::new();
    for (att, id_att, ref_tag) in [
        ("image_url", "image_id", "image_identifier_ref"),
        ("banner_image_url", "banner_image_id", "banner_image_identifier_ref"),
    ] {
        if setting(att).and_then(|v| rv_s(&v)).is_some_and(|s| !s.is_empty()) {
            extra.push(att);
        } else if let Some(id) = setting(id_att).and_then(|v| rv_s(&v)).and_then(|s| s.parse::<i64>().ok()) {
            let active: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM attachments WHERE id = $1 AND context_type = 'Course' AND context_id = $2 AND file_state <> 'deleted'",
            )
            .bind(id)
            .bind(course_id)
            .fetch_optional(env.pool)
            .await?;
            if let Some(id) = active {
                x.s(ref_tag, &key(&format!("attachment_{id}")));
            }
        }
    }
    for (att, kind) in ATTS {
        let val: Option<String> = match kind {
            Att::Str => c.try_get::<Option<String>, _>(*att).ok().flatten(),
            Att::Bool => c.try_get::<Option<bool>, _>(*att).ok().flatten().map(|b| b.to_string()),
            Att::Int => c.try_get::<Option<i32>, _>(*att).ok().flatten().map(|i| i.to_string()),
            Att::Setting => setting(att).and_then(|v| rv_s(&v)),
            Att::Inherited => {
                let (acct, locked) = inherited(&chain, att);
                let acct = acct.or_else(|| inherited_default(att));
                let v = if locked { acct } else { setting(att).or(acct) };
                v.and_then(|v| rv_s(&v))
            }
            Att::GradingStandardEnabled => {
                let on = grading_standard_id.is_some() || account_grading_standard(env, &chain).await?;
                Some(on.to_string())
            }
            Att::StorageQuota => {
                let q = c.get::<Option<i64>, _>("storage_quota").or_else(|| account_storage_quota(&chain));
                Some(q.unwrap_or(DEFAULT_STORAGE_QUOTA).to_string())
            }
        };
        if let Some(v) = val.filter(|v| !v.is_empty()) {
            x.s(att, &v);
        }
    }
    for att in extra {
        if let Some(v) = setting(att).and_then(|v| rv_s(&v)) {
            x.s(att, &v);
        }
    }
    x.opt_s("overridden_course_visibility", setting("overridden_course_visibility").and_then(|v| rv_s(&v)).as_deref());

    let mut grading_standard_key = None;
    if let Some(gsid) = grading_standard_id {
        let ctx: Option<String> = sqlx::query_scalar("SELECT context_type FROM grading_standards WHERE id = $1")
            .bind(gsid)
            .fetch_optional(env.pool)
            .await?
            .flatten();
        match ctx.as_deref() {
            Some("Account") => x.i("grading_standard_id", gsid),
            Some(_) => {
                let k = key(&format!("grading_standard_{gsid}"));
                x.s("grading_standard_identifier_ref", &k);
                grading_standard_key = Some(k);
            }
            None => {}
        }
    }
    let uuid: Option<String> = sqlx::query_scalar("SELECT uuid FROM accounts WHERE id = $1")
        .bind(root_account_id)
        .fetch_optional(env.pool)
        .await?
        .flatten();
    if let Some(u) = uuid {
        x.s("root_account_uuid", &u);
    }
    let post_manually: Option<bool> = sqlx::query_scalar(
        "SELECT post_manually FROM post_policies WHERE course_id = $1 AND assignment_id IS NULL ORDER BY id LIMIT 1",
    )
    .bind(course_id)
    .fetch_optional(env.pool)
    .await?;
    if let Some(pm) = post_manually {
        x.open("default_post_policy", &[]);
        x.b("post_manually", pm);
        x.close();
    }
    let course_zone = c
        .get::<Option<String>, _>("time_zone")
        .and_then(|z| canvas_web_core::time_parse::rails_zone_name(&z));
    let root_zone = || account_zone(&chain, chain.len().saturating_sub(1));
    let course_zone = course_zone.or_else(root_zone);
    if course_zone != account_zone(&chain, 0) {
        x.opt_s("time_zone", course_zone.as_deref());
    }
    let flag = |ctx, name: &'static str| super::blueprint::feature_enabled(env, ctx, root_account_id, name);
    use canvas_db::feature_flags::ContextRef;
    if flag(ContextRef::Account(account_id), "final_grades_override").await? {
        let course_on = flag(ContextRef::Course(course_id), "final_grades_override").await?;
        let v = setting("allow_final_grade_override").and_then(|v| rv_s(&v));
        x.b("allow_final_grade_override", course_on && v.as_deref() == Some("true"));
    }
    x.b("enable_course_paces", bool_setting(&setting("enable_course_paces"), false));
    let sections: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM course_sections WHERE course_id = $1 AND workflow_state <> 'deleted'",
    )
    .bind(course_id)
    .fetch_one(env.pool)
    .await?;
    if sections > 1 {
        x.b("hide_sections_on_course_users_page", bool_setting(&setting("hide_sections_on_course_users_page"), false));
    }
    if flag(ContextRef::Account(account_id), "default_discussion_options").await? {
        x.b("use_default_discussion_settings", bool_setting(&setting("use_default_discussion_settings"), false));
        if let Some(R::Hash(h) | R::HashWithIndifferentAccess(h)) = setting("default_discussion_settings") {
            if !h.is_empty() {
                x.open("default_discussion_settings", &[]);
                for (k, v) in &h {
                    if let Some(k) = rv_s(k) {
                        x.opt_s(&k, rv_s(v).as_deref());
                    }
                }
                x.close();
            }
        }
    }
    x.close();
    Ok(CourseSettings { xml: x.finish(), grading_standard_key })
}

/// `Canvas::Plugin.value_to_boolean`-cast setting with its default.
fn bool_setting(v: &Option<R>, default: bool) -> bool {
    match v {
        None => default,
        Some(R::Bool(b)) => *b,
        Some(v) => matches!(rv_s(v).as_deref(), Some("true" | "1" | "yes" | "on")),
    }
}

/// `account.default_time_zone.name` for `chain[idx]` (its own zone, else the root's).
fn account_zone(chain: &[AccountChainRow], idx: usize) -> Option<String> {
    let own = chain.get(idx).and_then(|a| a.default_time_zone.clone());
    let root = chain.last().and_then(|a| a.default_time_zone.clone());
    let stored = if idx + 1 >= chain.len() { own } else { own.or(root) };
    canvas_web_core::time_parse::account_zone_name(stored.as_deref())
}

/// `Account#default_storage_quota` up the chain; `None` means the root default.
fn account_storage_quota(chain: &[AccountChainRow]) -> Option<i64> {
    chain.iter().find_map(|a| a.default_storage_quota)
}

/// `account.grading_standard_enabled?`: some account in the chain has a
/// grading standard that exists.
async fn account_grading_standard(env: &Env<'_>, chain: &[AccountChainRow]) -> Result<bool, JobError> {
    let Some(id) = chain.iter().find_map(|a| a.grading_standard_id) else {
        return Ok(false);
    };
    Ok(canvas_db::courses_rows::grading_standard_exists(env.pool, id).await?)
}

/// `CC::CanvasResource#create_context_info`
pub(super) async fn context_info_xml(env: &Env<'_>, course_id: i64, course_name: &str, root_account_id: i64) -> Result<String, JobError> {
    let (name, uuid): (Option<String>, Option<String>) = sqlx::query_as("SELECT name, uuid FROM accounts WHERE id = $1")
        .bind(root_account_id)
        .fetch_optional(env.pool)
        .await?
        .unwrap_or_default();
    let shard = match canvas_core::id::GlobalId(course_id).shard() {
        0 => env.current_shard_id().await?,
        id => id,
    };
    let global = if shard > 0 && root_account_id < canvas_core::id::IDS_PER_SHARD {
        shard * canvas_core::id::IDS_PER_SHARD + root_account_id
    } else {
        root_account_id
    };
    let mut x = Bx::instruct();
    x.open("context_info", &[
        ("xmlns", super::bx::CANVAS_NS),
        ("xmlns:xsi", super::bx::XSI),
        ("xsi:schemaLocation", &format!("{} {}", super::bx::CANVAS_NS, super::bx::XSD_URI)),
    ]);
    x.i("course_id", course_id);
    x.s("course_name", course_name);
    x.i("root_account_id", global);
    x.opt_s("root_account_name", name.as_deref());
    x.opt_s("root_account_uuid", uuid.as_deref());
    x.s("canvas_domain", &crate::job_handlers::reports::resolve_host(env.pool, root_account_id).await);
    x.close();
    Ok(x.finish())
}

/// `Course#conditional_release?`: the course setting, unless an account up
/// the chain locks it (`inherited: true`, default false).
pub(super) async fn conditional_release(pool: &sqlx::PgPool, course_id: i64) -> Result<bool, sqlx::Error> {
    let Some((account_id, raw)): Option<(i64, Option<String>)> =
        sqlx::query_as("SELECT account_id, settings FROM courses WHERE id=$1")
            .bind(course_id)
            .fetch_optional(pool)
            .await?
    else {
        return Ok(false);
    };
    let chain = account_chain(pool, account_id).await?;
    let (acct, locked) = inherited(&chain, "conditional_release");
    let entries = settings::yaml_hash_entries(raw.as_deref());
    let own = settings::hash_get(&entries, "conditional_release").filter(|v| !matches!(v, R::Nil)).cloned();
    let v = if locked { acct } else { own.or(acct) };
    Ok(v.is_some_and(|v| !matches!(v, R::Nil | R::Bool(false))))
}
