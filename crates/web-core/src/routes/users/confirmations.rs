//! The part of `routes::users::confirmations` other areas use; the rest is in
//! rust/crates/web-users/src/routes/users/confirmations.rs.

use canvas_db::confirmations_store::{self as db, ConfirmChannel, ConfirmMessage, ConfirmUser};
use canvas_policy::facts::Settings;
use crate::api::Fallback;
use crate::redirect::html_escape;

/// The broadcast policy's dispatch for this channel, rendered; `None` when no
/// dispatch fires or Rails has no such notification.
pub async fn message(ctx: &crate::Ctx, user: &ConfirmUser, cc: &ConfirmChannel) -> Result<Option<ConfirmMessage>, Fallback> {
    let path_type = if cc.path_type == "personal_email" { "email" } else { cc.path_type.as_str() };
    let unconfirmed = cc.workflow_state == "unconfirmed";
    let pending = matches!(user.workflow_state.as_str(), "pre_registered" | "creation_pending");
    let name = match path_type {
        "email" if cc.workflow_state == "active" || (unconfirmed && pending) => "Confirm Registration",
        "email" if unconfirmed && user.workflow_state == "registered" => "Confirm Email Communication Channel",
        "sms" | "slack" if unconfirmed && user.workflow_state != "creation_pending" => "Confirm SMS Communication Channel",
        _ => return Ok(None),
    };
    render_message(ctx, user, cc, name, ctx.domain_root_account.id).await
}

pub async fn render_message(
    ctx: &crate::Ctx,
    user: &ConfirmUser,
    cc: &ConfirmChannel,
    name: &str,
    root: i64,
) -> Result<Option<ConfirmMessage>, Fallback> {
    let pool = ctx.app.db.default_pool();
    let path_type = if cc.path_type == "personal_email" { "email" } else { cc.path_type.as_str() };
    let Some(n) = canvas_db::notify_store::notification_by_name(pool, name).await? else {
        return Ok(None);
    };
    let locale = user.locale.as_deref().filter(|l| !l.is_empty()).unwrap_or("en");
    let t = |key: &str, default: &str, vars: &[(&str, &str)]| {
        crate::i18n::t(locale, &format!("messages.{key}"), default, vars)
    };
    let settings = canvas_db::notify_store::account_settings(pool, root).await?;
    let from_name = Settings::parse(settings.as_deref())
        .str("outgoing_email_default_name")
        .filter(|s| !s.is_empty())
        .unwrap_or("Instructure Canvas")
        .to_string();
    let code = cc.confirmation_code.as_deref().unwrap_or_default();
    let base = crate::notifications::base_url(ctx);
    let website = base.trim_start_matches("http://").to_string();
    let common = |subject: String, body: String, html_body: Option<String>, url: Option<String>, path_type| ConfirmMessage {
        notification: n.clone(),
        path_type,
        rendered: canvas_db::notify_store::Rendered {
            subject,
            body,
            html_body: html_body.unwrap_or_default(),
            url,
            from_name: Some(from_name.clone()),
            reply_to_name: None,
        },
        root_account_id: root,
    };
    Ok(Some(if name == "Merge Email Communication Channel" {
        let link = format!("{base}/register/{code}");
        let vars = [("host", website.as_str())];
        let subject = t("merge_email_communication_channel.email.subject", "New Canvas Account", &[]);
        let text = "An account has been created for you at %{host}, but you already have a Canvas account.";
        let sentence = t("merge_email_communication_channel.email.body",
            &format!("{text}  If you would like to merge them together, please visit the following url:\n"), &vars);
        let paragraph = t("merge_email_communication_channel.email.html.account_created", text, &vars);
        let merge = crate::i18n::t_wrapped(
            locale, "messages.merge_email_communication_channel.email.html.merge2",
            "If you would like to merge them together, *click here*", &[],
            &[&format!(r#"<a href="{}">\1</a>"#, html_escape(&link))],
        );
        let inner = format!("<p>{}</p>\n<p>{merge}</p>\n", html_escape(&paragraph));
        let html = crate::notifications::layout_loc(&base, locale, &inner, None);
        common(subject, format!("{sentence}{link}\n"), Some(html), Some(link), "email")
    } else if matches!(name, "Pseudonym Registration" | "Pseudonym Registration Done") {
        let done = name == "Pseudonym Registration Done";
        let key = if done { "pseudonym_registration_done" } else { "pseudonym_registration" };
        let account = canvas_db::accounts_rows::find_account(pool, root).await?.ok_or(Fallback::NOT_FOUND)?;
        let account = account.name.as_deref().unwrap_or_default();
        let vars = [("account", account)];
        let link = if done { format!("{base}/profile") } else { format!("{base}/register/{code}") };
        let text = if done { "You have been registered for a Canvas account at %{account}!  " } else {
            "You have been registered for a Canvas account at %{account}!  Before you can log in and start using Canvas, you'll need to finish the configuration process."
        };
        if matches!(path_type, "sms" | "slack") {
            let first = t(&format!("{key}.sms.body"), text, &vars);
            let last = if done { "Visit the following url to access your account %{link}" }
                else { "Click the following url to finish the registration process: %{link}" };
            let last = t(&format!("{key}.sms.link"), last, &[("link", &link)]);
            let subject = crate::i18n::t(locale, "message.default_subject", "Canvas Alert", &[]);
            common(subject, format!("\n{first}\n\n{last}\n"), None, Some(link), if path_type == "slack" { "slack" } else { "sms" })
        } else {
            let subject = if done { "Canvas Registration Complete" } else { "Finish Registration: Canvas" };
            let subject = t(&format!("{key}.email.subject"), subject, &[]);
            let details = if done { "Visit the following url to access your account:" }
                else { "To finish the registration process, please visit the following url:" };
            let details = t(&format!("{key}.email.link_message"), details, &[]);
            let sentence = t(&format!("{key}.email.body"), text, &vars);
            let label = if done { "Click here to access your account" } else { "Click here to finish the registration process" };
            let label = t(&format!("{key}.email.html.link"), label, &[]);
            let paragraph = t(&format!("{key}.email.html.body"), text.trim_end(), &vars);
            let anchor = format!("<a href=\"{}\">\n  {}\n</a>", html_escape(&link), html_escape(&label));
            let paragraph = format!("<p>{}</p>", html_escape(&paragraph));
            let inner = if done { format!("\n{paragraph}\n\n{anchor}\n") } else { format!("\n{anchor}\n\n{paragraph}\n") };
            let html = crate::notifications::layout_with_profile(&base, locale, &inner, None, done);
            let prefix = if done { "\n" } else { "\n\n" };
            common(subject, format!("{prefix}{sentence}\n\n{details}\n{link}\n"), Some(html), Some(link), "email")
        }
    } else if name == "Confirm Registration" {
        let account = db::registration_settings(pool, user.id, &cc.path).await?;
        let settings = Settings::parse(account.as_deref());
        let product = settings.str("product_name").map(str::to_string)
            .unwrap_or_else(|| crate::i18n::t(locale, "product_name", "Canvas", &[]));
        let short_name = user.short_name.as_deref().or(user.name.as_deref()).unwrap_or("");
        let vars = [("product_name", product.as_str()), ("user", short_name), ("website", website.as_str())];
        let link = format!("{base}/register/{code}");
        let subject = t("confirm_registration.email.subject", "Confirm Registration: %{product_name}", &vars);
        let text = "Thank you for registering with %{product_name}!  This email is confirmation that the user %{user} is registering for a new account at %{website}.";
        let sentence = t("confirm_registration.email.body", text, &vars);
        let details = t("confirm_registration.email.details", "To finish the registration process, please visit the following url:", &[]);
        let body = format!("\n{sentence}\n\n{details}\n{link}\n");
        let label = t("confirm_registration.email.html.link", "Click here to finish the registration process", &[]);
        let paragraph = t("confirm_registration.email.html.body", text, &vars);
        let inner = format!(
            "\n<a href=\"{}\">\n  {}\n</a>\n\n<p>{}</p>\n",
            html_escape(&link), html_escape(&label), html_escape(&paragraph),
        );
        let html = crate::notifications::layout_loc(&base, locale, &inner, None);
        common(subject, body, Some(html), Some(link), "email")
    } else if path_type == "email" {
        let link = format!("{base}/register/{code}");
        let vars = [("email", cc.path.as_str()), ("website", website.as_str())];
        let text = "The email address: %{email} is being added to a Canvas account registered at %{website}.";
        let reject = "To prevent this address from being registered, please disregard this email.";
        let sentence = t("confirm_email_communication_channel.email.body", &format!("{text}\n\n{reject}"), &vars);
        let details = t("confirm_email_communication_channel.email.details", "To confirm this registration, please visit the following url:", &[]);
        let body = format!("\n{sentence}\n\n{details}\n{link}\n");
        let sentence = t("confirm_email_communication_channel.email.html.body", text, &vars);
        let reject = t("confirm_email_communication_channel.email.html.reject_message", reject, &[]);
        let inner = format!("\n<p>\n{}\n</p>\n\n{}\n", html_escape(&sentence), html_escape(&reject));
        let label = t("confirm_email_communication_channel.email.html.details", "Click here to confirm this registration", &[]);
        let footer = format!("<a href=\"{}\">\n    {}\n  </a>", html_escape(&link), html_escape(&label));
        let html = crate::notifications::layout_loc(&base, locale, &inner, Some(&footer));
        let subject = t("confirm_email_communication_channel.email.subject", "Confirm Email: Canvas", &[]);
        common(subject, body, Some(html), Some(link), "email")
    } else {
        // Message#parse! falls back to the SMS template for Slack.
        let text = t(
            "confirm_sms_communication_channel.sms.body",
            "Confirm Canvas registration w/ code %{confirmation_code} for %{user} by visiting\n%{website}",
            &[("confirmation_code", code), ("user", user.name.as_deref().unwrap_or("")), ("website", &website)],
        );
        let subject = crate::i18n::t(locale, "message.default_subject", "Canvas Alert", &[]);
        common(subject, format!("{text}\n"), None, None, if path_type == "slack" { "slack" } else { "sms" })
    }))
}
