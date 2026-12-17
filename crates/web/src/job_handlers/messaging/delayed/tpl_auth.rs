//! Group 1 notification templates: auth, registration, tokens, pseudonyms,
//! account users, 2FA, and DSR exports (18 templates).

use canvas_jobs::worker::JobError;
use canvas_web_core::redirect::html_escape;
use sqlx::FromRow;

use super::ctx::{PathKind, RenderCtx, RenderedParts, format_long_date, readable_role_type};

pub(super) async fn render(
    c: &RenderCtx<'_>,
    slug: &str,
    path: PathKind,
) -> Result<Option<RenderedParts>, JobError> {
    let out = match slug {
        "2fa" => render_2fa(c, path),
        "access_token_created_on_behalf_of_user" => render_token_created_behalf(c, path),
        "access_token_deleted" => render_token_deleted(c, path),
        "manually_created_access_token_created" => render_token_created_manual(c, path),
        "access_token_expiring_soon" => render_token_expiring(c, path).await?,
        "account_user_notification" => render_account_user_notification(c, path).await?,
        "account_user_registration" => render_account_user_registration(c, path).await?,
        "confirm_email_communication_channel" => render_confirm_email(c, path).await?,
        "confirm_registration" => render_confirm_registration(c, path).await?,
        "confirm_sms_communication_channel" => render_confirm_sms(c, path).await?,
        "dsr_request" => render_dsr_request(c, path),
        "forgot_password" => render_forgot_password(c, path).await?,
        "merge_email_communication_channel" => render_merge_email(c, path).await?,
        "new_account_user" => render_new_account_user(c, path).await?,
        "new_user" => render_new_user(c, path).await?,
        "pseudonym_registration" => render_pseudonym_registration(c, path).await?,
        "pseudonym_registration_done" => render_pseudonym_registration_done(c, path).await?,
        "pseudonym_suspended_after_failed_login" => render_pseudonym_suspended(c, path).await?,
        _ => return Ok(None),
    };
    Ok(Some(out))
}

fn render_2fa(c: &RenderCtx<'_>, path: PathKind) -> RenderedParts {
    let code = c.data.string("verification_code").unwrap_or_default();
    let text = format!(
        "Your Canvas verification code is {code}\n\n\nFor improved login experience and security, you can reconfigure Multi-Factor\nAuthentication (MFA) to use an OTP authentication app by following this guide\nunder the \"Verify via Authenticator App\" section:\nhttps://community.canvaslms.com/t5/Student-Guide/How-do-I-set-up-multi-factor-authentication-for-my-user-account/ta-p/524#verify-via-authenticator-app"
    );
    let subject = "Canvas Alert".to_owned();
    if path != PathKind::Email {
        return c.wrap_plain(subject, None, text);
    }
    let html = format!(
        "<p>\nYour Canvas verification code is <b>{}</b>\n</p>\n\n<p>\nFor improved login experience and security, you can reconfigure Multi-Factor\nAuthentication (MFA) to use an OTP authentication app by following <a href=\"https://community.canvaslms.com/t5/Student-Guide/How-do-I-set-up-multi-factor-authentication-for-my-user-account/ta-p/524#verify-via-authenticator-app\">\nthis guide</a> under the \"Verify via Authenticator App\" section.\n</p>\n",
        html_escape(&code)
    );
    c.wrap_email(subject, None, &text, Some(&html), None, false)
}

fn render_token_created_behalf(c: &RenderCtx<'_>, path: PathKind) -> RenderedParts {
    let link = c.settings_profile_url();
    let subject = "Access Token Created or Regenerated".to_owned();
    let line = "A Canvas security token was just generated for your account by someone else. Before it can be used, the token needs to be activated by you here:";
    match path {
        PathKind::Sms | PathKind::Slack => c.wrap_plain(
            "Canvas Alert".into(),
            Some(link.clone()),
            format!("\n{line}\n{link}\n"),
        ),
        PathKind::Summary => c.wrap_plain(
            "Canvas Alert".into(),
            Some(link.clone()),
            format!(
                "\nA Canvas security token was just generated for your account by someone else. If you requested a user token, no further action is necessary. Before it can be used, the token needs to be activated by you here:\n{link}\n"
            ),
        ),
        PathKind::Push => c.wrap_plain(subject, Some(link.clone()), format!("\n\n{line}\n{link}\n")),
        PathKind::Email => {
            let text = format!("\n\n{line}\n{link}\n");
            let html = format!(
                "\n\n\n{line}\n\n<div>\n  <a href=\"{}\">\n    Manage User Settings\n  </a>\n</div>\n",
                html_escape(&link)
            );
            c.wrap_email(subject, Some(link), &text, Some(&html), None, true)
        }
    }
}

fn render_token_deleted(c: &RenderCtx<'_>, path: PathKind) -> RenderedParts {
    let link = c.settings_profile_url();
    let subject = "Access Token Deleted".to_owned();
    let line = "A Canvas security token was just deleted for your account by you or an account admin. You can view and interact with any remaining tokens here:";
    match path {
        PathKind::Sms | PathKind::Slack | PathKind::Summary => {
            c.wrap_plain("Canvas Alert".into(), Some(link.clone()), format!("\n{line}\n{link}\n"))
        }
        PathKind::Push => c.wrap_plain(subject, Some(link.clone()), format!("\n\n{line}\n{link}\n")),
        PathKind::Email => {
            let text = format!("\n\n{line}\n{link}\n");
            let html = format!(
                "\n\n\n{line}\n\n<div>\n  <a href=\"{}\">\n    Manage User Settings\n  </a>\n</div>\n",
                html_escape(&link)
            );
            c.wrap_email(subject, Some(link), &text, Some(&html), None, true)
        }
    }
}

fn render_token_created_manual(c: &RenderCtx<'_>, path: PathKind) -> RenderedParts {
    let link = c.settings_profile_url();
    let subject = "Access Token Created or Regenerated".to_owned();
    let line = "A Canvas security token was just generated for your account. If you requested a user token, no further action is necessary. If you did not request a token or would like to manage your canvas access tokens, you can do so here:";
    match path {
        PathKind::Sms | PathKind::Slack | PathKind::Summary => {
            c.wrap_plain("Canvas Alert".into(), Some(link.clone()), format!("\n{line}\n{link}\n"))
        }
        PathKind::Push => c.wrap_plain(subject, Some(link.clone()), format!("\n\n{line}\n{link}\n")),
        PathKind::Email => {
            let text = format!("\n\n{line}\n{link}\n");
            let html = format!(
                "\n\n\n{line}\n\n<div>\n  <a href=\"{}\">\n    Manage User Settings\n  </a>\n</div>\n",
                html_escape(&link)
            );
            c.wrap_email(subject, Some(link), &text, Some(&html), None, true)
        }
    }
}

#[derive(FromRow)]
struct AccessTokenRow {
    purpose: Option<String>,
    token_hint: Option<String>,
    permanent_expires_at: Option<chrono::NaiveDateTime>,
    user_name: Option<String>,
}

async fn render_token_expiring(c: &RenderCtx<'_>, path: PathKind) -> Result<RenderedParts, JobError> {
    let row = sqlx::query_as::<_, AccessTokenRow>(
        "SELECT t.purpose, t.token_hint, t.permanent_expires_at, u.name AS user_name
           FROM access_tokens t LEFT JOIN users u ON u.id = t.user_id
          WHERE t.id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("AccessToken"))?;
    let link = c.settings_profile_url();
    let subject = "Your Canvas access token will expire in 7 days".to_owned();
    let purpose = row.purpose.unwrap_or_default();
    let hint = row.token_hint.unwrap_or_default();
    let uname = row.user_name.unwrap_or_default();
    let exp = row
        .permanent_expires_at
        .map(|dt| c.datetime_string(dt))
        .unwrap_or_default();
    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            subject,
            None,
            format!("\nYour Canvas access token (Purpose: {purpose}) will expire on {exp}. Visit your user settings to generate a new token if needed.\n"),
        )),
        PathKind::Summary => Ok(c.wrap_plain(
            subject,
            None,
            format!("\nYour Canvas access token (Purpose: {purpose}) will expire on {exp}.\n"),
        )),
        _ => {
            let msg = format!(
                "This is an automated message to inform you that your user-generated access token in Canvas is set to expire in 7 days on {exp}. The token with hint {hint} is listed with Purpose: {purpose}. The expiration date cannot be extended, but you can generate a new token by going to your user settings and clicking \"New Access Token\" under the Approved Integrations section if needed."
            );
            let text = format!("\n\nHello {uname},\n\n{msg}\n\n{link}\n");
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let html = format!(
                "\n\n\n<p>Hello {},</p>\n\n<p>\n  {}\n</p>\n\n<div>\n  <a href=\"{}\">\n    Manage User Settings\n  </a>\n</div>\n",
                html_escape(&uname),
                html_escape(&msg),
                html_escape(&link),
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), None, true))
        }
    }
}

#[derive(FromRow)]
struct AccountUserRow {
    account_id: i64,
    account_name: String,
    role_name: Option<String>,
    base_role_type: Option<String>,
    user_name: String,
    user_email: Option<String>,
    confirmation_code: Option<String>,
    unique_id: Option<String>,
}

async fn load_account_user(c: &RenderCtx<'_>) -> Result<AccountUserRow, JobError> {
    sqlx::query_as::<_, AccountUserRow>(
        "SELECT au.account_id, COALESCE(a.name, '') AS account_name,
                r.name AS role_name, r.base_role_type,
                COALESCE(u.name, '') AS user_name,
                (SELECT path FROM communication_channels WHERE user_id = au.user_id AND workflow_state <> 'retired' ORDER BY position, id LIMIT 1) AS user_email,
                (SELECT confirmation_code FROM communication_channels WHERE user_id = au.user_id AND workflow_state <> 'retired' ORDER BY position, id LIMIT 1) AS confirmation_code,
                (SELECT unique_id FROM pseudonyms WHERE user_id = au.user_id AND workflow_state <> 'deleted' ORDER BY position, id LIMIT 1) AS unique_id
           FROM account_users au
           JOIN accounts a ON a.id = au.account_id
           JOIN users u ON u.id = au.user_id
           LEFT JOIN roles r ON r.id = au.role_id
          WHERE au.id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("AccountUser"))
}

async fn render_account_user_notification(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let row = load_account_user(c).await?;
    let link = format!("{}/accounts/{}", c.base_url, row.account_id);
    let subject = "Account Admin Notification".to_owned();
    let role = readable_role_type(
        row.role_name.as_deref(),
        row.base_role_type.as_deref().unwrap_or("AccountAdmin"),
    );
    let website = c.context_host(Some(row.account_id)).await;
    let sentence = format!(
        "You've been given an account role for the {} account at {website}. Role type: {role}.",
        row.account_name
    );
    let text = format!("\n\n{sentence}\n\nVisit the account page here:\n{link}\n");
    if path != PathKind::Email {
        return Ok(c.wrap_plain(subject, Some(link), text));
    }
    let footer = format!("<a href=\"{}\">\n    Visit the account page\n  </a>", html_escape(&link));
    let html = format!("\n\n\n<p>\n  {}\n</p>\n\n", html_escape(&sentence));
    Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
}

async fn render_account_user_registration(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let row = load_account_user(c).await?;
    let code = row.confirmation_code.as_deref().unwrap_or_default();
    let link = c.reg_confirm_url(code, None);
    let subject = "Canvas Account Admin Invitation".to_owned();
    let role = readable_role_type(
        row.role_name.as_deref(),
        row.base_role_type.as_deref().unwrap_or("AccountAdmin"),
    );
    let website = c.context_host(Some(row.account_id)).await;
    let sentence = format!(
        "You've been given an account role for the {} account at {website}. Role type: {role}.",
        row.account_name
    );
    let email = row.user_email.as_deref().unwrap_or_default();
    let login = row.unique_id.as_deref().unwrap_or("none");
    let user_line = if email != login {
        format!("Username: {login}")
    } else {
        String::new()
    };
    let text = format!(
        "\n\n{sentence}\n\nName: {}\nEmail: {email}\n{user_line}\n\nYou'll need to register with Canvas before you can participate as an account admin.  You can finish the registration process here:\n{link}\n",
        row.user_name
    );
    if path != PathKind::Email {
        return Ok(c.wrap_plain(subject, Some(link), text));
    }
    let login_row = if email != login {
        format!(
            "\n    <tr>\n        <td style=\"padding-right: 10px;\">Username:</td>\n        <td style=\"font-weight: bold;\">{}</td>\n    </tr>\n",
            html_escape(login)
        )
    } else {
        String::new()
    };
    let html = format!(
        "\n\n<a href=\"{}\">\n  Click here to finish the registration process\n</a>\n\n\n<p>\n    {}\n</p>\n\n<table border=\"0\" style=\"font-size: 14px; color: #444444;\n    font-family: 'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif';\n    border-collapse: collapse;\">\n  <tr>\n      <td style=\"padding-right: 10px;\">Name:</td>\n      <td style=\"font-weight: bold;\">{}</td>\n  </tr>\n  <tr>\n      <td style=\"padding-right: 10px\">Email:</td>\n      <td style=\"font-weight: bold;\">{}</td>\n  </tr>{login_row}\n</table>\n\n<p>You&#39;ll need to register with Canvas before you can participate as an account admin.</p>\n\n",
        html_escape(&link),
        html_escape(&sentence),
        html_escape(&row.user_name),
        html_escape(email),
    );
    Ok(c.wrap_email(subject, Some(link), &text, Some(&html), None, false))
}

#[derive(FromRow)]
struct ChannelRow {
    path: String,
    confirmation_code: Option<String>,
    user_id: i64,
    pseudonym_id: Option<i64>,
    user_name: String,
    user_short_name: Option<String>,
    user_state: String,
}

async fn load_channel(c: &RenderCtx<'_>) -> Result<ChannelRow, JobError> {
    sqlx::query_as::<_, ChannelRow>(
        "SELECT cc.path, cc.confirmation_code, cc.user_id, cc.pseudonym_id,
                COALESCE(u.name, '') AS user_name, u.short_name AS user_short_name,
                u.workflow_state AS user_state
           FROM communication_channels cc
           JOIN users u ON u.id = cc.user_id
          WHERE cc.id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("CommunicationChannel"))
}

async fn render_confirm_email(c: &RenderCtx<'_>, path: PathKind) -> Result<RenderedParts, JobError> {
    let cc = load_channel(c).await?;
    let code = cc.confirmation_code.as_deref().unwrap_or_default();
    let link = c.reg_confirm_url(code, None);
    let subject = "Confirm Email: Canvas".to_owned();
    let website = c.data.str("from_host").unwrap_or(&c.host);
    let text = format!(
        "\n\nThe email address: {} is being added to a Canvas account registered at {website}.\n\nTo prevent this address from being registered, please disregard this email.\n\n\nTo confirm this registration, please visit the following url:\n{link}\n",
        cc.path
    );
    if path != PathKind::Email {
        return Ok(c.wrap_plain(subject, Some(link), text));
    }
    let footer = format!(
        "<a href=\"{}\">\n    Click here to confirm this registration\n  </a>",
        html_escape(&link)
    );
    let html = format!(
        "\n\n\n<p>\nThe email address: {} is being added to a Canvas account registered at {}.\n</p>\n\nTo prevent this address from being registered, please disregard this email.\n",
        html_escape(&cc.path),
        html_escape(website)
    );
    Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
}

#[derive(FromRow)]
struct PseudonymInfo {
    id: i64,
    unique_id: String,
    account_id: i64,
    account_name: String,
    account_display_name: Option<String>,
    account_settings: Option<String>,
    crypted_password: Option<String>,
    auth_provider_id: Option<i64>,
    cc_code: Option<String>,
    user_id: i64,
    user_short_name: Option<String>,
    user_name: String,
    user_state: String,
}

async fn load_pseudonym_context(c: &RenderCtx<'_>) -> Result<PseudonymInfo, JobError> {
    let query = if c.asset_class == "Pseudonym" {
        "SELECT p.id, p.unique_id, p.account_id, COALESCE(a.name, '') AS account_name,
                a.name AS account_display_name, a.settings AS account_settings,
                p.crypted_password, p.authentication_provider_id AS auth_provider_id,
                COALESCE(cc.confirmation_code,
                  (SELECT confirmation_code FROM communication_channels WHERE user_id = p.user_id AND workflow_state <> 'retired' ORDER BY position, id LIMIT 1)) AS cc_code,
                p.user_id, u.short_name AS user_short_name, COALESCE(u.name, '') AS user_name,
                u.workflow_state AS user_state
           FROM pseudonyms p
           JOIN accounts a ON a.id = p.account_id
           JOIN users u ON u.id = p.user_id
           LEFT JOIN communication_channels cc ON cc.id = p.communication_channel_id
          WHERE p.id = $1"
    } else {
        "SELECT COALESCE(p.id, 0) AS id, COALESCE(p.unique_id, '') AS unique_id,
                COALESCE(p.account_id, 0) AS account_id, COALESCE(a.name, '') AS account_name,
                a.name AS account_display_name, a.settings AS account_settings,
                p.crypted_password, p.authentication_provider_id AS auth_provider_id,
                cc.confirmation_code AS cc_code,
                cc.user_id, u.short_name AS user_short_name, COALESCE(u.name, '') AS user_name,
                u.workflow_state AS user_state
           FROM communication_channels cc
           JOIN users u ON u.id = cc.user_id
           LEFT JOIN pseudonyms p ON p.id = COALESCE(cc.pseudonym_id,
             (SELECT id FROM pseudonyms WHERE user_id = cc.user_id AND workflow_state <> 'deleted' ORDER BY position, id LIMIT 1))
           LEFT JOIN accounts a ON a.id = p.account_id
          WHERE cc.id = $1"
    };
    sqlx::query_as::<_, PseudonymInfo>(query)
        .bind(c.asset_id)
        .fetch_optional(c.pool)
        .await?
        .ok_or_else(|| JobError::not_found(c.asset_class))
}

async fn render_confirm_registration(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let info = load_pseudonym_context(c).await?;
    let product_name = "Canvas".to_owned();
    let code = info.cc_code.as_deref().unwrap_or_default();
    let link = c.reg_confirm_url(code, None);
    let subject = format!("Confirm Registration: {product_name}");
    let short_name = info
        .user_short_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&info.user_name);
    let website = c
        .context_host((info.account_id > 0).then_some(info.account_id))
        .await;
    let body_line = format!(
        "Thank you for registering with {product_name}!  This email is confirmation that the user {short_name} is registering for a new account at {website}."
    );
    let text = format!(
        "\n\n{body_line}\n\nTo finish the registration process, please visit the following url:\n{link}\n"
    );
    if path != PathKind::Email {
        return Ok(c.wrap_plain(subject, Some(link), text));
    }
    let html = format!(
        "\n\n\n<a href=\"{}\">\n  Click here to finish the registration process\n</a>\n\n<p>{}</p>\n",
        html_escape(&link),
        html_escape(&body_line)
    );
    Ok(c.wrap_email(subject, Some(link), &text, Some(&html), None, false))
}

async fn render_confirm_sms(c: &RenderCtx<'_>, _path: PathKind) -> Result<RenderedParts, JobError> {
    let cc = load_channel(c).await?;
    let code = cc.confirmation_code.as_deref().unwrap_or_default();
    let website = c.data.str("from_host").unwrap_or(&c.host);
    let body = format!(
        "Confirm Canvas registration w/ code {code} for {} by visiting\n{website}\n\n",
        cc.user_name
    );
    Ok(c.wrap_plain("Canvas Alert".into(), None, body))
}

fn render_dsr_request(c: &RenderCtx<'_>, path: PathKind) -> RenderedParts {
    let req_time = c
        .data
        .time("request_time")
        .map(format_long_date)
        .unwrap_or_else(|| c.data.string("request_time").unwrap_or_default());
    let dl = c.data.string("download_url").unwrap_or_default();
    let text = format!(
        "  We've finished creating a copy of the Canvas data you requested on {req_time}\n  Your download will contain data from Canvas LMS and should be treated with care.\n\n  Follow the link below to download your export\n  {dl}\n"
    );
    let subject = "Canvas Alert".to_owned();
    if path != PathKind::Email {
        return c.wrap_plain(subject, None, text);
    }
    // Note: dsr_request has dsr_request.html.erb (not .email.html.erb), so Rails html_body is empty unless loaded.
    c.wrap_email(subject, None, &text, None, None, false)
}

#[derive(FromRow)]
struct ForgotPseudonym {
    id: i64,
    unique_id: String,
    account_id: i64,
    account_name: String,
    display_name: Option<String>,
    auth_provider_id: Option<i64>,
    cc_code: Option<String>,
}

async fn render_forgot_password(c: &RenderCtx<'_>, path: PathKind) -> Result<RenderedParts, JobError> {
    let cc = load_channel(c).await?;
    let pseudonyms: Vec<ForgotPseudonym> = sqlx::query_as(
        "SELECT p.id, p.unique_id, p.account_id, COALESCE(a.name, '') AS account_name,
                a.name AS display_name, p.authentication_provider_id AS auth_provider_id,
                cc.confirmation_code AS cc_code
           FROM pseudonyms p
           JOIN accounts a ON a.id = p.account_id
           LEFT JOIN communication_channels cc ON cc.id = p.communication_channel_id
          WHERE p.user_id = $1 AND p.workflow_state <> 'deleted'
          ORDER BY p.position, p.id",
    )
    .bind(cc.user_id)
    .fetch_all(c.pool)
    .await?;
    let link = c.login_url();
    let subject = "Forgot Password: Canvas".to_owned();
    let cc_code = cc.confirmation_code.as_deref().unwrap_or_default();

    let mut text = String::from("\n\nYou requested a confirmation of your password for logging into Canvas.\n");
    let mut html = String::from("\n\n<p>You requested a confirmation of your password for logging into Canvas.</p>\n\n");
    if pseudonyms.len() > 1 {
        text.push_str("This address is associated with the following accounts:\n\n");
        html.push_str("<p>This address is associated with the following accounts:</p>\n\n");
        for p in &pseudonyms {
            let disp = p.display_name.as_deref().unwrap_or(&p.account_name);
            let managed = p.auth_provider_id.is_some();
            text.push_str(&format!("- {} at {disp}\n", p.unique_id));
            html.push_str(&format!(
                "  <p>- {} at {}<br/>\n",
                html_escape(&p.unique_id),
                html_escape(disp)
            ));
            if managed {
                text.push_str(&format!(
                    "    this login's credentials are managed by {}\n\n",
                    p.account_name
                ));
                html.push_str(&format!(
                    "    this login's credentials are managed by {}\n  </p>\n",
                    html_escape(&p.account_name)
                ));
            } else {
                let host = c.context_host(Some(p.account_id)).await;
                let code = p.cc_code.as_deref().unwrap_or(cc_code);
                let url = c.confirm_change_password_url(p.id, code, Some(&host));
                text.push_str(&format!("    change this login's password at:\n      {url}\n\n"));
                html.push_str(&format!(
                    "    change this login's password at:\n      <a href=\"{}\">{}</a>\n  </p>\n",
                    html_escape(&url),
                    html_escape(&url)
                ));
            }
        }
    } else if let Some(first) = pseudonyms.first() {
        let disp = first.display_name.as_deref().unwrap_or(&first.account_name);
        let managed = first.auth_provider_id.is_some();
        html.push_str(&format!(
            "  <p>This address is associated with the login, &quot;{}&quot;.</p>\n",
            html_escape(&first.unique_id)
        ));
        if managed {
            text.push_str(&format!(
                "  This address is associated with the login, \"{}\".  The password for this login should have been given to you by the system administrators at {disp}, and Instructure doesn't have access to your password.  If your password is not working, please contact the system administrators about changing or verifying your password.\n",
                first.unique_id
            ));
            html.push_str(&format!(
                "    <p>The password for this login should have been given to you by the system administrators at {}, and Instructure doesn't have access to your password.  If your password is not working, please contact the system administrators about changing or verifying your password.</p>\n",
                html_escape(disp)
            ));
        } else {
            let host = c.context_host(Some(first.account_id)).await;
            let url = c.confirm_change_password_url(first.id, cc_code, Some(&host));
            text.push_str(&format!(
                "  This address is associated with the login, \"{}\".\n\n  To set a new password, please click the following link:\n  {url}\n",
                first.unique_id
            ));
            html.push_str(&format!(
                "    <p><a href=\"{}\">Click here to set a new password</a>\n",
                html_escape(&url)
            ));
        }
    }
    if path != PathKind::Email {
        return Ok(c.wrap_plain(subject, Some(link), text));
    }
    Ok(c.wrap_email(subject, Some(link), &text, Some(&html), None, false))
}

async fn render_merge_email(c: &RenderCtx<'_>, path: PathKind) -> Result<RenderedParts, JobError> {
    let info = load_pseudonym_context(c).await?;
    let code = info.cc_code.as_deref().unwrap_or_default();
    let new_host = c
        .context_host((info.account_id > 0).then_some(info.account_id))
        .await;
    let current_host = c.host.clone();
    let link = c.reg_confirm_url(code, Some(&current_host));
    let subject = "New Canvas Account".to_owned();
    let text = format!(
        "\n\nAn account has been created for you at {new_host}, but you already have a Canvas account.  If you would like to merge them together, please visit the following url:\n\n{link}\n"
    );
    if path != PathKind::Email {
        return Ok(c.wrap_plain(subject, Some(link), text));
    }
    let html = format!(
        "\n\n<p>An account has been created for you at {}, but you already have a Canvas account.</p>\n<p>If you would like to merge them together, <a href=\"{}\">click here</a></p>\n",
        html_escape(&new_host),
        html_escape(&link)
    );
    Ok(c.wrap_email(subject, Some(link), &text, Some(&html), None, false))
}

async fn render_new_account_user(c: &RenderCtx<'_>, path: PathKind) -> Result<RenderedParts, JobError> {
    let row = load_account_user(c).await?;
    let link = c.dashboard_url();
    let subject = "New Account User".to_owned();
    let details = format!(
        "A new admin, {}, has been added for the account {}",
        row.user_name, row.account_name
    );
    match path {
        PathKind::Sms | PathKind::Slack => {
            let website = c.context_host(Some(row.account_id)).await;
            Ok(c.wrap_plain(
                "Canvas Alert".into(),
                None,
                format!("{details}\n\nMore info at {website}"),
            ))
        }
        PathKind::Summary => Ok(c.wrap_plain(subject, Some(link), format!("\n{details}\n"))),
        _ => {
            let title = format!("New Account Admin for {}", row.account_name);
            let text = format!("\n{title}\n  \n{details}\n{link}\n");
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let html = format!(
                "\n<p>{}</p>\n\n<p>{}</p>\n\n<p><a href=\"{}\">{}</a></p>\n",
                html_escape(&title),
                html_escape(&details),
                html_escape(&link),
                html_escape(&link)
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), None, false))
        }
    }
}

async fn render_new_user(c: &RenderCtx<'_>, path: PathKind) -> Result<RenderedParts, JobError> {
    let (uname, account_name): (String, String) = sqlx::query_as(
        "SELECT COALESCE(u.name, ''),
                COALESCE((SELECT a.name FROM pseudonyms p JOIN accounts a ON a.id = p.account_id
                          WHERE p.user_id = u.id AND p.workflow_state <> 'deleted' ORDER BY p.position, p.id LIMIT 1), '')
           FROM users u WHERE u.id = $1",
    )
    .bind(c.asset_id)
    .fetch_optional(c.pool)
    .await?
    .ok_or_else(|| JobError::not_found("User"))?;
    let link = format!("{}/users/{}", c.base_url, c.asset_id);
    let subject = "New User".to_owned();
    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            None,
            format!(
                "A new user, {uname}, has registered for the account {account_name}\n\nMore info at {}",
                c.host
            ),
        )),
        PathKind::Summary => Ok(c.wrap_plain(
            subject,
            Some(link),
            format!("\nA new user, {uname}, has just registered for the account {account_name}\n"),
        )),
        _ => {
            let body_line =
                format!("A new user, {uname}, has just registered for the account {account_name}");
            let text = format!("\nNew User for {account_name}\n\n{body_line}\n{link}\n");
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let footer = format!(
                "<a href=\"{}\">\n    Click here to view user\n  </a>",
                html_escape(&link)
            );
            let html = format!("\n\n\n<p>{}</p>\n", html_escape(&body_line));
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), Some(&footer), false))
        }
    }
}

async fn render_pseudonym_registration(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let info = load_pseudonym_context(c).await?;
    let code = info.cc_code.as_deref().unwrap_or_default();
    let link = if info.user_state == "registered" {
        c.profile_url()
    } else {
        c.reg_confirm_url(code, None)
    };
    let subject = "Finish Registration: Canvas".to_owned();
    let disp = info
        .account_display_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&info.account_name);
    let body_line = format!(
        "You have been registered for a Canvas account at {disp}!  Before you can log in and start using Canvas, you'll need to finish the configuration process."
    );
    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            Some(link.clone()),
            format!("\n{body_line}\n\nClick the following url to finish the registration process: {link}\n"),
        )),
        PathKind::Summary => Ok(c.wrap_plain(
            subject,
            Some(link.clone()),
            format!("\n\n{body_line}\n\nTo finish the registration process, please visit the following url:\n{link}\n"),
        )),
        _ => {
            let text = format!(
                "\n\n\n{body_line}\n\nTo finish the registration process, please visit the following url:\n{link}\n"
            );
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let html = format!(
                "\n\n\n<a href=\"{}\">\n  Click here to finish the registration process\n</a>\n\n<p>{}</p>\n",
                html_escape(&link),
                html_escape(&body_line)
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), None, true))
        }
    }
}

async fn render_pseudonym_registration_done(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let info = load_pseudonym_context(c).await?;
    let link = c.profile_url();
    let subject = "Canvas Registration Complete".to_owned();
    let disp = info
        .account_display_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&info.account_name);
    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            Some(link.clone()),
            format!("\nYou have been registered for a Canvas account at {disp}!  \n\nVisit the following url to access your account {link}\n"),
        )),
        PathKind::Summary => Ok(c.wrap_plain(
            subject,
            Some(link.clone()),
            format!("\n\nYou have been registered for a Canvas account at {disp}!  \n\nVisit the following url to access your account:\n{link}\n"),
        )),
        _ => {
            let text = format!(
                "\n\nYou have been registered for a Canvas account at {disp}!  \n\nVisit the following url to access your account:\n{link}\n"
            );
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let html = format!(
                "\n\n<p>You have been registered for a Canvas account at {}!</p>\n\n<a href=\"{}\">\n  Click here to access your account\n</a>\n",
                html_escape(disp),
                html_escape(&link)
            );
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), None, false))
        }
    }
}

async fn render_pseudonym_suspended(
    c: &RenderCtx<'_>,
    path: PathKind,
) -> Result<RenderedParts, JobError> {
    let info = load_pseudonym_context(c).await?;
    let link = c.login_url();
    let subject = "Login Suspended".to_owned();
    let disp = info
        .account_display_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&info.account_name);
    match path {
        PathKind::Sms | PathKind::Slack => Ok(c.wrap_plain(
            "Canvas Alert".into(),
            None,
            format!("\nYour login at {disp} has been suspended for too many failed login attempts. Please contact your institution's administration.\n"),
        )),
        PathKind::Summary => Ok(c.wrap_plain(
            subject,
            Some(link),
            format!("\n\nYour login at {disp} has been suspended for too many failed login attempts. Please contact your institution's admin.\n"),
        )),
        _ => {
            let line = format!(
                "Your login at {disp} has been suspended for too many failed login attempts. Please contact your institution's administration."
            );
            let text = format!("\n\n{line}\n");
            if path != PathKind::Email {
                return Ok(c.wrap_plain(subject, Some(link), text));
            }
            let html = format!("\n\n<p>{}</p>\n", html_escape(&line));
            Ok(c.wrap_email(subject, Some(link), &text, Some(&html), None, false))
        }
    }
}
