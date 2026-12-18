//! Account, SIS and identity jobs emitted by Rails and the Rust web server.
mod accounts;
pub use accounts::update_course_associations;
mod attachments;
mod periodic;
mod recompute;

use super::Call;
use crate::ruby::{RubyValue, yaml};
use crate::worker::{Env, JobError};

pub(super) const TAGS: &[&str] = &[
    "InstitutionalTag#cascade_archive_associations",
    "InstitutionalTagCategory#cascade_archive_tags",
    "Account.update_all_update_account_associations",
    "ConcludedGradingStandardSetter.preserve_grading_standard_inheritance",
    "Account#update_user_dashboards",
    "Account#provision_horizon_tenants",
    "Account#delete_horizon_tenants",
    "Attachment.migrate_attachments",
    "Account#update_account_associations",
    "Enrollment.batch_add_to_favorites",
    "Enrollment.recompute_due_dates_and_scores",
    "AccessToken.invalidate_mobile_tokens!",
    "AccountReport#delete_account_report_rows",
    "MicrosoftSync::UserMapping.delete_user_mappings_for_account",
    "MicrosoftSync::UserMapping.flag_as_needs_updating_if_using_email",
    "User#update_root_account_ids",
    "User#update_account_associations",
    "User.update_account_associations",
];

fn record(value: &RubyValue, expected: &str) -> Result<i64, JobError> {
    match value {
        RubyValue::ActiveRecord { class, id } if class == expected => Ok(*id),
        _ => Err(JobError::new(format!("Expected {expected} record"))),
    }
}

pub(super) async fn perform(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    match (call.tag.as_str(), call.args.as_slice()) {
        ("InstitutionalTag#cascade_archive_associations" | "InstitutionalTagCategory#cascade_archive_tags", []) => {
            let category = call.tag.starts_with("InstitutionalTagCategory#");
            let (class, lookup) = if category {
                (
                    "InstitutionalTagCategory",
                    "SELECT EXISTS(SELECT FROM institutional_tag_categories WHERE id = $1)",
                )
            } else {
                (
                    "InstitutionalTag",
                    "SELECT EXISTS(SELECT FROM institutional_tags WHERE id = $1)",
                )
            };
            let id = record(&call.receiver, class)?;
            let mut tx = env.pool.begin().await?;
            if !sqlx::query_scalar::<_, bool>(lookup)
                .bind(id)
                .fetch_one(&mut *tx)
                .await?
            {
                return Err(JobError::not_found(class));
            }
            canvas_db::graphql_rows::tags::cascade(&mut tx, category, id, env.now()).await?;
            tx.commit().await?;
            Ok(())
        }
        ("Account.update_all_update_account_associations", []) => periodic::rebuild_roots(env).await,
        ("ConcludedGradingStandardSetter.preserve_grading_standard_inheritance", []) => {
            periodic::preserve_grades(env).await
        }
        ("Account#provision_horizon_tenants" | "Account#delete_horizon_tenants", [root, user]) => {
            // lib/pine_client.rb and lib/redwood_client.rb both define
            // enabled? as false. inst-jobs still resolves all three records.
            let account = record(&call.receiver, "Account")?;
            let root = record(root, "Account")?;
            let user = record(user, "User")?;
            let (accounts, found_user): (bool, bool) = sqlx::query_as(
                "SELECT EXISTS (SELECT FROM accounts WHERE id = $1)
                    AND EXISTS (SELECT FROM accounts WHERE id = $2),
                    EXISTS (SELECT FROM users WHERE id = $3)",
            )
            .bind(account)
            .bind(root)
            .bind(user)
            .fetch_one(env.pool)
            .await?;
            if !accounts {
                return Err(JobError::not_found("Account"));
            }
            if !found_user {
                return Err(JobError::not_found("User"));
            }
            Ok(())
        }
        ("Attachment.migrate_attachments", [from, to]) => {
            attachments::migrate(env, record(from, "User")?, record(to, "User")?).await
        }
        ("Enrollment.recompute_due_dates_and_scores", [RubyValue::Int(user)]) => recompute::grades(env, *user).await,
        ("Account#update_account_associations", []) => accounts::rebuild(env, record(&call.receiver, "Account")?).await,
        ("Enrollment.batch_add_to_favorites", [RubyValue::Array(ids)]) => {
            let ids = ids
                .iter()
                .map(|v| match v {
                    RubyValue::Int(id) => Ok(*id),
                    _ => Err(JobError::new("Expected enrollment id")),
                })
                .collect::<Result<Vec<_>, _>>()?;
            let rows: Vec<(i64, i64, i64)> = sqlx::query_as(
                "SELECT e.user_id, e.course_id, c.root_account_id FROM enrollments e
                 JOIN courses c ON c.id = e.course_id WHERE e.id = ANY($1)",
            )
            .bind(&ids)
            .fetch_all(env.pool)
            .await?;
            for (user, course, root) in rows {
                canvas_db::enrollments_store::add_to_favorites(env.pool, user, course, root, env.now()).await?;
            }
            Ok(())
        }
        ("Account#update_user_dashboards", []) => update_dashboards(env, record(&call.receiver, "Account")?).await,
        ("AccessToken.invalidate_mobile_tokens!", [account]) => {
            invalidate_mobile_tokens(env, call, record(account, "Account")?).await
        }
        ("AccountReport#delete_account_report_rows", []) => {
            delete_report_rows(env, record(&call.receiver, "AccountReport")?).await
        }
        ("MicrosoftSync::UserMapping.delete_user_mappings_for_account", [account, RubyValue::Int(limit)]) => {
            delete_mappings(env, record(account, "Account")?, *limit).await
        }
        ("MicrosoftSync::UserMapping.flag_as_needs_updating_if_using_email", [user]) => {
            flag_email_mappings(env, record(user, "User")?).await
        }
        ("User#update_root_account_ids", []) => update_root_account_ids(env, record(&call.receiver, "User")?).await,
        ("User#update_account_associations", []) => {
            update_associations(env, vec![record(&call.receiver, "User")?], true).await
        }
        ("User.update_account_associations", [RubyValue::Array(ids)]) => {
            let users = ids
                .iter()
                .map(|v| match v {
                    RubyValue::Int(id) => Ok(*id),
                    _ => record(v, "User"),
                })
                .collect::<Result<_, _>>()?;
            update_associations(env, users, false).await
        }
        _ => Err(JobError::new(format!("Invalid arguments for {}", call.tag))),
    }
}

pub(super) async fn on_permanent_failure(_: &Env<'_>, _: &Call, _: &JobError) -> Result<(), sqlx::Error> {
    Ok(())
}

async fn delete_report_rows(env: &Env<'_>, report: i64) -> Result<(), JobError> {
    if !sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT FROM account_reports WHERE id = $1)")
        .bind(report)
        .fetch_one(env.pool)
        .await?
    {
        return Err(JobError::not_found("AccountReport"));
    }
    // AccountReport#delete_account_report_rows uses in_batches, advancing
    // past the last selected key without locking the entire report.
    let mut cursor: Option<i64> = None;
    loop {
        let last: Option<i64> = sqlx::query_scalar(
            "WITH batch AS (
                 SELECT id FROM account_report_rows WHERE account_report_id = $1
                   AND ($2::bigint IS NULL OR id > $2) ORDER BY id LIMIT 10000
             ), removed AS (
                 DELETE FROM account_report_rows WHERE account_report_id = $1 AND id IN (SELECT id FROM batch)
             ) SELECT max(id) FROM batch HAVING count(*) = 10000",
        )
        .bind(report)
        .bind(cursor)
        .fetch_optional(env.pool)
        .await?;
        if last.is_none() {
            return Ok(());
        }
        cursor = last;
    }
}

async fn delete_mappings(env: &Env<'_>, account: i64, limit: i64) -> Result<(), JobError> {
    if !sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT FROM accounts WHERE id = $1)")
        .bind(account)
        .fetch_one(env.pool)
        .await?
    {
        return Err(JobError::not_found("Account"));
    }
    loop {
        let result = sqlx::query(
            "DELETE FROM microsoft_sync_user_mappings WHERE id IN
             (SELECT id FROM microsoft_sync_user_mappings WHERE root_account_id = $1 LIMIT $2)",
        )
        .bind(account)
        .bind(limit)
        .execute(env.pool)
        .await?;
        if result.rows_affected() == 0 {
            return Ok(());
        }
    }
}

async fn flag_email_mappings(env: &Env<'_>, user: i64) -> Result<(), JobError> {
    if !sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT FROM users WHERE id = $1)")
        .bind(user)
        .fetch_one(env.pool)
        .await?
    {
        return Err(JobError::not_found("User"));
    }
    let accounts: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT id, settings FROM accounts WHERE id IN (
             SELECT account_id FROM user_account_associations WHERE user_id = $1 AND account_id = root_account_id
         )",
    )
    .bind(user)
    .fetch_all(env.pool)
    .await?;
    for (account, settings) in accounts {
        let Some(raw) = settings else { continue };
        let settings = yaml::decode(&raw).map_err(|e| JobError::new(e.ruby_message()))?;
        if matches!(
            settings.get("microsoft_sync_enabled"),
            None | Some(yaml::Value::Nil | yaml::Value::Bool(false))
        ) || settings
            .get("microsoft_sync_login_attribute")
            .and_then(yaml::Value::as_str)
            != Some("email")
        {
            continue;
        }
        sqlx::query(
            "UPDATE microsoft_sync_user_mappings SET needs_updating = true, updated_at = $3
             WHERE user_id = $1 AND root_account_id = $2",
        )
        .bind(user)
        .bind(account)
        .bind(env.now())
        .execute(env.pool)
        .await?;
    }
    Ok(())
}

async fn update_root_account_ids(env: &Env<'_>, user: i64) -> Result<(), JobError> {
    let (state, preferences, old): (String, Option<String>, Option<Vec<i64>>) =
        sqlx::query_as("SELECT workflow_state, preferences, root_account_ids FROM users WHERE id = $1")
            .bind(user)
            .fetch_optional(env.pool)
            .await?
            .ok_or_else(|| JobError::not_found("User"))?;
    let student_root: Option<i64> = if !fake_student_preference(preferences.as_deref())? {
        None
    } else {
        sqlx::query_scalar(
            "SELECT root_account_id FROM enrollments WHERE user_id = $1 AND type = 'StudentViewEnrollment' LIMIT 1",
        )
        .bind(user)
        .fetch_optional(env.pool)
        .await?
    };
    // `associated_shards` is only the default shard in OSS Switchman: a user
    // homed on another shard is looked up there by global id, and the ids
    // found are made relative to the user's shard
    const IPS: i64 = canvas_core::id::IDS_PER_SHARD;
    let login = env.login_pool();
    let default = canvas_db::default_shard_id(&login).await?;
    let home = env.shard_id().filter(|&s| default != 0 && s != default);
    let (lookup_pool, lookup_user) = match home {
        Some(s) => (&login, s * IPS + user),
        None => (env.pool, user),
    };
    let roots = if let Some(root) = student_root {
        vec![root]
    } else {
        // Deleted and pending users can have no live association rows.
        let found: Vec<i64> = sqlx::query_scalar(
            "SELECT account_id FROM user_account_associations WHERE user_id = $1 AND account_id = root_account_id
             UNION SELECT account_id FROM pseudonyms WHERE user_id = $1 AND ($2 OR workflow_state = 'deleted')
             UNION SELECT root_account_id FROM enrollments WHERE user_id = $1 AND ($2 OR workflow_state = 'deleted')
             UNION SELECT root_account_id FROM account_users WHERE user_id = $1 AND ($2 OR workflow_state = 'deleted')
             ORDER BY 1",
        )
        .bind(lookup_user)
        .bind(matches!(state.as_str(), "deleted" | "creation_pending"))
        .fetch_all(lookup_pool)
        .await?;
        match home {
            None => found,
            Some(s) => {
                let mut ids: Vec<i64> = found
                    .into_iter()
                    .map(|a| if a < IPS { default * IPS + a } else { a })
                    .map(|g| if g / IPS == s { g % IPS } else { g })
                    .collect();
                ids.sort_unstable();
                ids.dedup();
                ids
            }
        }
    };
    if old.as_ref() == Some(&roots) {
        return Ok(());
    }
    // `fake_student?` read `preferences`, whose reader stores `{}` when nil,
    // so `save!` writes it along with the ids.
    sqlx::query(
        "UPDATE users SET root_account_ids = $2, updated_at = $3, preferences = COALESCE(preferences, E'--- {}\\n') WHERE id = $1",
    )
    .bind(user)
    .bind(&roots)
    .bind(env.now())
    .execute(env.pool)
    .await?;
    sqlx::query("UPDATE communication_channels SET root_account_ids = $2 WHERE user_id = $1")
        .bind(user)
        .bind(&roots)
        .execute(env.pool)
        .await?;
    sqlx::query("UPDATE feature_flags SET root_account_ids = $2 WHERE context_type = 'User' AND context_id = $1")
        .bind(user)
        .bind(&roots)
        .execute(env.pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests;

async fn update_associations(env: &Env<'_>, mut users: Vec<i64>, instance: bool) -> Result<(), JobError> {
    use crate::ruby::{self, PerformableMethod, RubyJob, RubyOptions, Sender};
    users.sort_unstable();
    users.dedup();
    for batch in users.chunks(500) {
        let mut tx = env.pool.begin().await?;
        let rows: Vec<(i64, Option<String>, bool)> = sqlx::query_as(
            "SELECT id, preferences, EXISTS(SELECT FROM enrollments WHERE user_id = users.id AND type = 'StudentViewEnrollment')
             FROM users WHERE id = ANY($1) ORDER BY id")
            .bind(batch).fetch_all(&mut *tx).await?;
        if instance && rows.is_empty() {
            return Err(JobError::not_found("User"));
        }
        let mut gained = vec![];
        for (user, prefs, student_view) in rows {
            let fake = student_view && fake_student_preference(prefs.as_deref())?;
            let count = canvas_db::courses_rows::sync_user_account_associations(&mut tx, user, fake, env.now()).await?;
            gained.extend(std::iter::repeat_n(user, count));
        }
        tx.commit().await?;
        let login = env.login_pool();
        if gained.is_empty()
            || canvas_db::settings::get(&login, "sync_root_account_ids_on_user_records")
                .await?
                .is_some_and(|v| v != "true")
        {
            continue;
        }
        let shard = match env.shard_id() {
            Some(id) => id,
            None => canvas_db::default_shard_id(&login).await?,
        };
        let opts = RubyOptions {
            max_attempts: 5,
            shard_id: ruby::shard_id_from_default(shard),
            ..Default::default()
        };
        let mut conn = login.acquire().await?;
        for user in gained {
            let job = RubyJob::PerformableMethod(
                PerformableMethod::on_record("User", user, "update_root_account_ids").sender(Sender::SelfObject),
            );
            ruby::enqueue(&mut conn, &job, &opts, env.now())
                .await
                .map_err(|e| JobError::new(format!("{e:?}")))?;
        }
    }
    Ok(())
}

fn fake_student_preference(raw: Option<&str>) -> Result<bool, JobError> {
    let Some(raw) = raw else { return Ok(false) };
    let prefs = yaml::decode(raw).map_err(|e| JobError::new(e.ruby_message()))?;
    Ok(!matches!(
        prefs.get("fake_student"),
        None | Some(yaml::Value::Nil | yaml::Value::Bool(false))
    ))
}

async fn update_dashboards(env: &Env<'_>, account: i64) -> Result<(), JobError> {
    let (root, settings): (i64, Option<String>) =
        sqlx::query_as("SELECT COALESCE(NULLIF(root_account_id,0),id), settings FROM accounts WHERE id = $1")
            .bind(account)
            .fetch_optional(env.pool)
            .await?
            .ok_or_else(|| JobError::not_found("Account"))?;
    let settings =
        yaml::decode(settings.as_deref().unwrap_or("--- {}")).map_err(|e| JobError::new(e.ruby_message()))?;
    let default = settings.get("default_dashboard_view");
    let mut cursor = None;
    loop {
        let rows: Vec<(i64, String)> = sqlx::query_as(
            "SELECT id, preferences FROM users WHERE id IN (
                 SELECT user_id FROM pseudonyms WHERE account_id = $1 AND workflow_state <> 'deleted'
             ) AND preferences LIKE '%:dashboard_view:%' AND ($2::bigint IS NULL OR id > $2)
             ORDER BY id LIMIT 1000",
        )
        .bind(root)
        .bind(cursor)
        .fetch_all(env.pool)
        .await?;
        if rows.is_empty() {
            return Ok(());
        }
        for (id, raw) in rows {
            cursor = Some(id);
            let mut prefs = yaml::decode(&raw).map_err(|e| JobError::new(e.ruby_message()))?;
            let Some(view) = prefs.get("dashboard_view") else {
                continue;
            };
            if *view == yaml::Value::Nil || Some(view) == default {
                continue;
            }
            if let yaml::Value::Hash(entries) | yaml::Value::HashWithIndifferentAccess(entries) = &mut prefs {
                entries.retain(|(key, _)| !matches!(key, yaml::Value::Symbol(s) if s == "dashboard_view"));
                canvas_db::users_rows::update_user_preferences(env.pool, id, &yaml::encode(&prefs), env.now()).await?;
            }
        }
    }
}

async fn invalidate_mobile_tokens(env: &Env<'_>, call: &Call, account: i64) -> Result<(), JobError> {
    let root: bool = sqlx::query_scalar("SELECT root_account_id = 0 FROM accounts WHERE id = $1")
        .bind(account)
        .fetch_optional(env.pool)
        .await?
        .ok_or_else(|| JobError::not_found("Account"))?;
    let user = match call.keyword("user") {
        None | Some(RubyValue::Nil) => None,
        Some(value) => {
            let id = record(value, "User")?;
            if !sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT FROM users WHERE id = $1)")
                .bind(id)
                .fetch_one(env.pool)
                .await?
            {
                return Err(JobError::not_found("User"));
            }
            Some(id)
        }
    };
    if root {
        let skip = !matches!(
            call.keyword("skip_admins"),
            Some(RubyValue::Bool(false) | RubyValue::Nil)
        );
        canvas_db::users_rows::invalidate_mobile_tokens(env.pool, account, user, skip, env.now()).await?;
    }
    Ok(())
}
