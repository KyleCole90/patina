//! `ConversationMessage`'s broadcast policy, run by
//! `after_participants_created_broadcast` at the end of
//! `Conversation#add_message`, and its three templates
//! (`conversation_message`, `conversation_created`, `added_to_conversation`).
//! The job worker's `DelayedNotification` renderer uses the same templates.

use canvas_db::inbox_store::{self, ConversationMessageRow};
use canvas_db::{PgPool, inbox_broadcast as db, notify_store as ns};

use crate::api::{Call, Fallback};
use crate::notifications as mail;
use crate::redirect::html_escape;
use crate::routes::inbox::serialize;

pub use canvas_db::inbox_broadcast::ConvMsg;

pub async fn load(pool: &PgPool, id: i64) -> Result<Option<ConvMsg>, canvas_db::Error> {
    db::message(pool, id).await
}

/// What the templates read besides the message.
pub struct MailEnv<'a> {
    pub base_url: &'a str,
    /// `HostUrl.context_host`
    pub host: &'a str,
    /// `IncomingMailProcessor::MailboxAccount.reply_to_enabled`
    pub reply_to_enabled: bool,
    /// `Message#avatar_enabled?`
    pub avatars_enabled: bool,
    /// `author_email_in_notifications?` on the root account
    pub author_email_in_notifications: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Path {
    Email,
    Summary,
    Sms,
    /// push and the other plain-text paths
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Template {
    Message,
    Created,
    Added,
}

impl Template {
    fn name(self) -> &'static str {
        match self {
            Template::Message => "Conversation Message",
            Template::Created => "Conversation Created",
            Template::Added => "Added To Conversation",
        }
    }
}

/// A rendered template before the email layout: `html` and `footer` are
/// set only on the email path.
pub struct Parts {
    pub subject: String,
    pub url: Option<String>,
    pub text: String,
    pub html: Option<String>,
    pub footer: Option<String>,
}

fn plain(subject: String, url: Option<String>, text: String) -> Parts {
    Parts { subject, url, text, html: None, footer: None }
}

struct Author {
    /// `author_short_name_with_shared_contexts(recipient)`
    label: String,
    short: String,
    avatar_url: Option<String>,
    email: Option<String>,
}

async fn author(pool: &PgPool, env: &MailEnv<'_>, m: &ConvMsg, recipient: i64) -> Result<Author, Fallback> {
    let unknown = || Author { label: "Unknown User".into(), short: "Unknown User".into(), avatar_url: None, email: None };
    let Some(author) = m.author_id else {
        return Ok(unknown());
    };
    let row = db::author(pool, author).await?;
    let Some((name, short, avatar, email)) = row else {
        return Ok(unknown());
    };
    let short = short.filter(|s| !s.is_empty()).or(name).filter(|s| !s.is_empty()).unwrap_or_else(|| "Unknown User".into());
    let shared: Vec<String> = if let (Some(kind), Some(id)) = (&m.context_type, m.context_id) {
        vec![format!("{}_{id}", kind.to_lowercase())]
    } else {
        let tags = serialize::parse_context_tags(m.tags.as_deref());
        let codes = serialize::user_conversation_context_codes(pool, &[author, recipient], false).await?;
        codes
            .get(&author)
            .into_iter()
            .flatten()
            .filter(|tag| (tags.is_empty() || tags.contains(tag)) && codes.get(&recipient).is_some_and(|u| u.contains(tag)))
            .take(2)
            .cloned()
            .collect()
    };
    let mut names = Vec::new();
    for tag in shared {
        let Some((kind, id)) = tag.split_once('_') else { continue };
        let Ok(id) = id.parse::<i64>() else { continue };
        let rows = match kind {
            "course" => inbox_store::course_names(pool, &[id]).await?,
            "group" => inbox_store::group_names(pool, &[id]).await?,
            "account" => db::account_names(pool, id).await?,
            _ => Vec::new(),
        };
        names.extend(rows.into_iter().map(|(_, n)| n));
    }
    let label = if names.is_empty() { short.clone() } else { format!("{short} ({})", mail::to_sentence(&names)) };
    let avatar_url = avatar.map(|u| {
        if u.starts_with("http://") || u.starts_with("https://") {
            u
        } else {
            format!("{}/{}", env.base_url, u.trim_start_matches('/'))
        }
    });
    let email = if env.author_email_in_notifications { email } else { None };
    Ok(Author { label, short, avatar_url, email })
}

/// `HtmlTextHelper.strip_and_truncate`
fn strip_and_truncate(base: &str, html: &str, max_length: usize) -> String {
    let dashboard = format!("{base}/");
    let plain = canvas_a11y::html_text::message_text(html, &dashboard)
        .unwrap_or_else(|_| canvas_serializers::submissions_ext::html_to_text(html));
    let collapsed = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    mail::truncate_text(&collapsed, max_length)
}

pub async fn render(
    pool: &PgPool,
    env: &MailEnv<'_>,
    m: &ConvMsg,
    recipient: i64,
    template: Template,
    path: Path,
) -> Result<Parts, Fallback> {
    let a = author(pool, env, m, recipient).await?;
    let link = format!("{}/conversations/{}", env.base_url, m.conversation_id);
    if template == Template::Added {
        let user_name = &a.label;
        let subject = format!("{user_name} just added you to a conversation in Canvas.");
        return Ok(match path {
            Path::Sms => plain(
                "Canvas Alert".into(),
                None,
                format!("{user_name} just added you to a conversation in Canvas.\n\nMore info at {}\n", env.host),
            ),
            Path::Summary => plain(subject.clone(), Some(link), format!("\n{subject}\n")),
            Path::Other | Path::Email => {
                let text = format!(
                    "{user_name} just added you to a conversation in Canvas. To view the conversation, click this link: {link}.\n"
                );
                if path == Path::Other {
                    return Ok(plain(subject, Some(link), text));
                }
                let footer = format!("<a href=\"{}\">\n    View Conversation\n  </a>", html_escape(&link));
                let html = format!("\n<p>{}</p>\n", html_escape(&subject));
                Parts { subject, url: Some(link), text, html: Some(html), footer: Some(footer) }
            }
        });
    }
    let created = template == Template::Created;
    let user_name = &a.label;
    let body_raw = m.body.as_deref().unwrap_or("");
    let conv_subj = m.subject.as_deref().filter(|s| !s.trim().is_empty());
    let subject = match (created, env.reply_to_enabled) {
        (true, true) => format!("{user_name}, you just sent a message in Canvas."),
        (true, false) => format!("{user_name}, you just sent a message in Canvas - Do not reply"),
        (false, true) => format!("{user_name} just sent you a message in Canvas."),
        (false, false) => format!("{user_name} just sent you a message in Canvas - Do not reply"),
    };
    let text_subject = if !created && !env.reply_to_enabled {
        format!("{user_name}, you just sent a message in Canvas - Do not reply")
    } else {
        subject.clone()
    };
    match path {
        Path::Sms => {
            return Ok(if created {
                plain(
                    "Canvas Alert".into(),
                    None,
                    format!(
                        "You just sent a message in Canvas\n\n{}\n\nMore info at {}\n",
                        strip_and_truncate(env.base_url, body_raw, 50),
                        env.host
                    ),
                )
            } else {
                plain("Canvas Alert".into(), None, format!("New Canvas message from {user_name}\n"))
            });
        }
        Path::Summary => {
            let (sum_subj, lead) = if created {
                (format!("{user_name}, you just sent a message in Canvas."), format!("{user_name}, you just sent a message in Canvas:"))
            } else {
                (format!("{user_name} just sent you a message in Canvas."), format!("{user_name} just sent you a message in Canvas:"))
            };
            let combined = match conv_subj {
                Some(s) => format!("Subject: {s}\n\n{body_raw}\n"),
                None => body_raw.to_owned(),
            };
            return Ok(plain(sum_subj, Some(link), format!("\n{lead}\n\n{}\n", mail::truncate_text(&combined, 200))));
        }
        Path::Email | Path::Other => {}
    }
    let att_ids: Vec<i64> =
        m.attachment_ids.as_deref().unwrap_or("").split(',').filter_map(|s| s.trim().parse().ok()).collect();
    let attachments: Vec<(i64, String, Option<i64>, Option<String>)> = if att_ids.is_empty() {
        Vec::new()
    } else {
        db::attachments(pool, &att_ids).await?
    };
    let download = |aid: i64, uuid: &Option<String>| match uuid.as_deref() {
        Some(v) => format!("{}/files/{aid}/download?verifier={v}", env.base_url),
        None => format!("{}/files/{aid}/download", env.base_url),
    };
    // Erubi drops each `define_content` line and `define_content` eats the
    // newline before it, so only the blank lines after the last block show:
    // one in conversation_message, two in conversation_created's text.
    let mut text = String::from(if created { "\n\n" } else { "\n" });
    if let Some(s) = conv_subj {
        text.push_str(&format!("  Subject: {s}\n"));
    }
    text.push_str(&format!("\n{body_raw}\n\n"));
    if m.has_media_objects {
        text.push_str(&format!("  This message includes media comments. To listen or reply, click this link: {link}.\n"));
    } else if env.reply_to_enabled {
        text.push_str(&format!(
            "  You can reply to this message in Canvas by replying directly to this email, or by clicking this link: {link}.  If you need to include an attachment, please log in to Canvas and reply through the Inbox.\n"
        ));
    } else {
        text.push_str(&format!(
            "  Please do not reply to this email, it will not be delivered.\n  You can <a href=\"{link}\">reply to this message in Canvas.</a>\n"
        ));
    }
    text.push('\n');
    if !attachments.is_empty() {
        text.push_str("  Attached Files:\n");
        for (aid, dname, sz, uuid) in &attachments {
            text.push_str(&format!("    {dname} - {}\n    {}\n", mail::readable_size(*sz), download(*aid, uuid)));
        }
    }
    if path == Path::Other {
        return Ok(plain(text_subject, Some(link), text));
    }
    let footer_text = if env.reply_to_enabled { "View this message in Conversations" } else { "Reply to this message in Canvas" };
    let footer = format!("<a href=\"{}\">\n      {footer_text}\n  </a>", html_escape(&link));
    let mut html = String::from("\n");
    if let Some(s) = conv_subj {
        html.push_str(&format!("<h4>\n  {}\n</h4>\n", crate::html_text::format_message(s)));
    }
    html.push_str(&format!("\n<p>\n  {}\n</p>\n\n", crate::html_text::format_message(body_raw)));
    // These templates wrap the author name in a reply_to_enabled `if`, so
    // its line sits two spaces deeper than in the shared card.
    let card = mail::author_card_html(
        env.avatars_enabled,
        &a.short,
        a.avatar_url.as_deref(),
        a.email.as_deref(),
        true,
        if created { Some(link.as_str()) } else { None },
        !env.reply_to_enabled,
    );
    html.push_str(&card.replacen("<b>", "  <b>", 1));
    html.push('\n');
    if m.has_media_objects {
        html.push_str("\n<p>This message includes media comments. To listen or reply, click the link below:</p>\n");
    } else if env.reply_to_enabled {
        let extra_space = if created { "  " } else { " " };
        html.push_str(&format!(
            "\n<p>You can reply to this message in Canvas by replying directly to this email.{extra_space}If you need to include an attachment, please log in to Canvas and reply through the Inbox.</p>\n"
        ));
    } else {
        let indent = if created { "  " } else { "" };
        html.push_str(&format!("\n{indent}<p>You can <a href=\"{}\">reply to this message in Canvas.</a></p>\n", html_escape(&link)));
    }
    html.push('\n');
    if !attachments.is_empty() {
        html.push_str("<div style=\"margin-top: 20px; padding: 10px; background-color: #f3f3f3;\">\n  <p style=\"margin: 0px;\">Attached Files:</p>\n  <ul style=\"padding-left: 20px;\">\n");
        for (aid, dname, sz, uuid) in &attachments {
            html.push_str(&format!(
                "    <li>{} - {} <a href=\"{}\">[download]</a></li>\n",
                html_escape(dname),
                html_escape(&mail::readable_size(*sz)),
                html_escape(&download(*aid, uuid))
            ));
        }
        html.push_str("  </ul>\n</div>\n");
    }
    Ok(Parts { subject, url: Some(link), text, html: Some(html), footer: Some(footer) })
}

/// `ConversationMessage#recipients`: the conversation's subscribed
/// participants but the author (`User.where(id:)`, so in heap order) that
/// are also message participants, less pending temporary enrollments.
async fn recipients(call: &Call, pool: &PgPool, m: &ConversationMessageRow, conversation_id: i64) -> Result<Vec<i64>, Fallback> {
    let subscribed: Vec<i64> =
        db::subscribed_user_ids(pool, conversation_id).await?.into_iter().filter(|u| Some(*u) != m.author_id).collect();
    let members = db::message_user_ids(pool, m.id).await?;
    let users: Vec<i64> =
        ns::heap_order(pool, &subscribed).await?.into_iter().filter(|u| members.contains(u)).collect();
    if users.is_empty() {
        return Ok(users);
    }
    let mut flag_on = false;
    for root in m.root_account_ids.as_deref().unwrap_or("").split(',').filter_map(|s| s.trim().parse::<i64>().ok()) {
        if mail::root_flag_on(&call.ctx, root, "temporary_enrollments").await? {
            flag_on = true;
            break;
        }
    }
    if !flag_on {
        return Ok(users);
    }
    let tags = db::conversation_tags(pool, conversation_id).await?;
    let courses: Vec<i64> = serialize::parse_context_tags(tags.as_deref())
        .iter()
        .filter_map(|t| t.strip_prefix("course_")?.parse().ok())
        .collect();
    if courses.is_empty() {
        return Ok(users);
    }
    let excluded = db::pending_temporary_only(pool, &courses, &users).await?;
    Ok(users.into_iter().filter(|u| !excluded.contains(u)).collect())
}

/// `ConversationMessage#after_participants_created_broadcast`'s
/// `broadcast_notifications`, inline as in Rails' test environment.
pub async fn broadcast(
    call: &Call,
    pool: &PgPool,
    conversation_id: i64,
    m: &ConversationMessageRow,
    cc_author: bool,
) -> Result<(), Fallback> {
    let generated = m.generated == Some(true);
    let submission = m.asset_type.as_deref() == Some("Submission") && m.asset_id.is_some();
    let mut sends: Vec<(Template, Vec<i64>)> = Vec::new();
    if !generated && !submission {
        sends.push((Template::Message, recipients(call, pool, m, conversation_id).await?));
    }
    if generated {
        if let Some(added) = users_added(m.body.as_deref())? {
            let users = recipients(call, pool, m, conversation_id).await?;
            sends.push((Template::Added, users.into_iter().filter(|u| added.contains(u)).collect()));
        }
    }
    if cc_author && !generated && !submission {
        sends.push((Template::Created, m.author_id.into_iter().collect()));
    }
    let root = match (m.context_type.as_deref(), m.context_id) {
        (Some("Account"), Some(id)) => id,
        _ => call.ctx.domain_root_account.id,
    };
    for (template, users) in sends {
        if users.is_empty() {
            continue;
        }
        send(call, pool, m, root, template, &users).await?;
    }
    Ok(())
}

/// `event_data[:user_ids]` when the generated message is a `users_added` event.
fn users_added(body: Option<&str>) -> Result<Option<Vec<i64>>, Fallback> {
    use canvas_core::yaml::Value as Y;
    let data = crate::api::raised::yaml(body.unwrap_or(""))?;
    let get = |key: &str| match &data {
        Y::Hash(entries) => entries.iter().find_map(|(k, v)| matches!(k, Y::Symbol(s) if s == key).then_some(v)),
        _ => None,
    };
    if !matches!(get("event_type"), Some(Y::Symbol(e)) if e == "users_added") {
        return Ok(None);
    }
    let ids = match get("user_ids") {
        Some(Y::Array(ids)) => ids.iter().filter_map(|v| v.as_i64()).collect(),
        Some(v) => v.as_i64().into_iter().collect(),
        None => Vec::new(),
    };
    Ok(Some(ids))
}

async fn send(
    call: &Call,
    pool: &PgPool,
    row: &ConversationMessageRow,
    root: i64,
    template: Template,
    users: &[i64],
) -> Result<(), Fallback> {
    // The policy has no `data`, so no course or account overrides apply
    let Some(n) = ns::notification_by_name(pool, template.name()).await? else {
        return Ok(());
    };
    if mail::suppressed(pool, root, n.category.as_deref().unwrap_or("")).await? {
        return Ok(());
    }
    let plan = ns::plan_for(pool, &n, users, &[], None, None, Some(call.ctx.clock.now_naive())).await?;
    let Some(m) = load(pool, row.id).await? else {
        return Ok(());
    };
    let (settings, services) = db::account_settings_and_services(pool, root).await?;
    let settings = canvas_policy::facts::Settings::parse(settings.as_deref());
    let base = mail::base_url(&call.ctx);
    let host = base.split_once("://").map_or(base.as_str(), |(_, h)| h).to_owned();
    let env = MailEnv {
        base_url: &base,
        host: &host,
        reply_to_enabled: crate::api::outgoing_mail::config().reply_to_enabled,
        avatars_enabled: crate::routes::users::profile_api::service_enabled(services.as_deref(), "avatars"),
        author_email_in_notifications: settings.truthy("author_email_in_notifications"),
    };
    let logo = settings.get("email_logo").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_owned);
    let (from_name, reply_to_name) = if template == Template::Message {
        let short = match m.author_id {
            Some(id) => ns::user_short_name(pool, id).await?,
            None => String::new(),
        };
        let from = mail::truncate_text(&short, 50);
        (Some(from.clone()), Some(format!("{from} via Canvas Notifications")))
    } else {
        (Some(mail::outgoing_email_default_name(pool, root).await?), None)
    };
    let mut rendered = Vec::with_capacity(plan.deliveries.len());
    for d in &plan.deliveries {
        let locale = plan.user_locales.get(&d.user_id).map_or("en", String::as_str);
        let path = match plan.paths.get(&d.channel_id).map(String::as_str) {
            None => Path::Email,
            Some("sms") => Path::Sms,
            Some(_) => Path::Other,
        };
        let p = render(pool, &env, &m, d.user_id, template, path).await?;
        let html_body = match &p.html {
            Some(inner) => {
                let html = mail::layout_with_profile(&base, locale, inner, p.footer.as_deref(), true);
                match &logo {
                    Some(logo) => html.replacen("https://du11hjcvx0uqb.cloudfront.net/dist/images/email_signature-d2c5880612.png", &html_escape(logo), 1),
                    None => html,
                }
            }
            None => String::new(),
        };
        let body = if path == Path::Email { mail::with_footer_loc(&base, locale, &p.text) } else { p.text };
        rendered.push(ns::Rendered {
            subject: p.subject,
            body,
            html_body,
            url: p.url,
            from_name: from_name.clone(),
            reply_to_name: reply_to_name.clone(),
        });
    }
    let mut summaries = std::collections::HashMap::new();
    for s in &plan.summaries {
        if !summaries.contains_key(&s.user_id) {
            let p = render(pool, &env, &m, s.user_id, template, Path::Summary).await?;
            summaries.insert(s.user_id, (p.subject, p.url, p.text));
        }
    }
    mail::write_notice(
        pool,
        &n,
        &plan,
        ("ConversationMessage", row.id),
        Some(root),
        &rendered,
        call.ctx.clock.now_naive(),
        |uid| summaries.get(&uid).cloned().unwrap_or_default(),
    )
    .await
}
