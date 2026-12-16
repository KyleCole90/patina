use super::{
    Call, Env, JobError, PerformableMethod, R, RubyJob, RubyOptions, job_error, record, ruby,
    service_call,
};
use canvas_db::{
    accounts_ext_rows as db,
    notify_store::{self as ns, Rendered},
};
use canvas_web_core::{i18n, notifications as mail};

async fn recipients(env: &Env<'_>, id: i64, account: i64, root: i64) -> Result<Vec<i64>, JobError> {
    let mut accounts =
        canvas_db::calendar_rows::sub_account_ids_recursive(env.pool, account).await?;
    accounts.push(account);
    // AccountNotification.applicable_user_ids_for_account_and_roles. Null
    // roles select people with no current enrollment in any account.
    Ok(sqlx::query_scalar("WITH selected AS (
        SELECT CASE WHEN r.workflow_state='built_in' THEN COALESCE(local.id,r.id) ELSE r.id END AS role_id
        FROM account_notification_roles nr LEFT JOIN roles r ON r.id=nr.role_id
        LEFT JOIN roles local ON local.name=r.name AND local.root_account_id=$3 AND local.workflow_state='built_in'
        WHERE nr.account_notification_id=$1 AND nr.workflow_state<>'deleted'
    ), enrolled AS (
        SELECT e.user_id,e.role_id,e.course_id FROM enrollments e JOIN enrollment_states es ON es.enrollment_id=e.id
        WHERE es.restricted_access=false AND es.state IN ('active','invited','pending_invited','pending_active')
    ), recipients AS (
        SELECT e.user_id FROM enrolled e JOIN courses c ON c.id=e.course_id
        WHERE c.workflow_state<>'deleted' AND c.account_id=ANY($2)
            AND (NOT EXISTS(SELECT 1 FROM selected) OR e.role_id IN (SELECT role_id FROM selected))
        UNION SELECT au.user_id FROM account_users au WHERE au.workflow_state<>'deleted' AND au.account_id=ANY($2)
            AND (NOT EXISTS(SELECT 1 FROM selected) OR au.role_id IN (SELECT role_id FROM selected))
        UNION SELECT a.user_id FROM user_account_associations a WHERE a.account_id=ANY($2)
            AND EXISTS(SELECT 1 FROM selected WHERE role_id IS NULL) AND NOT EXISTS(SELECT 1 FROM enrolled e WHERE e.user_id=a.user_id)
    ) SELECT user_id FROM recipients WHERE user_id NOT IN (
        SELECT p.user_id FROM pseudonyms p JOIN recipients r ON r.user_id=p.user_id
        WHERE p.workflow_state<>'deleted' GROUP BY p.user_id HAVING bool_and(p.workflow_state='suspended')
    ) ORDER BY user_id").bind(id).bind(accounts).bind(root).fetch_all(env.pool).await?)
}

pub(super) async fn broadcast(env: &Env<'_>, call: &Call) -> Result<(), JobError> {
    let id = record(&call.receiver, "AccountNotification")?;
    let (account,name):(i64,String)=sqlx::query_as("SELECT a.id,a.name FROM accounts a JOIN account_notifications n ON n.account_id=a.id WHERE n.id=$1")
        .bind(id).fetch_optional(env.pool).await?.ok_or_else(||JobError::not_found("AccountNotification"))?;
    let Some(item) = db::find_account_notification(env.pool, account, id).await? else {
        return Ok(());
    };
    let now = env.now();
    if !item.send_message
        || item.messages_sent_at.is_some()
        || item.start_at >= now.into()
        || item.end_at <= now.into()
    {
        return Ok(());
    }
    let root = item
        .account_root_account_id
        .filter(|id| *id > 0)
        .unwrap_or(account);
    let users = recipients(env, id, account, root).await?;
    let notification = ns::notification_by_name(env.pool, "Account Notification").await?;
    for batch in users.chunks(1000) {
        if let Some(n) = &notification {
            if env.local {
                render(env, &item, root, &name, batch).await?;
            } else {
                let keys = batch
                    .iter()
                    .map(|uid| R::Str(format!("user_{uid}")))
                    .collect();
                let job = RubyJob::PerformableMethod(
                    PerformableMethod::on_class("DelayedNotification", "process").args(vec![
                        call.receiver.clone(),
                        R::ActiveRecord {
                            class: "Notification".into(),
                            id: n.id,
                        },
                        R::Array(keys),
                        R::Nil,
                    ]),
                );
                let opts = RubyOptions {
                    priority: 30,
                    shard_id: call.shard_id,
                    ..Default::default()
                };
                let mut conn = env.pool.acquire().await?;
                ruby::enqueue(&mut conn, &job, &opts, now)
                    .await
                    .map_err(|e| JobError::new(format!("queue announcement: {e:?}")))?;
            }
        }
        // The notification save also runs the alert callback.
        let mut conn = env.pool.acquire().await?;
        db::insert_announcement_alerts(&mut conn, id, now).await?;
    }
    let mut tx = env.pool.begin().await?;
    sqlx::query("UPDATE account_notifications SET messages_sent_at=$2,updated_at=$2 WHERE id=$1")
        .bind(id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    db::insert_announcement_alerts(&mut tx, id, now).await?;
    tx.commit().await?;
    Ok(())
}

async fn render(
    env: &Env<'_>,
    item: &db::AccountNotificationRow,
    root: i64,
    name: &str,
    users: &[i64],
) -> Result<(), JobError> {
    let Some((n, plan)) = mail::plan(env.pool, "Account Notification", users, root)
        .await
        .map_err(job_error)?
    else {
        return Ok(());
    };
    let call = service_call(env, root).await?;
    let base = mail::base_url(&call.ctx);
    let url = format!("{base}/");
    let message = item.message.as_deref().unwrap_or_default();
    let text = canvas_a11y::html_text::message_text(message, &base)
        .map_err(|e| JobError::new(format!("announcement text: {e:?}")))?;
    let html = canvas_a11y::sanitize::html_to_simple_html(message, true, &base)
        .map_err(|e| JobError::new(format!("announcement HTML: {e:?}")))?;
    let render = |uid: &i64| {
        let locale = plan.user_locales.get(uid).map_or("en", String::as_str);
        let label = i18n::before_label(locale, item.subject.as_deref().unwrap_or_default());
        let action = i18n::t(
            locale,
            "messages.account_notification.email.html.link",
            "View Announcement on Dashboard",
            &[],
        );
        let footer = format!("<a href=\"{url}\">\n    {action}\n  </a>");
        Rendered {
            subject: format!("{label} {name}"),
            body: mail::with_footer_loc(&base, locale, &format!("\n{text}\n\n{url}\n")),
            html_body: mail::layout_loc(&base, locale, &format!("\n{html}\n"), Some(&footer)),
            url: Some(url.clone()),
            from_name: Some("Instructure Canvas".into()),
            reply_to_name: None,
        }
    };
    let deliveries: Vec<_> = plan.deliveries.iter().map(|d| render(&d.user_id)).collect();
    mail::write_notice(
        env.pool,
        &n,
        &plan,
        ("AccountNotification", item.id),
        Some(root),
        &deliveries,
        env.now(),
        |uid| mail::email_summary(&base, render(&uid)),
    )
    .await
    .map_err(job_error)
}
