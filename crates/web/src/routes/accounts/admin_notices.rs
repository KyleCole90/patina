//! `AccountUser`'s broadcast policy. Creating the row sends `New Account User`
//! to the account's admins who may manage memberships (the new one included);
//! `account_user_notification!` / `account_user_registration!` then send the
//! new admin `Account User Notification` (registered) or `Account User
//! Registration` (not yet). Everything is planned before the first write.

use canvas_db::accounts_roles_rows as rdb;
use canvas_db::notify_store::{self as ns, Notification, Plan, Rendered, SummaryText};
use canvas_policy::ids::{AccountId, RoleId};
use chrono::NaiveDateTime;

use crate::api::Fallback;
use crate::notifications::{base_url, layout, outgoing_email_default_name, summary_send_at, suppressed, with_footer};
use crate::redirect::html_escape;

/// The new admin, as the templates read it.
struct Admin {
    account_id: i64,
    account_name: String,
    role_name: String,
    user: rdb::AdminNoticeUser,
}

/// Planned messages, written in Rails' order once the row is saved.
pub(super) struct AdminNotices {
    admin: Admin,
    root_account_id: i64,
    base: String,
    from_name: String,
    new_admin: Option<(Notification, Plan)>,
    confirm: Option<(Notification, Plan)>,
}

/// `Account#users_with_permission(:manage_account_memberships)` once `new`
/// (the admin being added, if the row is new) is active.
async fn membership_managers(
    perm: &mut super::Perm<'_>,
    pool: &canvas_db::PgPool,
    account_id: i64,
    new: Option<(i64, i64)>,
) -> Result<Vec<i64>, Fallback> {
    let mut rows = rdb::active_account_user_roles(pool, account_id).await?;
    rows.extend(new);
    let mut role_ids: Vec<RoleId> = rows.iter().map(|&(_, r)| RoleId(r)).collect();
    role_ids.sort_unstable();
    role_ids.dedup();
    canvas_policy::load::load_roles(pool, &mut perm.facts, &role_ids).await?;
    let def = canvas_policy::registry::get("manage_account_memberships").expect("manage_account_memberships perm");
    let allowed: Vec<RoleId> = perm
        .ask(|p| {
            role_ids
                .iter()
                .copied()
                .filter(|&r| p.role_allows(canvas_policy::PermContext::Account(AccountId(account_id)), def, r, None))
                .collect::<Vec<_>>()
        })
        .await?;
    let mut users: Vec<i64> = Vec::new();
    for (u, r) in rows {
        if allowed.contains(&RoleId(r)) && !users.contains(&u) {
            users.push(u);
        }
    }
    Ok(users)
}

async fn plan_one(
    pool: &canvas_db::PgPool,
    root_account_id: i64,
    name: &str,
    users: &[i64],
    registration: bool,
) -> Result<Option<(Notification, Plan)>, Fallback> {
    let Some(n) = ns::notification_by_name(pool, name).await? else {
        return Ok(None);
    };
    if suppressed(pool, root_account_id, n.category.as_deref().unwrap_or("")).await? {
        return Ok(None);
    }
    match ns::plan_full(pool, &n, users, !registration, false, false, registration).await? {
        Ok(p) => Ok(Some((n, p))),
        Err(why) => Err(Fallback(why)),
    }
}

/// Plans what saving the row sends: `created` when it's a new row, `confirm`
/// when the action then calls `account_user_notification!` or `_registration!`.
#[allow(clippy::too_many_arguments)]
pub(super) async fn plan(
    call: &crate::api::Call,
    perm: &mut super::Perm<'_>,
    account_id: i64,
    account_name: &str,
    root_account_id: i64,
    role: (i64, &str),
    user_id: i64,
    created: bool,
    confirm: bool,
) -> Result<AdminNotices, Fallback> {
    let pool = call.ctx.app.db.default_pool();
    let user = rdb::admin_notice_user(pool, user_id).await?.ok_or(Fallback::NOT_FOUND)?;
    let new_admin = if created {
        let to = membership_managers(perm, pool, account_id, Some((user_id, role.0))).await?;
        plan_one(pool, root_account_id, "New Account User", &to, false).await?
    } else {
        None
    };
    let confirm = if confirm {
        let name = if user.workflow_state == "registered" { "Account User Notification" } else { "Account User Registration" };
        plan_one(pool, root_account_id, name, &[user_id], true).await?
    } else {
        None
    };
    Ok(AdminNotices {
        admin: Admin { account_id, account_name: account_name.to_string(), role_name: role.1.to_string(), user },
        root_account_id,
        base: base_url(&call.ctx),
        from_name: outgoing_email_default_name(pool, root_account_id).await?,
        new_admin,
        confirm,
    })
}

impl AdminNotices {
    /// Writes the planned messages for the saved row `account_user_id`.
    pub(super) async fn write(&self, pool: &canvas_db::PgPool, account_user_id: i64, now: NaiveDateTime) -> Result<(), Fallback> {
        let shard_id = canvas_db::default_shard_id(pool).await.map_err(Fallback::after_write)?;
        for (n, p) in self.new_admin.iter().chain(&self.confirm) {
            let rendered = self.render(&n.name);
            let email: Vec<Rendered> = p.deliveries.iter().map(|_| rendered.clone()).collect();
            let mut summaries = Vec::with_capacity(p.summaries.len());
            for s in &p.summaries {
                summaries.push(SummaryText {
                    subject: rendered.subject.clone(),
                    url: rendered.url.clone(),
                    body: self.summary(),
                    send_at: summary_send_at(s, shard_id, now).map_err(Fallback::after_write)?,
                });
            }
            let stream = ns::StreamCtx { context_type: "Account", context_id: self.admin.account_id, short_name: "" };
            ns::write_full(pool, n, p, "AccountUser", account_user_id, Some(self.root_account_id), &email, &summaries, &[], &stream, now)
                .await
                .map_err(Fallback::after_write)?;
        }
        Ok(())
    }

    /// `AccountUser#readable_type`.
    fn role_type(&self) -> &str {
        match self.admin.role_name.as_str() {
            "" | "AccountAdmin" => "Account Admin",
            other => other,
        }
    }

    fn host(&self) -> &str {
        self.base.strip_prefix("http://").unwrap_or(&self.base)
    }

    /// `new_account_user.summary.erb`.
    fn summary(&self) -> String {
        let a = &self.admin;
        format!(
            "\nA new admin, {}, has been added for the account {}\n",
            a.user.name.as_deref().unwrap_or(""),
            a.account_name
        )
    }

    /// The `.email.erb` and `.email.html.erb` for notification `name`.
    fn render(&self, name: &str) -> Rendered {
        let a = &self.admin;
        let base = &self.base;
        let user = a.user.name.as_deref().unwrap_or("");
        let given = format!(
            "You've been given an account role for the {} account at {}. Role type: {}.",
            a.account_name,
            self.host(),
            self.role_type()
        );
        let (subject, link, body, html, footer) = match name {
            "New Account User" => {
                let link = format!("{base}/");
                let body = with_footer(
                    base,
                    &format!(
                        "\nNew Account Admin for {acct}\n  \nA new admin, {user}, has been added for the account {acct}\n{link}\n",
                        acct = a.account_name
                    ),
                );
                let html = format!(
                    "<p>New Account Admin for {acct}</p>\n\n<p>A new admin, {}, has been added for the account {acct}</p>\n\n<p><a href=\"{l}\">{l}</a></p>\n",
                    html_escape(user),
                    acct = html_escape(&a.account_name),
                    l = html_escape(&link),
                );
                ("New Account User", link, body, html, None)
            }
            "Account User Notification" => {
                let link = format!("{base}/accounts/{}", a.account_id);
                let body = format!("\n{given}\n\nVisit the account page here:\n{link}\n");
                let html = format!("\n<p>\n  {}\n</p>\n\n", html_escape(&given));
                let footer = format!("<a href=\"{}\">\n    Visit the account page\n  </a>", html_escape(&link));
                ("Account Admin Notification", link, body, html, Some(footer))
            }
            _ => {
                let link = format!("{base}/register/{}", a.user.cc_code.as_deref().unwrap_or(""));
                let email = a.user.email.as_deref().unwrap_or("");
                // `asset.user.pseudonym.unique_id rescue "none"`
                let login = a.user.login.as_deref().unwrap_or("none");
                let username = if email != login { format!("Username: {login}") } else { String::new() };
                let body = format!(
                    "\n{given}\n\nName: {user}\nEmail: {email}\n{username}\n\nYou'll need to register with Canvas before you can participate as an account admin.  You can finish the registration process here:\n{link}\n"
                );
                let username_row = if email != login {
                    format!(
                        "    <tr>\n        <td style=\"padding-right: 10px;\">Username:</td>\n        <td style=\"font-weight: bold;\">{}</td>\n    </tr>\n",
                        html_escape(login)
                    )
                } else {
                    String::new()
                };
                let html = format!(
                    "\n<a href=\"{}\">\n  Click here to finish the registration process\n</a>\n\n\n<p>\n    {}\n</p>\n\n<table border=\"0\" style=\"font-size: 14px; color: #444444;\n    font-family: 'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif';\n    border-collapse: collapse;\">\n  <tr>\n      <td style=\"padding-right: 10px;\">Name:</td>\n      <td style=\"font-weight: bold;\">{}</td>\n  </tr>\n  <tr>\n      <td style=\"padding-right: 10px\">Email:</td>\n      <td style=\"font-weight: bold;\">{}</td>\n  </tr>\n{username_row}</table>\n\n<p>You&#39;ll need to register with Canvas before you can participate as an account admin.</p>\n\n",
                    html_escape(&link),
                    html_escape(&given),
                    html_escape(user),
                    html_escape(email),
                );
                ("Canvas Account Admin Invitation", link, body, html, None)
            }
        };
        Rendered {
            subject: subject.to_string(),
            body,
            html_body: layout(base, &html, footer.as_deref()),
            url: Some(link),
            from_name: Some(self.from_name.clone()),
            reply_to_name: None,
        }
    }
}
