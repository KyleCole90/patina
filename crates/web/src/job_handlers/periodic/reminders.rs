//! AccessToken.send_expiration_reminders. Dispatch through the normal message queue.
use super::{Env, JobError};
use canvas_db::notify_store::{self as ns, Rendered};
use canvas_web_core::{
    ctx::{Clock, Ctx, random_alnum},
    i18n, notifications as mail,
    redirect::html_escape,
};
use chrono::{NaiveDateTime, TimeDelta};

pub(super) async fn run(env: &Env<'_>) -> Result<(), JobError> {
    if !super::site_feature(env, "access_key_expiration_email").await? {
        return Ok(());
    }
    let Some(notification) = ns::notification_by_name(env.pool, "Access Token Expiring Soon").await? else {
        return Ok(());
    };
    let now = env.now();
    let start = (now + TimeDelta::days(7)).date().and_time(chrono::NaiveTime::MIN);
    let key = canvas_db::developer_keys::ensure_default(
        env.pool,
        &random_alnum(64),
        &random_alnum(40),
        &random_alnum(40),
        now,
    )
    .await?;
    let mut last = 0i64;
    loop {
        let rows:Vec<(i64,i64,i64,String,String,String,NaiveDateTime)>=sqlx::query_as(
 "SELECT t.id,u.id,t.root_account_id,COALESCE(u.name,''),COALESCE(t.purpose,''),COALESCE(t.token_hint,''),t.permanent_expires_at
 FROM access_tokens t JOIN users u ON u.id=t.user_id
 WHERE t.id>$1 AND t.developer_key_id=$2 AND t.workflow_state<>'deleted' AND t.permanent_expires_at>=$3 AND t.permanent_expires_at<$4 ORDER BY t.id LIMIT 1000")
 .bind(last).bind(key).bind(start).bind(start+TimeDelta::days(1)).fetch_all(env.pool).await?;
        if rows.is_empty() {
            return Ok(());
        }
        for (id, user, root, name, purpose, hint, expires) in rows {
            last = id;
            let plan = ns::plan_for(env.pool, &notification, &[user], &[], None, None, Some(now)).await?;
            // CommunicationChannel#set_root_account_ids saves the channel.
            // Populate a missing email confirmation code on that save only.
            for (channel, _) in &plan.channel_roots {
                sqlx::query("UPDATE communication_channels SET confirmation_code=$2
                    WHERE id=$1 AND confirmation_code IS NULL AND COALESCE(path_type,'email')='email'")
                    .bind(channel)
                    .bind(canvas_web_core::routes::auth::crypto::canvas_slug(None, 25))
                    .execute(env.pool)
                    .await?;
            }
            let account = canvas_db::accounts::find(env.pool, root)
                .await?
                .ok_or_else(|| JobError::not_found("Account"))?;
            let ctx = Ctx::for_service(super::super::app(), Clock::Frozen(now.and_utc()), account);
            let base = mail::base_url(&ctx);
            let zones = mail::Zones::load(env.pool, &[user], root)
                .await
                .map_err(|e| JobError::new(e.0))?;
            let zone = zones.of(user);
            let from = mail::outgoing_email_default_name(env.pool, root)
                .await
                .map_err(|e| JobError::new(e.0))?;
            let locale = plan.user_locales.get(&user).map_or("en", String::as_str);
            let date = i18n::datetime_string_event(locale, zone.utc_to_local(expires), zone.utc_to_local(now));
            let url = format!("{base}/profile/settings");
            let greeting = i18n::t_inferred(locale, "Hello %{name},", &[("name", &name)]);
            let text = i18n::t_inferred(
                locale,
                r#"This is an automated message to inform you that your user-generated access token in Canvas is set to expire in 7 days on %{expiration_date}. The token with hint %{token_hint} is listed with Purpose: %{purpose}. The expiration date cannot be extended, but you can generate a new token by going to your user settings and clicking "New Access Token" under the Approved Integrations section if needed."#,
                &[("expiration_date", &date), ("token_hint", &hint), ("purpose", &purpose)],
            );
            let link = i18n::t_inferred(locale, "Manage User Settings", &[]);
            let inner = format!(
                "\n<p>{}</p>\n\n<p>\n  {}\n</p>\n\n<div>\n  <a href=\"{}\">\n    {}\n  </a>\n</div>\n",
                html_escape(&greeting),
                html_escape(&text),
                html_escape(&url),
                html_escape(&link)
            );
            let message = Rendered {
                subject: i18n::t_inferred(locale, "Your Canvas access token will expire in 7 days", &[]),
                body: format!("\n{greeting}\n\n{text}\n\n{url}\n"),
                html_body: mail::layout_with_profile(&base, locale, &inner, None, false),
                url: Some(url),
                from_name: Some(from),
                reply_to_name: None,
            };
            ns::write(
                env.pool,
                &notification,
                &plan,
                "AccessToken",
                id,
                Some(root),
                &vec![message; plan.deliveries.len()],
                now,
            )
            .await?;
        }
    }
}
