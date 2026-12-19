//! Renders notification messages the way `Message#parse!` does for the email
//! path (`app/messages/<name>.email.erb`, `.email.html.erb`, the email layout
//! and footer), and sends them through `canvas_db::notify_store`.
//!
//! Each notification gets one render function; anything it can't render the
//! way Rails does is an `Err(reason)` for the caller to fall back on before it
//! writes.

use canvas_db::notify_store::{self as ns, Notification, Plan, Rendered};

use crate::api::Fallback;
use crate::redirect::html_escape;
use crate::routes::calendar::tz::CalTz;

// `_layout.email.html.erb` rendered in English with no custom logo, split
// around `inner_html` and the footer link.
const LAYOUT_HEAD: &str = r###"<!DOCTYPE html>
<html dir="ltr" lang="en">
<head>
  <meta name="viewport" content="width=device-width">
  <meta http-equiv="Content-Type" content="text/html; charset=UTF-8">
  <style type="text/css">
/*
Changes to font size (14->16) for smaller screens
table[class=body] is the only selector that works for all vendors
*/
@media only screen and (max-width: 620px) {
  table[class=body] p,
  table[class=body] ul,
  table[class=body] ol,
  table[class=body] td,
  table[class=body] span,
  table[class=body] a {
    font-size: 16px !important;
  }
  /* remove padding for mobile so no gray shows */
  table[class=body] .bodycell {
    padding: 0 !important;
    width: 100% !important;
  }
  /* reduce padding from 20->10 for mobile */
  table[class=body] .maincell {
    padding: 10px !important;
  }
}
/*
ExternalClass fixes Outlook.com / Hotmail emails
*/
@media all {
  .ExternalClass {
    width: 100%;
  }
  .ExternalClass,
  .ExternalClass p,
  .ExternalClass span,
  .ExternalClass font,
  .ExternalClass td,
  .ExternalClass div {
    line-height: 100%;
  }
}
  </style>
</head>
<!--
background: white (could be gray)
default sans serif fonts, 14px, 1.3, #444444
vendor prefixes for Outlook (-ms) and iOS (-webkit)
Margin is capitalized to fix Outlook.com
-->
<body class="" style="background-color:#ffffff; font-family:'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif'; font-size:14px; color: #444444; line-height:1.3; Margin:0; padding:0; -ms-text-size-adjust:100%; -webkit-font-smoothing:antialiased; -webkit-text-size-adjust:100%;">

  <!-- body: background table (if body has a color, this should match) -->
  <table border="0" cellpadding="0" cellspacing="0" class="body" style="border-collapse:separate; background-color:#ffffff; width:100%; box-sizing:border-box; mso-table-lspace:0pt; mso-table-rspace:0pt;">
    <tr>
      <!-- width and max-width so it can scale for mobile -->
      <td class="bodycell" style="max-width:600px; width:100%; font-family:'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif'; font-size:14px; vertical-align:top; display:block; box-sizing:border-box; padding:10px; Margin:0 auto !important;">

<!-- for older versions of Outlook that don't support max-width -->
<!--[if (gte mso 9)|(IE)]>
<table width="600" align="center" cellpadding="0" cellspacing="0" border="0"><tr><td>
<![endif]-->

        <!-- main: white box for content -->
        <table class="main" style="background:#fff; width:100%; border-collapse:separate; mso-table-lspace:0pt; mso-table-rspace:0pt; ">
          <tr>
            <td class="maincell" style="font-family:sans-serif; font-size:14px; vertical-align:top; box-sizing:border-box; padding:20px;">

                    "###;
const LAYOUT_MID: &str = r###"

            </td>
          </tr>
        </table>
        <!-- /.main -->

        <!-- logo: branding -->
        <table class="logo" style="width:100%; box-sizing:border-box; border-collapse:separate; mso-table-lspace:0pt; mso-table-rspace:0pt; ">
          <tr>
            <td class="logocell" style="text-align:center; vertical-align:top; box-sizing:border-box; padding:10px;">
              <img src="https://du11hjcvx0uqb.cloudfront.net/dist/images/email_signature-d2c5880612.png" alt="">
            </td>
          </tr>
        </table>
        <!-- /.logo -->

        <!-- footer: gray text below main -->
        <table class="footer" style="width:100%; box-sizing:border-box; border-collapse:separate; mso-table-lspace:0pt; mso-table-rspace:0pt; ">
          <tr>
            <td class="footercell" style="font-family:sans-serif; font-size:14px; vertical-align:top; color:#a8b9c6; font-size:12px; text-align:center; padding:10px; box-sizing:border-box; ">
"###;
const LAYOUT_TAIL: &str = r###"
                <a href="{profile}" style="white-space: nowrap;">Update your notification settings</a>

            </td>
          </tr>
        </table>
        <!-- /.footer -->

<!--[if (gte mso 9)|(IE)]>
</td></tr></table>
<![endif]-->

      </td>
    </tr>
  </table>
  <!-- /.body -->

</body>
</html>
"###;

/// Each recipient's `Time.zone` while `Message#parse!` renders their message:
/// their own zone when Rails knows it, else the root account's
/// `Account#time_zone`. Loaded before the writes a broadcast follows.
pub struct Zones {
    root: CalTz,
    users: std::collections::HashMap<i64, CalTz>,
}

impl Zones {
    pub async fn load(pool: &canvas_db::PgPool, user_ids: &[i64], root_account_id: i64) -> Result<Zones, crate::api::Fallback> {
        let root = canvas_db::accounts::layout(pool, root_account_id).await?;
        let root = crate::time_parse::account_zone(root.and_then(|r| r.default_time_zone).as_deref());
        let mut users = std::collections::HashMap::new();
        for &id in user_ids {
            let tz = canvas_db::users::profile(pool, id).await?.and_then(|u| u.time_zone);
            if let Some(z) = tz.as_deref().filter(|z| crate::time_parse::rails_zone_exists(z)).and_then(crate::time_parse::known_zone) {
                users.insert(id, z);
            }
        }
        Ok(Zones { root, users })
    }

    /// The zone `user_id`'s message renders in.
    pub fn of(&self, user_id: i64) -> &CalTz {
        self.users.get(&user_id).unwrap_or(&self.root)
    }

    /// One message per delivery, each rendered in its recipient's zone.
    pub fn render(&self, plan: &Plan, render: impl Fn() -> Rendered) -> Vec<Rendered> {
        self.render_by(plan, |_| render())
    }

    /// [`Zones::render`] for a message that depends on its recipient.
    pub fn render_by(&self, plan: &Plan, render: impl Fn(i64) -> Rendered) -> Vec<Rendered> {
        plan.deliveries
            .iter()
            .map(|d| {
                let zone = self.of(d.user_id);
                canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(zone), || render(d.user_id))
            })
            .collect()
    }
}

/// Message#get_template uses the text email when there is no summary
/// template. Message#populate_body only adds the footer on actual email.
pub fn email_summary(base: &str, mut mail: Rendered) -> (String, Option<String>, String) {
    if let Some(body) = mail.body.strip_suffix(&with_footer(base, "")) {
        mail.body.truncate(body.len());
    }
    (mail.subject, mail.url, mail.body)
}

pub fn recipients(plan: &Plan) -> impl Iterator<Item = i64> + '_ {
    plan.deliveries.iter().map(|d| d.user_id).chain(plan.summaries.iter().map(|s| s.user_id))
}

/// Every message's origin: `Message#default_url_options` (`HostUrl.protocol`).
pub fn base_url(ctx: &crate::ctx::Ctx) -> String {
    format!("{}://{}", crate::routes::context_pages::protocol(ctx.app.test_mode), ctx.test_host.as_deref().unwrap_or("localhost"))
}

/// `apply_html_template`: the layout around `inner`, with the footer link if any.
pub fn layout(base: &str, inner: &str, footer_link: Option<&str>) -> String {
    layout_loc(base, "en", inner, footer_link)
}

/// Localized [`layout`]: sets `dir` (`rtl`/`ltr`), `lang`, and translates the
/// notification settings link text.
pub fn layout_loc(base: &str, locale: &str, inner: &str, footer_link: Option<&str>) -> String {
    layout_with_profile(base, locale, inner, footer_link, true)
}

/// `remove_profile_url_in_layout` suppresses the settings link on an
/// enrollment registration message sent before the user has a login.
pub fn layout_with_profile(base: &str, locale: &str, inner: &str, footer_link: Option<&str>, profile: bool) -> String {
    let dir = if crate::i18n::rtl(locale) { "rtl" } else { "ltr" };
    let head = if locale == "en" {
        std::borrow::Cow::Borrowed(LAYOUT_HEAD)
    } else {
        std::borrow::Cow::Owned(LAYOUT_HEAD.replacen(
            "<html dir=\"ltr\" lang=\"en\">",
            &format!("<html dir=\"{dir}\" lang=\"{locale}\">"),
            1,
        ))
    };
    let settings_label = if locale == "en" {
        std::borrow::Cow::Borrowed("Update your notification settings")
    } else {
        std::borrow::Cow::Owned(crate::i18n::t_inferred(locale, "Update your notification settings", &[]))
    };
    let mut s = String::with_capacity(head.len() + inner.len() + 2048);
    s.push_str(&head);
    s.push_str(inner);
    s.push_str(LAYOUT_MID);
    // the blank line before the trimmed `if`, then the link line when present
    s.push('\n');
    if let Some(f) = footer_link {
        s.push_str("                ");
        s.push_str(f);
        s.push_str(" &nbsp;|&nbsp;\n");
    }
    let tail = LAYOUT_TAIL
        .replace("{profile}", &format!("{base}/profile/communication"))
        .replace("Update your notification settings", &html_escape(&settings_label));
    if profile {
        s.push_str(&tail);
    } else {
        for line in LAYOUT_TAIL.split_inclusive('\n') {
            if !line.contains("{profile}") {
                s.push_str(line);
            }
        }
    }
    s
}

/// `populate_body`'s email footer after the text body.
pub fn with_footer(base: &str, body: &str) -> String {
    with_footer_loc(base, "en", body)
}

/// Localized [`with_footer`]: renders `_email_footer.email.erb` in `locale`.
pub fn with_footer_loc(base: &str, locale: &str, body: &str) -> String {
    let profile = format!("{base}/profile/communication");
    let footer = if locale == "en" {
        format!(
            "You received this email because you are participating in one or more classes using Canvas.  To change or turn off email notifications, visit:\n{profile}\n"
        )
    } else {
        let mut s = crate::i18n::t(
            locale,
            "messages.email.footer",
            "You received this email because you are participating in one or more classes using Canvas.  To change or turn off email notifications, visit:\n%{url}\n",
            &[("url", &profile)],
        );
        if !s.ends_with('\n') {
            s.push('\n');
        }
        s
    };
    format!("{body}\n\n\n\n\n\n________________________________________\n\n{footer}\n")
}

/// `CanvasTextHelper.truncate_text(text, max_length:)`.
pub fn truncate_text(s: &str, max_length: usize) -> String {
    if s.chars().count() <= max_length {
        return s.to_string();
    }
    let ellipsis = "...";
    if max_length <= ellipsis.len() {
        return ellipsis.to_string();
    }
    let mut out: String = s.chars().take(max_length - ellipsis.len()).collect();
    out.push_str(ellipsis);
    out
}

/// Empty `Features` adapter for course RBAC permissions (`read_announcements`,
/// `post_to_forum`, `read_forum`) that do not depend on feature flags.
struct NoFlags;
impl canvas_policy::Features for NoFlags {
    fn enabled(&self, _: canvas_policy::ids::AccountId, _: &str) -> bool {
        false
    }
    fn allowed(&self, _: canvas_policy::ids::AccountId, _: &str) -> bool {
        false
    }
    fn exists(&self, _: &str) -> bool {
        false
    }
}

async fn load_topic_policy_facts(
    pool: &canvas_db::PgPool,
    group: Option<i64>,
    course_id: i64,
    users: &[i64],
) -> Result<canvas_policy::facts::Facts, crate::api::Fallback> {
    use canvas_policy::enrollment_facts::{GroupScope, load_groups};
    use canvas_policy::ids::{CourseId, UserId};
    let mut u: Vec<UserId> = users.iter().copied().map(UserId).collect();
    u.sort_unstable();
    u.dedup();
    let scope = GroupScope {
        groups: group.into_iter().collect(),
        courses: vec![CourseId(course_id)],
        users: u,
        ..GroupScope::default()
    };
    Ok(load_groups(pool, &scope).await?)
}

/// The plan for `name` to `users`, or `None` when Rails has no such notification
/// (`by_name` finds nothing and the broadcast is a no-op).
/// A root account under `suppress_notifications` (`create_message` returns early) is
/// `None` too.
pub async fn plan(
    pool: &canvas_db::PgPool,
    name: &str,
    users: &[i64],
    root_account_id: i64,
) -> Result<Option<(Notification, Plan)>, crate::api::Fallback> {
    plan_context(pool, name, users, root_account_id, &[]).await
}

/// Broadcasts whose templates do not create dashboard stream items.
#[allow(clippy::too_many_arguments)]
pub async fn write_notice(
    pool: &canvas_db::PgPool,
    n: &Notification,
    p: &Plan,
    asset: (&str, i64),
    root: Option<i64>,
    rendered: &[Rendered],
    now: chrono::NaiveDateTime,
    summary: impl Fn(i64) -> (String, Option<String>, String),
) -> Result<(), Fallback> {
    write_notice_in_zone(pool, n, p, asset, asset, root, rendered, now, ("Etc/UTC", now), summary).await
}

#[allow(clippy::too_many_arguments)]
pub async fn write_notice_in_zone(
    pool: &canvas_db::PgPool,
    n: &Notification,
    p: &Plan,
    asset: (&str, i64),
    delayed: (&str, i64),
    root: Option<i64>,
    rendered: &[Rendered],
    now: chrono::NaiveDateTime,
    zone: (&str, chrono::NaiveDateTime),
    summary: impl Fn(i64) -> (String, Option<String>, String),
) -> Result<(), Fallback> {
    if p.summaries.is_empty() {
        ns::write_in_zone(pool, n, p, asset.0, asset.1, root, rendered, now, zone.0, zone.1).await?;
        return Ok(());
    }
    let shard = canvas_db::default_shard_id(pool).await?;
    let mut summaries = Vec::with_capacity(p.summaries.len());
    for recipient in &p.summaries {
        let (subject, url, body) = summary(recipient.user_id);
        summaries.push(ns::SummaryText {
            subject, url, body, send_at: summary_send_at(recipient, shard, now)?,
        });
    }
    ns::write_messages(pool, n, p, asset.0, asset.1, root, rendered, &summaries, delayed, now, zone).await?;
    Ok(())
}

pub async fn plan_context(
    pool: &canvas_db::PgPool,
    name: &str,
    users: &[i64],
    root_account_id: i64,
    courses: &[i64],
) -> Result<Option<(Notification, Plan)>, crate::api::Fallback> {
    let Some(n) = ns::notification_by_name(pool, name).await? else {
        return Ok(None);
    };
    if suppressed(pool, root_account_id, n.category.as_deref().unwrap_or("")).await? {
        return Ok(None);
    }
    let p = ns::plan_for(pool, &n, users, courses, Some(root_account_id), None, None).await?;
    Ok(Some((n, p)))
}

/// Whether `flag` is on for root account `root_account_id`.
pub async fn root_flag_on(
    ctx: &crate::ctx::Ctx,
    root_account_id: i64,
    flag: &str,
) -> Result<bool, crate::api::Fallback> {
    let pool = ctx.app.db.default_pool();
    let fenv = canvas_flags::Env {
        pool,
        registry: &ctx.app.flags,
        site_admin_id: Some(crate::site_admin::id(ctx).await?),
        domain_root_account_id: Some(ctx.domain_root_account.id),
        local: ctx.app.test_mode,
    };
    let target = canvas_flags::Target::existing(&fenv, canvas_db::feature_flags::ContextRef::Account(root_account_id)).await?;
    Ok(fenv.feature_enabled(&target, flag).await?)
}

/// `Account#suppress_notification?(notification)` for the root account.
pub async fn suppressed(
    pool: &canvas_db::PgPool,
    root_account_id: i64,
    category: &str,
) -> Result<bool, crate::api::Fallback> {
    let text = ns::account_settings(pool, root_account_id).await?;
    let settings = canvas_policy::facts::Settings::parse(text.as_deref());
    let Some(v) = settings.get("suppress_notifications") else {
        return Ok(false);
    };
    if let Some(b) = v.as_bool() {
        return Ok(b);
    }
    if let Some(list) = v.as_vec() {
        // `category_slug`
        let slug: String = category
            .replace(' ', "_")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect::<String>()
            .to_lowercase();
        return Ok(list.iter().any(|x| x.as_str() == Some(slug.as_str())));
    }
    Ok(false)
}

/// `Message#outgoing_email_default_name_for_messages`: the root account's
/// `outgoing_email_default_name` setting, else `HostUrl.outgoing_email_default_name`
/// (`outgoing_mail.yml`'s `default_name`, else `"Instructure Canvas"`).
pub async fn outgoing_email_default_name(
    pool: &canvas_db::PgPool,
    root_account_id: i64,
) -> Result<String, crate::api::Fallback> {
    if root_account_id > 0 {
        let text = ns::account_settings(pool, root_account_id).await?;
        let settings = canvas_policy::facts::Settings::parse(text.as_deref());
        if let Some(name) = settings.get("outgoing_email_default_name").and_then(|v| v.as_str()) {
            return Ok(name.to_string());
        }
    }
    Ok(crate::api::outgoing_mail::config()
        .default_name
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Instructure Canvas".to_string()))
}

/// `Notification#category_display_name` in `locale`.
pub fn category_display_name(locale: &str, category: &str) -> String {
    let tr = |k: &str, def: &str| crate::i18n::t(locale, k, def, &[]);
    let tri = |def: &str| crate::i18n::t_inferred(locale, def, &[]);
    match category {
        "Announcement" => tr("notification.announcement_display", "Announcement"),
        "Announcement Created By You" => tr("notification.announcement_created_by_you_display", "Announcement Created By You"),
        "Course Content" => tr("notification.course_content_display", "Course Content"),
        "Files" => tr("notification.files_display", "Files"),
        "Discussion" => tr("notification.discussion_display", "New Topic"),
        "DiscussionEntry" => tr("notification.discussion_post_display", "New Reply"),
        "DiscussionMention" => tri("New Mention"),
        "ReportedReply" => tri("Reported Reply"),
        "Due Date" => tr("notification.due_date_display", "Due Date"),
        "Grading" => tr("notification.grading_display", "Grading"),
        "Late Grading" => tr("notification.late_grading_display", "Late Grading"),
        "All Submissions" => tr("notification.all_submissions_display", "All Submissions"),
        "Submission Comment" => tr("notification.submission_comment_display", "Submission Comment"),
        "Grading Policies" => tr("notification.grading_policies_display", "Grading Policies"),
        "Invitation" => tr("notification.invitation_display", "Invitation"),
        "Other" => tr("notification.other_display", "Administrative Notifications"),
        "Calendar" => tr("notification.calendar_display", "Calendar"),
        "Student Appointment Signups" => tr("notification.student_appointment_display", "Student Appointment Signups"),
        "Appointment Availability" => tr("notification.appointment_availability_display", "Appointment Availability"),
        "Appointment Signups" => tr("notification.appointment_signups_display", "Appointment Signups"),
        "Appointment Cancelations" => tr("notification.appointment_cancelations_display", "Appointment Cancellations"),
        "Conversation Message" => tr("notification.conversation_message_display", "Conversation Message"),
        "Added To Conversation" => tr("notification.added_to_conversation_display", "Added To Conversation"),
        "Conversation Created" => tr("notification.conversation_created_display", "Conversations Created By Me"),
        "Membership Update" => tr("notification.membership_update_display", "Membership Update"),
        "Reminder" => tr("notification.reminder_display", "Reminder"),
        "Recording Ready" => tr("notification.recording_ready_display", "Recording Ready"),
        "Blueprint" => tr("notification.blueprint_display", "Blueprint Sync"),
        "Content Link Error" => tr("notification.content_link_error_display", "Content Link Error"),
        "Account Notification" => tr("notification.account_notification_display", "Global Announcements"),
        _ => crate::i18n::t(locale, "notification.missing_display_display", "For %{category} notifications", &[("category", category)]),
    }
}

/// `Notification#category_slug`.
pub fn category_slug(category: &str) -> String {
    category.replace(' ', "_").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>().to_lowercase()
}

/// ActiveSupport's `Array#to_sentence` in English.
pub fn to_sentence(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [head @ .., last] => format!("{}, and {last}", head.join(", ")),
    }
}

/// A reservation (a child calendar event of an appointment group slot).
pub struct ReservationMsg<'a> {
    pub ag_id: i64,
    pub title: &'a str,
    pub start_at: Option<crate::time_parse::WideTime>,
    /// The participant (`asset.context.name`): user name or group name.
    pub attendee: &'a str,
    /// For group signups (`participant_type == "Group"`): `asset.participants.map(&:name).to_sentence`.
    pub group_attendees: Option<&'a str>,
    /// `contexts_for_user(recipient)` names joined (for `appointment_reserved_by_user` subject).
    pub subject_courses: &'a str,
    /// `contexts.first.name` for Group, else `contexts_for_user(recipient)` names joined.
    pub body_courses: &'a str,
    pub available_slots: Option<i64>,
    pub updating_user: &'a str,
    pub cancel_reason: Option<&'a str>,
}

/// `appointment_canceled_by_user.email.erb` and `.email.html.erb`; `can_read`
/// (an instructor, not an observer) adds the slots count and the link.
pub fn appointment_canceled_by_user(
    base: &str,
    m: &ReservationMsg,
    can_read: bool,
    now: chrono::NaiveDateTime,
) -> Rendered {
    let slots = m.available_slots.filter(|_| can_read);
    let link = format!("{base}/appointment_groups/{}", m.ag_id);
    let when = m.start_at.map(|s| canvas_serializers::locked_for::datetime_string_event(s, now)).unwrap_or_default();
    let reason = m.cancel_reason.unwrap_or("none given");
    let mut body = format!(
        "\n{u} canceled his/her reservation for \"{t}\".\n\nAppointment details:\nDate/time: {when}\n",
        u = m.updating_user,
        t = m.title,
    );
    if let Some(att) = m.group_attendees {
        body.push_str(&format!("Attendees: {att}\nGroup: {}\n", m.attendee));
    } else {
        body.push_str(&format!("Attendee: {}\n", m.attendee));
    }
    body.push_str(&format!("Course: {}\n", m.body_courses));
    if let Some(n) = slots {
        body.push_str(&format!("Available time slots: {n}\n"));
    }
    body.push_str(&format!("\nReason for canceling:\n{reason}\n\n"));
    if can_read {
        body.push_str(&format!("View the appointment at the following link: {link}\n"));
    }
    let row = |indent: &str, label: &str, value: &str| {
        format!(
            "{indent}<tr>\n{indent}    <td style=\"padding-right: 10px;\" valign=\"top\">{label}:</td>\n{indent}    <td valign=\"top\">{}</td>\n{indent}</tr>\n",
            html_escape(value)
        )
    };
    // the unread footer block leaves a blank line
    let mut inner = format!(
        "{}\n<p>{} canceled his/her reservation for {}.</p>\n\n<strong>Appointment Details:</strong>\n<p>\n<table border=\"0\" style=\"font-size: 14px; color: #444444;\n    font-family: 'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif';\n    border-collapse: collapse;\">\n",
        if can_read { "" } else { "\n" },
        html_escape(m.updating_user),
        html_escape(m.title)
    );
    inner.push_str(&row("    ", "Date/Time", &when));
    if let Some(att) = m.group_attendees {
        inner.push_str(&row("      ", "Attendees", att));
        inner.push_str(&row("      ", "Group", m.attendee));
    } else {
        inner.push_str(&row("      ", "Attendee", m.attendee));
    }
    inner.push_str(&format!(
        "    <tr>\n      <td style=\"padding-right: 10px;\" valign=\"top\">Course:</td>\n      <td valign=\"top\">{}</td>\n    </tr>\n",
        html_escape(m.body_courses)
    ));
    if let Some(n) = slots {
        inner.push_str(&row("      ", "Available time slots", &n.to_string()));
    }
    inner.push_str(&format!(
        "</table>\n<p style=\"font-weight: bold;\">Reason for canceling</p>\n<p>{}</p>\n",
        html_escape(reason)
    ));
    let footer = format!("<a href=\"{}\">\n    Click here to view the appointment\n  </a>", html_escape(&link));
    Rendered {
        subject: format!("Reservation canceled for {} ({})", m.title, m.body_courses),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, can_read.then_some(footer.as_str())),
        url: Some(link),
        from_name: Some(m.attendee.to_string()),
        reply_to_name: None,
    }
}

/// `appointment_deleted_for_user.email.erb` and `.email.html.erb` for a
/// reservation deleted by someone else; `ag_active` adds the sign-up line.
pub fn appointment_deleted_for_user(
    base: &str,
    m: &ReservationMsg,
    ag_active: bool,
    now: chrono::NaiveDateTime,
) -> Rendered {
    let link = format!("{base}/appointment_groups/{}", m.ag_id);
    let when = m.start_at.map(|s| canvas_serializers::locked_for::datetime_string_event(s, now)).unwrap_or_default();
    let reason = m.cancel_reason.unwrap_or("none given");
    let mut body = format!(
        "\n{u} canceled your time slot for \"{t}\".\n\nAppointment details:\nDate/time: {when}\n",
        u = m.updating_user,
        t = m.title,
    );
    if let Some(att) = m.group_attendees {
        body.push_str(&format!("Attendees: {att}\nGroup: {}\n", m.attendee));
    } else {
        body.push_str(&format!("Attendee: {}\n", m.attendee));
    }
    body.push_str(&format!("Course: {}\n\nReason for canceling:\n{reason}\n\n", m.body_courses));
    if ag_active {
        body.push_str(&format!("Sign up for a different time slot at the following link: {link}\n"));
    }
    let row = |indent: &str, label: &str, value: &str| {
        format!(
            "{indent}<tr>\n{indent}    <td style=\"padding-right: 10px;\" valign=\"top\">{label}:</td>\n{indent}    <td valign=\"top\">{}</td>\n{indent}</tr>\n",
            html_escape(value)
        )
    };
    let mut inner = format!(
        "\n<p>{} canceled your time slot for {}.</p>\n\n<strong>Appointment Details:</strong>\n<p>\n<table border=\"0\" style=\"font-size: 14px; color: #444444;\n    font-family: 'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif';\n    border-collapse: collapse;\">\n",
        html_escape(m.updating_user),
        html_escape(m.title)
    );
    inner.push_str(&row("    ", "Date/Time", &when));
    if let Some(att) = m.group_attendees {
        inner.push_str(&row("      ", "Attendees", att));
        inner.push_str(&row("      ", "Group", m.attendee));
    } else {
        inner.push_str(&row("      ", "Attendee", m.attendee));
    }
    inner.push_str(&row("    ", "Course", m.body_courses));
    inner.push_str(&format!(
        "</table>\n<p style=\"font-weight: bold;\">Reason for canceling</p>\n<p>{}</p>\n",
        html_escape(reason)
    ));
    let footer = format!(
        "<a href=\"{}\">\n    Click here to sign up for a different time slot\n  </a>",
        html_escape(&link)
    );
    Rendered {
        subject: format!("Your time slot for {} has been canceled ({})", m.title, m.body_courses),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(m.attendee.to_string()),
        reply_to_name: None,
    }
}

/// `appointment_group_deleted.email.erb` and `.email.html.erb`.
pub fn appointment_group_deleted(
    base: &str,
    m: &AppointmentGroupMsg,
    cancel_reason: Option<&str>,
    now: chrono::NaiveDateTime,
) -> Rendered {
    let link = format!("{base}/appointment_groups");
    let dates = date_range_no_words(m.start_at, m.end_at, now);
    let reason = cancel_reason.unwrap_or("none given");
    let body = format!(
        "\nAll appointments for \"{t}\" have been canceled.\n\nAppointment details:\nDate(s): {dates}\nCourse: {c}<br>\n\nReason for canceling:\n{reason}\n",
        t = m.title,
        c = m.body_courses
    );
    let row = |label: &str, value: &str| {
        format!(
            "    <tr>\n        <td style=\"padding-right: 10px;\" valign=\"top\">{label}:</td>\n        <td valign=\"top\">{}</td>\n    </tr>\n",
            html_escape(value)
        )
    };
    let mut inner = format!(
        "\n<p>All appointments for {} have been canceled.</p>\n\n<p><strong>Appointment Details:</strong></p>\n<table border=\"0\" style=\"font-size: 14px; color: #444444;\n    font-family: 'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif';\n    border-collapse: collapse;\">\n",
        html_escape(m.title)
    );
    if m.end_at.is_some() {
        inner.push_str(&row("Date(s)", &dates));
    }
    inner.push_str(&row("Course", m.body_courses));
    inner.push_str(&format!(
        "</table>\n<p style=\"font-weight: bold;\">Reason for canceling</p>\n<p>{}</p>\n",
        html_escape(reason)
    ));
    let footer = format!("<a href=\"{}\">\n    View the appointment\n  </a>", html_escape(&link));
    Rendered {
        subject: format!("Appointments for {} have been canceled ({})", m.title, m.subject_courses),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(m.from_name.to_string()),
        reply_to_name: None,
    }
}

/// `New Announcement` and `Announcement Created By You` for a published, available
/// course announcement, planned before the topic's writes; [`AnnouncementBroadcast::send`]
/// renders and writes them once the topic is saved.
pub struct AnnouncementBroadcast {
    items: Vec<(Notification, Plan)>,
    context: (&'static str, i64),
    course_name: String,
    root_account_id: i64,
    can_reply_users: std::collections::HashSet<i64>,
}

/// What `plan_announcement` needs about the course and topic.
pub struct AnnouncementFacts<'a> {
    pub course_id: i64,
    pub root_account_id: i64,
    pub author: Option<i64>,
    /// After the save.
    pub locked: bool,
    pub section_specific: bool,
    pub message: Option<&'a str>,
    /// `visible_to_admins_only?` (a past `lock_at`): the participating admins
    /// who can moderate the forum
    pub admins_only: bool,
}

pub async fn plan_announcement(
    pool: &canvas_db::PgPool,
    f: &AnnouncementFacts<'_>,
) -> Result<Option<AnnouncementBroadcast>, crate::api::Fallback> {
    plan_announcement_sections(pool, f, None).await
}

/// [`plan_announcement`] with optional `section_ids` for section-specific announcements.
pub async fn plan_announcement_sections(
    pool: &canvas_db::PgPool,
    f: &AnnouncementFacts<'_>,
    section_ids: Option<&[i64]>,
) -> Result<Option<AnnouncementBroadcast>, crate::api::Fallback> {
    plan_context_announcement(pool, f, section_ids, None).await
}

pub async fn plan_context_announcement(
    pool: &canvas_db::PgPool,
    f: &AnnouncementFacts<'_>,
    section_ids: Option<&[i64]>,
    group: Option<i64>,
) -> Result<Option<AnnouncementBroadcast>, crate::api::Fallback> {
    use canvas_policy::Policy;
    use canvas_policy::ids::{CourseId, UserId};
    // `send_notification_for_context?`
    if !ns::course_available(pool, f.course_id).await? {
        return Ok(None);
    }
    let names = ["New Announcement", "Announcement Created By You"];
    if !canvas_db::calendar_rows::has_any_notification(pool, &names).await? {
        return Ok(None);
    }
    // `new_announcement_recipients`: participants (observers too) who can read
    // announcements, filtered by section visibility if section-specific, minus the author
    let mut potential = if let Some(id) = group {
        let mut users = ns::group_participants_with_observers(pool, id, Some(f.course_id)).await?;
        users.extend(canvas_db::notify_enrollment_rows::course_instructors_by_date(pool, f.course_id).await?);
        users.sort_unstable();
        users.dedup();
        users
    } else if f.admins_only {
        ns::course_participating_admin_ids(pool, f.course_id).await?
    } else {
        ns::course_participants_with_observers_by_date(pool, f.course_id).await?
    };
    potential.retain(|u| Some(*u) != f.author);
    if f.section_specific {
        // a section-specific announcement's caller names its sections; none
        // leaves only the users no section limits
        let sids = section_ids.unwrap_or(&[]);
        potential = ns::announcement_section_users(pool, f.course_id, sids, &potential).await?;
    }
    let now = chrono::Utc::now().naive_utc();
    let mut policy_users = potential.clone();
    if let Some(a) = f.author {
        policy_users.push(a);
    }
    let facts = load_topic_policy_facts(pool, group, f.course_id, &policy_users).await?;
    let (recipients, post_to_forum_users): (Vec<i64>, std::collections::HashSet<i64>) = {
        let pol = Policy::new(&facts, &NoFlags, now);
        let course = facts.courses.get(&CourseId(f.course_id));
        // Announcement's polymorphic context supplies its own #course.
        // On groups that association is nil, so users_with_permissions
        // checks the group itself, including for observers.
        let grants = |uid, right| match group {
            Some(id) => facts.group_facts.groups.get(&id).is_some_and(|g| pol.grants(g, Some(UserId(uid)), right)),
            None => course.is_some_and(|c| pol.grants(c, Some(UserId(uid)), right)),
        };
        let recips: Vec<i64> = potential
            .into_iter()
            .filter(|&uid| grants(uid, "read_announcements"))
            .filter(|&uid| !f.admins_only || grants(uid, "moderate_forum"))
            .collect();
        let can_post: std::collections::HashSet<i64> = recips
            .iter()
            .copied()
            .filter(|&uid| grants(uid, "post_to_forum")
                && (!f.locked || (grants(uid, "read_forum") && grants(uid, "moderate_forum"))))
            .collect();
        (recips, can_post)
    };

    let mut items = Vec::new();
    if let Some(p) = plan_context(pool, "New Announcement", &recipients, f.root_account_id, &[f.course_id]).await? {
        items.push(p);
    }
    if let Some(author) = f.author {
        if let Some(p) = plan_context(pool, "Announcement Created By You", &[author], f.root_account_id, &[f.course_id]).await? {
            items.push(p);
        }
    }
    let mut can_reply_users = std::collections::HashSet::new();
    if items.iter().any(|(_, p)| !p.deliveries.is_empty() || !p.summaries.is_empty()) {
        let msg = f.message.unwrap_or("");
        validate_simple_html(msg, true)?;
        let comments_disabled = ns::course_locks_announcements(pool, f.course_id).await?;
        if !comments_disabled {
            for (n, p) in &items {
                if n.name == "New Announcement" {
                    for d in &p.deliveries {
                        let uid = d.user_id;
                        let can_reply = Some(uid) == f.author || post_to_forum_users.contains(&uid);
                        if can_reply {
                            can_reply_users.insert(uid);
                        }
                    }
                }
            }
        }
    }
    let (table, id) = group.map_or(("courses", f.course_id), |id| ("groups", id));
    let course_name = ns::names(pool, table, &[id]).await?.pop().unwrap_or_default();
    Ok(Some(AnnouncementBroadcast {
        items,
        context: (table, id),
        course_name,
        root_account_id: f.root_account_id,
        can_reply_users,
    }))
}

/// Reject an over-depth template before committing its source content.
fn validate_simple_html(html: &str, announcement_tags: bool) -> Result<(), crate::api::Fallback> {
    canvas_a11y::html_text::message_text(html, "http://localhost")
        .map_err(|_| Fallback::raised("SystemStackError", "stack level too deep".into()))?;
    canvas_a11y::sanitize::html_to_simple_html(html, announcement_tags, "http://localhost")
        .map_err(crate::user_content::gumbo_limit)?;
    Ok(())
}

impl AnnouncementBroadcast {
    pub async fn send(
        self,
        pool: &canvas_db::PgPool,
        base: &str,
        topic_id: i64,
        title: &str,
        message: Option<&str>,
        now: chrono::NaiveDateTime,
    ) -> Result<(), crate::api::Fallback> {
        let raw = message.unwrap_or("");
        let default_shard = canvas_db::default_shard_id(pool).await?;
        // Each message renders on its recipient's shard, where Switchman's
        // `to_param` gives other shards' records the short `S~L` form
        let paths = |user_id: i64| {
            let viewer = canvas_core::id::GlobalId(user_id).shard();
            let (table, id) = self.context;
            (
                format!("{table}/{}", param_on_shard(id, viewer, default_shard)),
                param_on_shard(topic_id, viewer, default_shard),
            )
        };
        for (n, p) in &self.items {
            let mut rendered = Vec::with_capacity(p.deliveries.len());
            for d in &p.deliveries {
                let (context_path, topic) = paths(d.user_id);
                rendered.push(if n.name == "Announcement Created By You" {
                    announcement_created_by_you(base, &context_path, &self.course_name, &topic, title, raw)
                } else {
                    let replyable = self.can_reply_users.contains(&d.user_id);
                    new_announcement(base, &context_path, &self.course_name, &topic, title, raw, replyable)
                });
            }
            // the request broadcasts with the login shard active
            if p.summaries.is_empty() {
                ns::write_in_zone_dispatching_on(
                    pool, n, p, "DiscussionTopic", topic_id, Some(self.root_account_id), &rendered, now, "Etc/UTC", now, 0,
                )
                .await?;
                continue;
            }
            write_notice(pool, n, p, ("DiscussionTopic", topic_id), Some(self.root_account_id), &rendered, now, |user_id| {
                let text = canvas_a11y::html_text::message_text(raw, base).unwrap_or_default();
                let (context_path, topic) = paths(user_id);
                let link = format!("{base}/{context_path}/announcements/{topic}");
                (format!("{title}: {}", self.course_name), Some(link), format!("\n{}\n", truncate_text(&text, 500)))
            }).await?;
        }
        Ok(())
    }
}

/// Switchman `to_param` of `id` while `viewer_shard` (0: the default shard)
/// is active: the local id on its own shard, `S~L` elsewhere.
fn param_on_shard(id: i64, viewer_shard: i64, default_shard: i64) -> String {
    let g = canvas_core::id::GlobalId(id);
    match g.shard() {
        s if s == viewer_shard => g.local().to_string(),
        0 => format!("{default_shard}~{id}"),
        _ => g.to_param(),
    }
}

/// `new_announcement.email.erb` and `.email.html.erb`.
fn new_announcement(
    base: &str,
    context_path: &str,
    course_name: &str,
    topic_id: &str,
    title: &str,
    message: &str,
    replyable: bool,
) -> Rendered {
    let link = format!("{base}/{context_path}/announcements/{topic_id}");
    let text = canvas_a11y::html_text::message_text(message, base).unwrap_or_default();
    let simple = canvas_a11y::sanitize::html_to_simple_html(message, true, base).unwrap_or_default();
    let body = format!("{text}\n\n\n{link}\n");
    let inner = if replyable {
        let context = if context_path.starts_with("groups/") { "group" } else { "course" };
        format!(
            "\n{simple}\n\n\n<p>\n    Replies to this email will be posted as a reply to the announcement, which will be seen by everyone in the {context}.\n</p>\n"
        )
    } else {
        format!("\n{simple}\n\n\n")
    };
    let footer = format!("<a href=\"{}\">\n    View announcement\n  </a>", html_escape(&link));
    Rendered {
        subject: format!("{title}: {course_name}"),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(course_name.to_string()),
        reply_to_name: None,
    }
}

/// `announcement_created_by_you.email.erb` and `.email.html.erb`.
fn announcement_created_by_you(
    base: &str,
    context_path: &str,
    course_name: &str,
    topic_id: &str,
    title: &str,
    message: &str,
) -> Rendered {
    let link = format!("{base}/{context_path}/announcements/{topic_id}");
    let text = canvas_a11y::html_text::message_text(message, base).unwrap_or_default();
    let simple = canvas_a11y::sanitize::html_to_simple_html(message, true, base).unwrap_or_default();
    let body = format!("\nYou created this Announcement:\n\n{text}\n\n\n{link}\n");
    let inner = format!("\nYou created this Announcement:\n\n{simple}\n\n");
    let footer = format!("<a href=\"{}\">\n    View Announcement\n  </a>", html_escape(&link));
    Rendered {
        subject: format!("{title}: {course_name}"),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(course_name.to_string()),
        reply_to_name: None,
    }
}

pub fn event_time(
    start_at: Option<crate::time_parse::WideTime>,
    end_at: Option<crate::time_parse::WideTime>,
    now: chrono::NaiveDateTime,
) -> String {
    let dt = |d| canvas_serializers::locked_for::datetime_string_event(d, now);
    match (start_at, end_at) {
        (None, None) => "No Time Set".to_string(),
        (Some(s), None) => dt(s),
        (Some(s), Some(e)) if e == s => dt(s),
        (Some(s), Some(e)) => format!("from {} to {}", dt(s), dt(e)),
        (None, Some(e)) => format!("from  to {}", dt(e)),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn event_summary(
    zone: &CalTz,
    base: &str,
    path: &str,
    course: &str,
    event: &canvas_db::calendar_rows::CalendarEventRow,
    changed: bool,
    recurrence: Option<&str>,
    now: chrono::NaiveDateTime,
) -> (String, Option<String>, String) {
    let title = event.title.as_deref().unwrap_or_default();
    let subject = if changed { format!("Event Date Changed: {title}, {course}") } else { format!("New Event - {title}, {course}") };
    let link = format!("{base}{path}/calendar_events/{}", event.id);
    let when = canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(zone), || event_time(event.start_at, event.end_at, now));
    let mut body = format!("\n  {when}\n");
    if let Some(rule) = recurrence {
        body.push_str(&format!("  {rule}\n"));
    }
    (subject, Some(link), body)
}

/// `event_date_changed.email.erb` and `.email.html.erb` for a course event, in UTC.
pub fn event_date_changed(
    base: &str,
    ctx_path: &str,
    course_name: &str,
    event_id: i64,
    title: &str,
    start_at: Option<crate::time_parse::WideTime>,
    end_at: Option<crate::time_parse::WideTime>,
    now: chrono::NaiveDateTime,
) -> Rendered {
    let link = format!("{base}{ctx_path}/calendar_events/{event_id}");
    let when = event_time(start_at, end_at, now);
    let sentence = format!("The event, {title}, for the course, {course_name}, has changed times. It's now:");
    let body = format!("\n{sentence}\n\n  {when}\n\nYou can see details here:\n{link}\n");
    let inner = format!(
        "\n<p>\n{}\n</p>\n\n<p><em>\n  {}\n</em></p>\n",
        html_escape(&sentence),
        html_escape(&when)
    );
    let footer = format!("<a href=\"{}\">\n    You can see details here\n  </a>", html_escape(&link));
    Rendered {
        subject: format!("Event Date Changed: {title}, {course_name}"),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(course_name.to_string()),
        reply_to_name: None,
    }
}

/// `new_event_created.email.erb` and `.email.html.erb`; `ctx_path` is the
/// context's path (`/courses/1`, `/groups/1`, `/course_sections/1`, `/users/1`).
#[allow(clippy::too_many_arguments)]
pub fn new_event_created(
    base: &str,
    ctx_path: &str,
    course_name: &str,
    event_id: i64,
    title: &str,
    start_at: Option<crate::time_parse::WideTime>,
    end_at: Option<crate::time_parse::WideTime>,
    now: chrono::NaiveDateTime,
) -> Rendered {
    new_event_created_with_rrule(base, ctx_path, course_name, event_id, title, start_at, end_at, None, now)
}

/// [`new_event_created`] for a series event: its `rrule_to_natural_language`
/// line (blank when the helper returns nil).
#[allow(clippy::too_many_arguments)]
pub fn new_event_created_with_rrule(
    base: &str,
    ctx_path: &str,
    course_name: &str,
    event_id: i64,
    title: &str,
    start_at: Option<crate::time_parse::WideTime>,
    end_at: Option<crate::time_parse::WideTime>,
    rrule_nl: Option<&str>,
    now: chrono::NaiveDateTime,
) -> Rendered {
    let link = format!("{base}{ctx_path}/calendar_events/{event_id}");
    let when = event_time(start_at, end_at, now);
    let sentence = format!("There's a new event scheduled for {course_name} that you should be aware of:");
    let body = match rrule_nl {
        Some(nl) => format!("\n{sentence}\n\n{title}\n\n  {when}\n  {nl}\n\nYou can see details here:\n{link}\n"),
        None => format!("\n{sentence}\n\n{title}\n\n  {when}\n\nYou can see details here:\n{link}\n"),
    };
    let inner = match rrule_nl {
        Some(nl) => format!(
            "\n<p>{}</p>\n\n<p><strong>{}</strong></p>\n\n<p><em>\n    {}\n</em>\n    <div>\n      {}\n    </div>\n</p>\n\n",
            html_escape(&sentence),
            html_escape(title),
            html_escape(&when),
            html_escape(nl),
        ),
        None => format!(
            "\n<p>{}</p>\n\n<p><strong>{}</strong></p>\n\n<p><em>\n    {}\n</em>\n</p>\n\n",
            html_escape(&sentence),
            html_escape(title),
            html_escape(&when),
        ),
    };
    let footer = format!("<a href=\"{}\">\n    You can see details here\n  </a>", html_escape(&link));
    Rendered {
        subject: format!("New Event - {title}, {course_name}"),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(course_name.to_string()),
        reply_to_name: None,
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn conference_notice(
    pool: &canvas_db::PgPool, n: &Notification, plan: &Plan, id: i64, root: i64,
    mail: Rendered, title: &str, now: chrono::NaiveDateTime, zone: (&str, chrono::NaiveDateTime),
) -> Result<(), Fallback> {
    let asset = ("WebConference", id);
    let rendered = vec![mail.clone(); plan.deliveries.len()];
    write_notice_in_zone(pool, n, plan, asset, asset, Some(root), &rendered, now, zone, |_| {
        let name = mail.from_name.as_deref().unwrap_or_default();
        let body = if n.name == "Web Conference Recording Ready" {
            format!("\nYour recording of {title} for {name} is ready.\n")
        } else {
            format!("\nYou've been invited to participate in a web conference, {title} for {name}.\n")
        };
        (mail.subject.clone(), mail.url.clone(), body)
    }).await
}

/// `web_conference_invitation.email.erb` and `.email.html.erb` for a course conference.
pub fn web_conference_invitation(base: &str, course_id: i64, course_name: &str, title: &str) -> Rendered {
    let link = format!("{base}/courses/{course_id}/conferences");
    let body = format!(
        "\nYou've been invited to participate in a web conference, {title} for {course_name}.\n\nYou can see the details here: {link}\n"
    );
    // `t` escapes the whole sentence, its apostrophe included
    let sentence = format!("You've been invited to participate in a web conference, {title} for {course_name}.");
    let inner = format!("\n<p>{}</p>\n", html_escape(&sentence));
    let footer = format!("<a href=\"{}\">\n    Click here to see the details\n  </a>", html_escape(&link));
    Rendered {
        subject: format!("Web Conference Invitation: {course_name}"),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(course_name.to_string()),
        reply_to_name: None,
    }
}

/// `rubric_assessment_submission_reminder.email.erb` and `.email.html.erb`.
pub fn rubric_assessment_submission_reminder(
    base: &str,
    course_id: i64,
    course_name: &str,
    assignment_id: i64,
    assignment_title: &str,
    submission_user_id: i64,
    anonymous_peer_reviews: bool,
    anonymous_id: Option<&str>,
) -> Rendered {
    let link = if anonymous_peer_reviews {
        format!(
            "{base}/courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{}",
            anonymous_id.unwrap_or("")
        )
    } else {
        format!(
            "{base}/courses/{course_id}/assignments/{assignment_id}/submissions/{submission_user_id}"
        )
    };
    let body = format!(
        "\nYou've been reminded to assess: {assignment_title}, {course_name}:\n\nYou can review the assessment and submit your entry here:\n{link}\n"
    );
    let sentence = format!("You've been reminded to assess {assignment_title}, {course_name}:");
    let inner = format!("\n<p>{}</p>\n\n", html_escape(&sentence));
    let footer = format!(
        "<a href=\"{}\">\n    Click here to review the assessment and submit your entry\n  </a>",
        html_escape(&link)
    );
    Rendered {
        subject: format!("Reminder to Assess: {assignment_title}, {course_name}"),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(course_name.to_string()),
        reply_to_name: None,
    }
}

/// `peer_review_invitation.email.erb` and `.email.html.erb`.
pub fn peer_review_invitation(
    base: &str,
    course_id: i64,
    course_name: &str,
    assignment_id: i64,
    submission_user_id: i64,
    reviewee_name: &str,
    anonymous_peer_reviews: bool,
    anonymous_id: Option<&str>,
) -> Rendered {
    let link = if anonymous_peer_reviews {
        format!(
            "{base}/courses/{course_id}/assignments/{assignment_id}/anonymous_submissions/{}",
            anonymous_id.unwrap_or("")
        )
    } else {
        format!(
            "{base}/courses/{course_id}/assignments/{assignment_id}/submissions/{submission_user_id}"
        )
    };
    let reviewee = if anonymous_peer_reviews {
        "Anonymous User"
    } else {
        reviewee_name
    };
    let body = format!(
        "\nYou've been invited to peer review {reviewee}. Follow this link to review them: {link}.\n"
    );
    let inner = format!(
        "\nYou&#39;ve been invited to peer review {}. Follow the link below to review them!\n",
        html_escape(reviewee)
    );
    let footer = format!(
        "<a href=\"{}\">\n    Click here to complete your review\n  </a>",
        html_escape(&link)
    );
    Rendered {
        subject: format!("Assigned peer review for {reviewee}"),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(course_name.to_string()),
        reply_to_name: None,
    }
}

/// What `appointment_group_published` / `_updated` / `_deleted` show.
pub struct AppointmentGroupMsg<'a> {
    pub ag_id: i64,
    pub title: &'a str,
    pub start_at: Option<crate::time_parse::WideTime>,
    pub end_at: Option<crate::time_parse::WideTime>,
    /// `Some(group_category.name)` for Group signup, else Individual.
    pub group_category: Option<&'a str>,
    /// `contexts_for_user(user)` names joined (for subject).
    pub subject_courses: &'a str,
    /// `contexts.first.name` for Group signup, else `contexts_for_user(user)`.
    pub body_courses: &'a str,
    /// `infer_from_name`: `subject_courses` if non-empty, else `contexts.first.name`.
    pub from_name: &'a str,
    /// `available_slots(current_only: true)` when the group limits participants.
    pub available_slots: Option<i64>,
}

/// `date_string(start_at, end_at, :no_words)` (`TextHelper.date_string`) in
/// the `locked_for::in_zone` zone.
pub fn date_range_no_words(start: Option<crate::time_parse::WideTime>, end: Option<crate::time_parse::WideTime>, now: chrono::NaiveDateTime) -> String {
    let Some(s) = start else { return String::new() };
    let local = canvas_serializers::locked_for::local;
    let now = local(now);
    let day = |d: crate::time_parse::WideTime| d.with_clock(local(d.representative));
    let sd = crate::i18n::date_string("en", day(s), now);
    match end.map(day) {
        Some(e) if e.civil_date() != day(s).civil_date() => crate::i18n::t(
            "en",
            "time.ranges.different_days",
            "%{start_date_and_time} to %{end_date_and_time}",
            &[("start_date_and_time", &sd), ("end_date_and_time", &crate::i18n::date_string("en", e, now))],
        ),
        _ => sd,
    }
}

/// `appointment_group_published.email.erb` and `.email.html.erb`.
pub fn appointment_group_published(base: &str, m: &AppointmentGroupMsg, now: chrono::NaiveDateTime) -> Rendered {
    appointment_group_notice(base, m, now, false)
}

/// `appointment_group_updated`: [`appointment_group_published`] with its own
/// subject and sentence (new time slots on an active group).
pub fn appointment_group_updated(base: &str, m: &AppointmentGroupMsg, now: chrono::NaiveDateTime) -> Rendered {
    appointment_group_notice(base, m, now, true)
}

fn appointment_group_notice(base: &str, m: &AppointmentGroupMsg, now: chrono::NaiveDateTime, updated: bool) -> Rendered {
    let link = format!("{base}/appointment_groups/{}", m.ag_id);
    let dates = date_range_no_words(m.start_at, m.end_at, now);
    let sentence = if updated {
        format!("Time slots have been added to \"{}\" and are available for signup.", m.title)
    } else {
        format!("Time slots for \"{}\" are now available for signup.", m.title)
    };
    let signup_type = match m.group_category {
        Some(cat) => format!("Group ({cat})"),
        None => "Individual".to_string(),
    };
    let mut body = format!(
        "\n{sentence}\n\nAppointment details:\nDate(s): {dates}\nSignup Type: {signup_type}\nCourse: {}\n",
        m.body_courses
    );
    if let Some(n) = m.available_slots {
        body.push_str(&format!("Available time slots: {n}\n"));
    }
    body.push_str(&format!("\nSign up for a time slot at the following link: {link}\n"));
    let row = |indent: &str, label: &str, value: &str| {
        format!(
            "{indent}<tr>\n{indent}    <td style=\"padding-right: 10px;\" valign=\"top\">{label}:</td>\n{indent}    <td valign=\"top\">{}</td>\n{indent}</tr>\n",
            html_escape(value)
        )
    };
    let mut inner = format!(
        "\n<p>{}</p>\n\n<p><strong>Appointment Details:</strong></p>\n<table border=\"0\" style=\"font-size: 14px; color: #444444;\n    font-family: 'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif';\n    border-collapse: collapse;\">\n",
        html_escape(&sentence)
    );
    inner.push_str(&row("    ", "Date(s)", &dates));
    inner.push_str(&row("    ", "Signup Type", &signup_type));
    inner.push_str(&row("    ", "Course", m.body_courses));
    if let Some(n) = m.available_slots {
        inner.push_str(&row("      ", "Available time slots", &n.to_string()));
    }
    inner.push_str("</table>\n");
    let footer = format!("<a href=\"{}\">\n    Sign up for a time slot\n  </a>", html_escape(&link));
    Rendered {
        subject: if updated {
            format!("Appointment \"{}\" has been updated ({})", m.title, m.subject_courses)
        } else {
            format!("Appointment \"{}\" is available for signup ({})", m.title, m.subject_courses)
        },
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(m.from_name.to_string()),
        reply_to_name: None,
    }
}

/// `appointment_reserved_by_user` (to the instructors and observers) and
/// `appointment_reserved_for_user` (to the participant). A `by_user` recipient
/// who can't read the reservation (an observer) gets no slots count or link.
pub fn appointment_reserved(
    base: &str,
    m: &ReservationMsg,
    reservation_id: i64,
    by_user: bool,
    can_read: bool,
    now: chrono::NaiveDateTime,
) -> Rendered {
    let unread = by_user && !can_read;
    let slots = m.available_slots.filter(|_| !unread);
    let link = format!("{base}/appointment_groups/{}?event_id={reservation_id}", m.ag_id);
    let when = m.start_at.map(|s| canvas_serializers::locked_for::datetime_string_event(s, now)).unwrap_or_default();
    let sentence = if by_user {
        format!("{} has signed up for \"{}\".", m.updating_user, m.title)
    } else {
        format!("{} has signed you up for \"{}\".", m.updating_user, m.title)
    };
    let mut body = format!(
        "\n{sentence}\n\nAppointment details:\nDate/time: {when}\n"
    );
    if let Some(att) = m.group_attendees {
        body.push_str(&format!("Attendees: {att}\nGroup: {}\n", m.attendee));
    } else {
        body.push_str(&format!("Attendee: {}\n", m.attendee));
    }
    body.push_str(&format!("Course: {}\n", m.body_courses));
    if let Some(n) = slots {
        body.push_str(&format!("Available time slots: {n}\n"));
    }
    if by_user && can_read {
        body.push_str(&format!("\nView the appointment at the following link: {link}\n"));
    } else if !by_user {
        body.push_str(&format!("\nSign up for a different time slot at the following link: {link}\n"));
    }
    let row = |indent: &str, label: &str, value: &str| {
        format!(
            "{indent}<tr>\n{indent}    <td style=\"padding-right: 10px;\" valign=\"top\">{label}:</td>\n{indent}    <td valign=\"top\">{}</td>\n{indent}</tr>\n",
            html_escape(value)
        )
    };
    // the unread footer block leaves a blank line
    let mut inner = format!(
        "{}\n<p>{}</p>\n\n<p><strong>Appointment Details:</strong></p>\n<table border=\"0\" style=\"font-size: 14px; color: #444444;\n    font-family: 'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif';\n    border-collapse: collapse;\">\n",
        if unread { "\n" } else { "" },
        html_escape(&sentence)
    );
    inner.push_str(&row("    ", "Date/time", &when));
    if let Some(att) = m.group_attendees {
        inner.push_str(&row("      ", "Attendees", att));
        inner.push_str(&row("      ", "Group", m.attendee));
    } else {
        inner.push_str(&row("      ", "Attendee", m.attendee));
    }
    inner.push_str(&row("    ", "Course", m.body_courses));
    if let Some(n) = slots {
        inner.push_str(&row("      ", "Available time slots", &n.to_string()));
    }
    inner.push_str("</table>\n");
    let footer = if by_user {
        format!("<a href=\"{}\">\n    View the appointment\n  </a>", html_escape(&link))
    } else {
        format!("<a href=\"{}\">\n    Sign up for a different time slot\n  </a>", html_escape(&link))
    };
    let subject = if by_user {
        format!("User signed up for \"{}\" ({})", m.title, m.subject_courses)
    } else {
        format!("You have been signed up for \"{}\"", m.title)
    };
    Rendered {
        subject,
        body: with_footer(base, &body),
        html_body: layout(base, &inner, (!unread).then_some(footer.as_str())),
        url: Some(link),
        // `asset.context`: the participant (User or Group)
        from_name: Some(m.attendee.to_string()),
        reply_to_name: None,
    }
}

/// What `DiscussionEntry`'s broadcast policy reads about a new entry.
pub struct EntryFacts<'a> {
    pub topic_id: i64,
    pub topic_user_id: Option<i64>,
    pub title: &'a str,
    pub is_announcement: bool,
    pub anonymous: bool,
    /// `"Course"` or `"Group"`.
    pub context_type: &'a str,
    pub context_id: i64,
    /// The topic's assignment (`for_assignment?`), its own or its root topic's.
    pub graded: bool,
    pub root_account_id: i64,
    pub author: i64,
    pub message: &'a str,
}

/// `New Discussion Entry` (to the topic's subscribers but the author) and
/// `Announcement Reply` (to an announcement's author) for a new active entry,
/// planned before the entry's writes; [`EntryBroadcast::send`] writes them once the
/// entry is saved.
pub struct EntryBroadcast {
    items: Vec<(Notification, Plan)>,
    topic_id: i64,
    title: String,
    context_type: String,
    context_id: i64,
    context_name: String,
    context_short_name: String,
    author: i64,
    author_name: String,
    author_email: Option<String>,
    avatar_enabled: bool,
    author_avatar_url: Option<String>,
    anonymous: bool,
    root_account_id: i64,
    message: String,
}

const ENTRY_NOTIFICATIONS: [&str; 2] = ["New Discussion Entry", "Announcement Reply"];

pub async fn plan_entry(
    pool: &canvas_db::PgPool,
    f: &EntryFacts<'_>,
) -> Result<Option<EntryBroadcast>, crate::api::Fallback> {
    plan_entry_mentioning(pool, f, &[]).await
}

/// [`plan_entry`] for an entry that mentions `mentioned` (`mentioned_users`).
pub async fn plan_entry_mentioning(
    pool: &canvas_db::PgPool,
    f: &EntryFacts<'_>,
    mentioned: &[i64],
) -> Result<Option<EntryBroadcast>, crate::api::Fallback> {
    if !canvas_db::calendar_rows::has_any_notification(pool, &ENTRY_NOTIFICATIONS).await? {
        return Ok(None);
    }
    // `discussion_topic.subscribers - [user] - mentioned_users`
    let mut subscribers = ns::topic_subscriber_ids(pool, f.topic_id, f.context_type, f.context_id).await?;
    subscribers.retain(|u| *u != f.author && !mentioned.contains(u));
    if f.graded && !subscribers.is_empty() {
        let course_id = if f.context_type == "Course" {
            Some(f.context_id)
        } else if f.context_type == "Group" {
            ns::group_facts(pool, f.context_id).await?.and_then(|g| g.course_id)
        } else {
            None
        };
        let (assignment_id, _) = ns::topic_assignment_and_anon(pool, f.topic_id).await?;
        if let (Some(cid), Some(aid)) = (course_id, assignment_id) {
            subscribers = ns::graded_topic_allowed_subscribers(pool, cid, aid, &subscribers).await?;
        }
    }
    let mut items = Vec::new();
    let course = (f.context_type == "Course").then_some(f.context_id);
    if let Some(p) = plan_context(pool, ENTRY_NOTIFICATIONS[0], &subscribers, f.root_account_id, course.as_slice()).await? {
        items.push(p);
    }
    if let Some(owner) = f.topic_user_id.filter(|_| f.is_announcement) {
        if let Some(p) = plan_context(pool, ENTRY_NOTIFICATIONS[1], &[owner], f.root_account_id, course.as_slice()).await? {
            items.push(p);
        }
    }
    let author_name = ns::user_short_name(pool, f.author).await?;
    let mut avatar_enabled = false;
    let mut author_avatar_url = None;
    let mut author_email = None;
    if items.iter().any(|(_, p)| renders(p)) {
        let (services, settings) = ns::account_services_and_settings(pool, f.root_account_id).await?;
        avatar_enabled = canvas_serializers::submissions_ext::avatars_service_enabled(services.as_deref());
        if avatar_enabled {
            author_avatar_url = if f.anonymous {
                Some("https://canvas.instructure.com/images/messages/avatar-50.png".to_string())
            } else {
                ns::user_avatar_url(pool, f.author).await?
            };
        }
        if !f.anonymous && canvas_policy::facts::Settings::parse(settings.as_deref()).truthy("author_email_in_notifications") {
            author_email = ns::user_primary_email(pool, f.author).await?;
        }
        validate_simple_html(f.message, false)?;
    }
    let (context_name, context_short_name) = if f.context_type == "Group" {
        let name = ns::names(pool, "groups", &[f.context_id]).await?.pop().unwrap_or_default();
        (name.clone(), name)
    } else {
        ns::course_names(pool, f.context_id).await?
    };
    Ok(Some(EntryBroadcast {
        items,
        context_short_name,
        topic_id: f.topic_id,
        title: f.title.to_string(),
        context_type: f.context_type.to_string(),
        context_id: f.context_id,
        context_name,
        author: f.author,
        author_name,
        author_email,
        avatar_enabled,
        author_avatar_url,
        anonymous: f.anonymous,
        root_account_id: f.root_account_id,
        message: f.message.to_string(),
    }))
}

/// A plan whose messages render the entry's templates (email or dashboard).
fn renders(p: &Plan) -> bool {
    !p.deliveries.is_empty() || !p.dashboard.is_empty()
}

impl EntryBroadcast {
    pub async fn send(
        mut self,
        pool: &canvas_db::PgPool,
        base: &str,
        entry_id: i64,
        now: chrono::NaiveDateTime,
    ) -> Result<(), crate::api::Fallback> {
        if self.anonymous && self.items.iter().any(|(_, p)| renders(p)) {
            let course_id = (self.context_type == "Course").then_some(self.context_id);
            self.author_name = ns::anonymous_entry_author_name(pool, self.topic_id, course_id, self.author).await?;
        }
        let seg = if self.context_type == "Group" { "groups" } else { "courses" };
        let link = format!(
            "{base}/{seg}/{}/discussion_topics/{}?entry_id={entry_id}#entry-{entry_id}",
            self.context_id, self.topic_id
        );
        let shard_id = canvas_db::default_shard_id(pool).await?;
        let stream = ns::StreamCtx {
            context_type: &self.context_type,
            context_id: self.context_id,
            short_name: &self.context_short_name,
        };
        let ctx = ns::WriteCtx { delayed: ("DiscussionEntry", entry_id), asset_has_context: true };
        for (n, p) in &self.items {
            let entry = n.name == ENTRY_NOTIFICATIONS[0];
            let r = if !renders(p) {
                None
            } else if entry {
                Some(new_discussion_entry(base, &link, &self))
            } else {
                Some(announcement_reply(base, &link, &self))
            };
            let email: Vec<Rendered> = p.deliveries.iter().filter_map(|_| r.clone()).collect();
            let dashboard: Vec<Rendered> = p.dashboard.iter().filter_map(|_| r.clone()).collect();
            // `*.summary.erb`
            let subject = if entry {
                format!("New Comment for {}: {}", self.title, self.context_name)
            } else {
                format!("New Comment on Announcement: {}: {}", self.title, self.context_name)
            };
            let body = format!(
                "\n{}\n",
                truncate_text(&canvas_a11y::html_text::message_text(&self.message, base).unwrap_or_default(), 200)
            );
            let mut summaries = Vec::with_capacity(p.summaries.len());
            for s in &p.summaries {
                summaries.push(ns::SummaryText {
                    subject: subject.clone(),
                    url: Some(link.clone()),
                    body: body.clone(),
                    send_at: summary_send_at(s, shard_id, now)?,
                });
            }
            ns::write_full_ctx(
                pool,
                n,
                p,
                "DiscussionEntry",
                entry_id,
                Some(self.root_account_id),
                &email,
                &summaries,
                &dashboard,
                &stream,
                &ctx,
                now,
            )
            .await?;
        }
        Ok(())
    }
}

/// `Discussion Mention`: each new `Mention` of an entry broadcasts to its
/// user (but the entry's author), planned before the entry's writes. The
/// mentions' commit callbacks run before the entry's own broadcast.
pub struct MentionBroadcast {
    n: Notification,
    /// `(mentioned user, plan)` in mention creation order.
    plans: Vec<(i64, Plan)>,
    /// Mentioned users the new entry `grants_right?(:read)` (`Mention#message`).
    readable: std::collections::HashSet<i64>,
    topic_id: i64,
    title: String,
    context_type: String,
    context_id: i64,
    context_name: String,
    context_short_name: String,
    /// `discussion_entry.user.short_name` (the subject and intro).
    author_short_name: String,
    /// `discussion_entry.author_name` (`from_name`).
    author_name: String,
    anonymous: bool,
    author: i64,
    avatar_enabled: bool,
    email_in_notifications: bool,
    /// `Message#author` of a `Mention` is its own user: per recipient,
    /// `(short_name, avatar_url, email)`.
    recipients: std::collections::HashMap<i64, (String, Option<String>, Option<String>)>,
    root_account_id: i64,
    message: String,
}

/// What [`plan_mentions`] needs beyond the entry's [`EntryFacts`].
pub struct MentionFacts<'a> {
    pub entry: &'a EntryFacts<'a>,
    /// The users `parse_and_create_mentions` creates mentions for, in order.
    pub mentioned: &'a [i64],
    /// Those the new entry `grants_right?(user, :read)`.
    pub readable: &'a std::collections::HashSet<i64>,
}

pub async fn plan_mentions(
    pool: &canvas_db::PgPool,
    m: &MentionFacts<'_>,
) -> Result<Option<MentionBroadcast>, crate::api::Fallback> {
    let f = m.entry;
    let Some(n) = ns::notification_by_name(pool, "Discussion Mention").await? else {
        return Ok(None);
    };
    if suppressed(pool, f.root_account_id, n.category.as_deref().unwrap_or("")).await? {
        return Ok(None);
    }
    let mut plans = Vec::new();
    for &uid in m.mentioned.iter().filter(|u| **u != f.author) {
        let course = (f.context_type == "Course").then_some(f.context_id);
        let plan = ns::plan_for(pool, &n, &[uid], course.as_slice(), Some(f.root_account_id), None, None).await?;
        plans.push((uid, plan));
    }
    let sends = plans.iter().any(|(_, p)| !p.deliveries.is_empty() || !p.summaries.is_empty() || !p.dashboard.is_empty());
    let mut avatar_enabled = false;
    let mut email_in_notifications = false;
    let mut recipients = std::collections::HashMap::new();
    if sends {
        let (services, settings) = ns::account_services_and_settings(pool, f.root_account_id).await?;
        avatar_enabled = canvas_serializers::submissions_ext::avatars_service_enabled(services.as_deref());
        email_in_notifications = canvas_policy::facts::Settings::parse(settings.as_deref()).truthy("author_email_in_notifications");
        for (uid, _) in &plans {
            let name = ns::user_short_name(pool, *uid).await?;
            let avatar = if avatar_enabled { ns::user_avatar_url(pool, *uid).await? } else { None };
            let email = if email_in_notifications { ns::user_primary_email(pool, *uid).await? } else { None };
            recipients.insert(*uid, (name, avatar, email));
        }
        validate_simple_html(f.message, false)?;
    }
    let (context_name, context_short_name) = if f.context_type == "Group" {
        let name = ns::names(pool, "groups", &[f.context_id]).await?.pop().unwrap_or_default();
        (name.clone(), name)
    } else {
        ns::course_names(pool, f.context_id).await?
    };
    Ok(Some(MentionBroadcast {
        n,
        plans,
        readable: m.readable.clone(),
        topic_id: f.topic_id,
        title: f.title.to_string(),
        context_type: f.context_type.to_string(),
        context_id: f.context_id,
        context_name,
        context_short_name,
        author_short_name: ns::user_short_name(pool, f.author).await?,
        author_name: String::new(),
        anonymous: f.anonymous,
        author: f.author,
        avatar_enabled,
        email_in_notifications,
        recipients,
        root_account_id: f.root_account_id,
        message: f.message.to_string(),
    }))
}

impl MentionBroadcast {
    /// `mentions`: the saved `(mention id, user id)` rows of the entry.
    pub async fn send(
        mut self,
        pool: &canvas_db::PgPool,
        base: &str,
        entry_id: i64,
        mentions: &[(i64, i64)],
        now: chrono::NaiveDateTime,
    ) -> Result<(), crate::api::Fallback> {
        let sends = self.plans.iter().any(|(_, p)| !p.deliveries.is_empty() || !p.summaries.is_empty() || !p.dashboard.is_empty());
        if sends {
            self.author_name = if self.anonymous {
                let course_id = (self.context_type == "Course").then_some(self.context_id);
                ns::anonymous_entry_author_name(pool, self.topic_id, course_id, self.author).await?
            } else {
                self.author_short_name.clone()
            };
        }
        let seg = if self.context_type == "Group" { "groups" } else { "courses" };
        let link = format!(
            "{base}/{seg}/{}/discussion_topics/{}?entry_id={entry_id}#entry-{entry_id}",
            self.context_id, self.topic_id
        );
        let shard_id = canvas_db::default_shard_id(pool).await?;
        let stream = ns::StreamCtx {
            context_type: &self.context_type,
            context_id: self.context_id,
            short_name: &self.context_short_name,
        };
        for (uid, p) in &self.plans {
            if p.channel_roots.is_empty() && p.policies.is_empty() && p.deliveries.is_empty() && p.summaries.is_empty() && p.dashboard.is_empty() {
                continue;
            }
            let Some(&(mention_id, _)) = mentions.iter().find(|(_, u)| u == uid) else {
                continue;
            };
            let message = if self.readable.contains(uid) {
                self.message.clone()
            } else {
                "Message not included, login to view the message.".to_string()
            };
            let r = discussion_mention(base, &link, &self, *uid, &message);
            let email: Vec<Rendered> = p.deliveries.iter().map(|_| r.clone()).collect();
            let mut summaries = Vec::with_capacity(p.summaries.len());
            for s in &p.summaries {
                summaries.push(ns::SummaryText {
                    subject: format!("You have been mentioned in {}: {}", self.title, self.context_name),
                    url: r.url.clone(),
                    body: format!(
                        "\n{}\n",
                        truncate_text(&canvas_a11y::html_text::message_text(&message, base).unwrap_or_default(), 200)
                    ),
                    send_at: summary_send_at(s, shard_id, now)?,
                });
            }
            let dashboard: Vec<Rendered> = p.dashboard.iter().map(|_| r.clone()).collect();
            let ctx = ns::WriteCtx { delayed: ("Mention", mention_id), asset_has_context: true };
            ns::write_full_ctx(
                pool,
                &self.n,
                p,
                "Mention",
                mention_id,
                Some(self.root_account_id),
                &email,
                &summaries,
                &dashboard,
                &stream,
                &ctx,
                now,
            )
            .await?;
        }
        Ok(())
    }
}

/// `discussion_mention.email.erb` and `.email.html.erb`, with reply-by-email
/// on. `Message#author` of a `Mention` is the mentioned user, so the author
/// block shows the recipient.
fn discussion_mention(base: &str, link: &str, m: &MentionBroadcast, recipient: i64, message: &str) -> Rendered {
    let intro = format!("{} mentioned you in {}, {}", m.author_short_name, m.title, m.context_name);
    let text = canvas_a11y::html_text::message_text(message, base).unwrap_or_default();
    let simple = canvas_a11y::sanitize::html_to_simple_html(message, false, base).unwrap_or_default();
    let body = format!(
        "\n{intro}:\n\n{text}\n\n  Comment by replying to this message, or join the conversation using this link: {link}. When allowed, if you need to include an attachment, please log in to Canvas and reply to the discussion.\n"
    );
    let (name, avatar, email) = m.recipients.get(&recipient).cloned().unwrap_or_default();
    let author = author_block(base, m.avatar_enabled, &name, avatar.as_deref(), email.as_deref());
    let inner = format!(
        "\n{author}\n{intro}:\n\n<p>\n{simple}\n</p>\n\n  <p>\n    Comment by replying to this message, or join the conversation using the link below. When allowed, if you need to include an attachment, please log in to Canvas and reply to the discussion.\n  </p>\n\n",
        intro = html_escape(&intro),
    );
    let footer = format!("<a href=\"{}\">\n    Click here to join the conversation\n  </a>", html_escape(link));
    let from = truncate_text(&m.author_name, 50);
    Rendered {
        subject: intro,
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link.to_string()),
        reply_to_name: Some(format!("{from} via Canvas Notifications")),
        from_name: Some(from),
    }
}

/// The author block both entry templates show, with or without avatars and email.
fn entry_author_block(base: &str, e: &EntryBroadcast) -> String {
    author_block(base, e.avatar_enabled, &e.author_name, e.author_avatar_url.as_deref(), e.author_email.as_deref())
}

/// The `avatar_enabled?` author table, or the plain name and email.
fn author_block(base: &str, avatar_enabled: bool, author_name: &str, avatar_url: Option<&str>, email: Option<&str>) -> String {
    let name = html_escape(author_name);
    let email = email.unwrap_or("");
    let email_esc = html_escape(email);
    if avatar_enabled {
        let avatar_src = match avatar_url {
            Some(u) if u.starts_with("http://") || u.starts_with("https://") => u.to_string(),
            Some(u) if u.starts_with('/') => format!("{base}{u}"),
            Some(u) => format!("{base}/{u}"),
            // `User.avatar_fallback_url`
            None => format!("{base}/images/messages/avatar-50.png"),
        };
        format!(
            "  <table border=\"0\" style=\"border-collapse: collapse\">\n    <tr height=\"30px\">\n      <td></td>\n    </tr>\n    <tr >\n      <td align=\"left\" width=\"50\" style=\"width: 50px\"><img style=\"border-radius: 50px; height: 50px; width: 50px;\" height=\"50\" width=\"50\" src=\"{}\" alt=\"{name}\"> </td>\n      <td width=\"10\"></td>\n      <td>\n        <table border=\"0\" style=\"font-size: 14px; color: #444444; background-color: #ffffff; font-family: 'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif';\" valign=\"top\" align=\"left\">\n          <tr>\n            <td valign=\"bottom\" align=\"left\">\n              <b>{name}</b>\n            </td>\n          </tr>\n          <tr>\n            <td valign=\"top\" align=\"left\">\n              <a href=\"mailto:{email_esc}\">\n                {email_esc}\n              </a>\n            </td>\n          </tr>\n        </table>\n      </td>\n    </tr>\n  </table>\n",
            html_escape(&avatar_src),
        )
    } else {
        format!(
            "  <p height=\"30px\"></p>\n  <p>\n    <b>{name}</b>\n    <br/>\n    <a href=\"mailto:{email_esc}\">\n      {email_esc}\n    </a>\n  </p>\n",
        )
    }
}

/// `new_discussion_entry.email.erb` and `.email.html.erb`, with reply-by-email on
/// (`reply_to_disabled` unset in `outgoing_mail.yml`).
fn new_discussion_entry(base: &str, link: &str, e: &EntryBroadcast) -> Rendered {
    let intro = format!("{} replied to {}, {}", e.author_name, e.title, e.context_name);
    let text = canvas_a11y::html_text::message_text(&e.message, base).unwrap_or_default();
    let simple = canvas_a11y::sanitize::html_to_simple_html(&e.message, false, base).unwrap_or_default();
    let body = format!(
        "\n{intro}:\n\n{text}\n\n  Comment by replying to this message, or join the conversation using this link: {link}. When allowed, if you need to include an attachment, please log in to Canvas and reply to the discussion.\n\n"
    );
    let inner = format!(
        "{author}\n<p>{intro}:</p>\n\n<p>\n{msg}\n</p>\n  <p>Join the conversation using the link below, or comment by replying to this message.  When allowed, if you need to include an attachment, please log in to Canvas and reply to the discussion.</p>\n\n",
        author = entry_author_block(base, e),
        intro = html_escape(&intro),
        msg = simple,
    );
    let footer = format!("<a href=\"{}\">\n    Click here to join the conversation\n  </a>", html_escape(link));
    let from = if e.anonymous {
        e.author_name.clone()
    } else {
        truncate_text(&e.author_name, 50)
    };
    let reply_to_name = truncate_text(&e.author_name, 50);
    Rendered {
        subject: intro,
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link.to_string()),
        from_name: Some(from),
        reply_to_name: Some(format!("{reply_to_name} via Canvas Notifications")),
    }
}

/// `announcement_reply.email.erb` and `.email.html.erb`, as [`new_discussion_entry`].
fn announcement_reply(base: &str, link: &str, e: &EntryBroadcast) -> Rendered {
    let intro = format!(
        "{} posted a new comment on the announcement: {} for {}",
        e.author_name, e.title, e.context_name
    );
    let text = canvas_a11y::html_text::message_text(&e.message, base).unwrap_or_default();
    let simple = canvas_a11y::sanitize::html_to_simple_html(&e.message, false, base).unwrap_or_default();
    let body = format!(
        "\n{intro}:\n\n{text}\n\n  Comment by replying to this message, or join the conversation using this link: {link}.When allowed, if you need to include an attachment, please log in to Canvas and reply to the announcement.\n"
    );
    let inner = format!(
        "\n<p>{intro}:</p>\n\n<p>\n  {msg}\n</p>\n\n{author}\n<p>Join the conversation using the link below, or comment by replying to this message.  When allowed, if you need to include an attachment, please log in to Canvas and reply to the announcement.</p>\n",
        intro = html_escape(&intro),
        msg = simple,
        author = entry_author_block(base, e),
    );
    let footer = format!("<a href=\"{}\">\n    Click here to view the announcement\n  </a>", html_escape(link));
    Rendered {
        subject: format!("New Comment on Announcement {}: {}", e.title, e.context_name),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link.to_string()),
        from_name: Some(e.context_name.clone()),
        reply_to_name: None,
    }
}

/// `New Discussion Topic` for a new active, ungraded, course-wide topic in an
/// available course, planned before the topic's writes.
pub struct TopicBroadcast {
    users: Vec<i64>,
    course: Option<i64>,
    item: (Notification, Plan),
    /// `polymorphic_url([asset.context, asset])`'s context segment: `courses/1`
    context_path: String,
    /// `asset.context.name`
    context_name: String,
    root_account_id: i64,
}

/// Who a course topic's `active_participants` are (`DiscussionTopic`).
#[derive(Clone, Copy, Default)]
pub struct TopicScope<'a> {
    /// a section-specific topic's sections (`users_with_section_visibility`)
    pub sections: Option<&'a [i64]>,
    /// `visible_to_admins_only?` (past `lock_at`, or a course that isn't
    /// available): the course's participating admins only
    pub admins_only: bool,
}

/// `users_with_permissions(active_participants_with_visibility)` for a course
/// topic without an assignment or overrides: the participants by date in the
/// topic's sections and the author (or, when only admins see it, the
/// participating admins), who can read the forum.
pub async fn plan_new_topic(
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    author: Option<i64>,
    message: Option<&str>,
    scope: TopicScope<'_>,
) -> Result<Option<TopicBroadcast>, crate::api::Fallback> {
    plan_visible_topic(pool, course_id, root_account_id, author, message, scope, None).await
}

/// Filter differentiated topics before creating default notification policies.
pub async fn plan_visible_topic(
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    author: Option<i64>,
    message: Option<&str>,
    scope: TopicScope<'_>,
    visible: Option<&[i64]>,
) -> Result<Option<TopicBroadcast>, crate::api::Fallback> {
    let section_filter = |users: Vec<i64>| async move {
        match scope.sections {
            Some(sids) => canvas_db::graphql_wave10::filter_users_with_section_visibility(pool, course_id, sids, &users).await,
            None => Ok(users),
        }
    };
    let mut users = if scope.admins_only {
        ns::course_participating_admin_ids(pool, course_id).await?
    } else {
        let mut users = section_filter(ns::course_participants_by_date(pool, course_id).await?).await?;
        if let Some(a) = author.filter(|a| !users.contains(a)) {
            users.push(a);
        }
        users
    };
    if let Some(ids) = visible {
        users.retain(|u| ids.contains(u));
    }
    plan_new_topic_for_participants(pool, course_id, root_account_id, message, scope.sections, users).await
}

/// The topic may already have a restricted audience (graded discussions
/// and overrides). Rails applies the same forum and section checks last.
pub async fn plan_new_topic_for_participants(
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    message: Option<&str>,
    sections: Option<&[i64]>,
    users: Vec<i64>,
) -> Result<Option<TopicBroadcast>, crate::api::Fallback> {
    use canvas_policy::Policy;
    use canvas_policy::ids::{CourseId, UserId};
    let facts = load_topic_policy_facts(pool, None, course_id, &users).await?;
    let users: Vec<i64> = {
        let pol = Policy::new(&facts, &NoFlags, chrono::Utc::now().naive_utc());
        let course = facts.courses.get(&CourseId(course_id));
        users
            .into_iter()
            .filter(|&uid| course.is_some_and(|c| pol.grants(c, Some(UserId(uid)), "read_forum")))
            .collect()
    };
    let users = match sections {
        Some(sids) => canvas_db::graphql_wave10::filter_users_with_section_visibility(pool, course_id, sids, &users).await?,
        None => users,
    };
    let Some(item) = plan_context(pool, "New Discussion Topic", &users, root_account_id, &[course_id]).await? else {
        return Ok(None);
    };
    if !item.1.deliveries.is_empty() || !item.1.summaries.is_empty() {
        validate_simple_html(message.unwrap_or(""), false)?;
    }
    let context_name = ns::names(pool, "courses", &[course_id]).await?.pop().unwrap_or_default();
    Ok(Some(TopicBroadcast { users, course: Some(course_id), item, context_path: format!("courses/{course_id}"), context_name, root_account_id }))
}

/// Groups outside a course use the group's availability, members and
/// permissions directly. No instructors are added to this audience.
pub async fn plan_account_group_notice(
    pool: &canvas_db::PgPool,
    group_id: i64,
    author: i64,
    message: Option<&str>,
    announcement: bool,
    locked: bool,
) -> Result<(Option<AnnouncementBroadcast>, Option<TopicBroadcast>), crate::api::Fallback> {
    use canvas_policy::Policy;
    use canvas_policy::enrollment_facts::{GroupScope, load_groups};
    use canvas_policy::ids::UserId;

    let Some(group) = ns::group_facts(pool, group_id).await?.filter(|g| g.available) else {
        return Ok((None, None));
    };
    let mut users = ns::group_participants_with_observers(pool, group_id, None).await?;
    if !users.contains(&author) {
        users.push(author);
    }
    let facts = load_groups(pool, &GroupScope {
        groups: vec![group_id],
        users: users.iter().copied().map(UserId).collect(),
        ..GroupScope::default()
    }).await?;
    let can_reply_users = {
        let policy = Policy::new(&facts, &NoFlags, chrono::Utc::now().naive_utc());
        let grants = |uid, right| facts.group_facts.groups.get(&group_id)
            .is_some_and(|g| policy.grants(g, Some(UserId(uid)), right));
        users.retain(|&uid| if announcement {
            uid != author && grants(uid, "read_announcements")
        } else {
            grants(uid, "read_forum")
        });
        users.iter().copied().filter(|&uid| {
            grants(uid, "post_to_forum") && (!locked || grants(uid, "moderate_forum"))
        }).collect()
    };
    let context_path = format!("groups/{group_id}");
    let root_account_id = group.root_account_id;
    if announcement {
        let mut items = Vec::new();
        for (name, recipients) in [("New Announcement", users.as_slice()), ("Announcement Created By You", &[author][..])] {
            if let Some(item) = plan_context(pool, name, recipients, root_account_id, &[]).await? {
                items.push(item);
            }
        }
        if items.iter().any(|(_, p)| !p.deliveries.is_empty() || !p.summaries.is_empty()) {
            validate_simple_html(message.unwrap_or(""), true)?;
        }
        Ok((Some(AnnouncementBroadcast { items, context: ("groups", group_id), course_name: group.name, root_account_id, can_reply_users }), None))
    } else if let Some(item) = plan_context(pool, "New Discussion Topic", &users, root_account_id, &[]).await? {
        if !item.1.deliveries.is_empty() || !item.1.summaries.is_empty() {
            validate_simple_html(message.unwrap_or(""), false)?;
        }
        Ok((None, Some(TopicBroadcast { users, course: None, item, context_path, context_name: group.name, root_account_id })))
    } else {
        Ok((None, None))
    }
}

/// [`plan_new_topic`] for a topic in a course's group: the group's members
/// and the author, plus the course's instructors by date
/// (`active_participants_include_tas_and_teachers`), who can read the
/// course's forum.
pub async fn plan_new_group_topic(
    pool: &canvas_db::PgPool,
    group_id: i64,
    course_id: i64,
    root_account_id: i64,
    author: Option<i64>,
    message: Option<&str>,
) -> Result<Option<TopicBroadcast>, crate::api::Fallback> {
    use canvas_policy::Policy;
    use canvas_policy::ids::{CourseId, UserId};
    let mut users = ns::group_participants_with_observers(pool, group_id, None).await?;
    if let Some(a) = author.filter(|a| !users.contains(a)) {
        users.push(a);
    }
    for u in canvas_db::notify_enrollment_rows::course_instructors_by_date(pool, course_id).await? {
        if !users.contains(&u) {
            users.push(u);
        }
    }
    let facts = load_topic_policy_facts(pool, None, course_id, &users).await?;
    let users: Vec<i64> = {
        let pol = Policy::new(&facts, &NoFlags, chrono::Utc::now().naive_utc());
        let course = facts.courses.get(&CourseId(course_id));
        users
            .into_iter()
            .filter(|&uid| course.is_some_and(|c| pol.grants(c, Some(UserId(uid)), "read_forum")))
            .collect()
    };
    let Some(item) = plan_context(pool, "New Discussion Topic", &users, root_account_id, &[course_id]).await? else {
        return Ok(None);
    };
    if !item.1.deliveries.is_empty() || !item.1.summaries.is_empty() {
        validate_simple_html(message.unwrap_or(""), false)?;
    }
    let context_name = ns::names(pool, "groups", &[group_id]).await?.pop().unwrap_or_default();
    Ok(Some(TopicBroadcast { users, course: Some(course_id), item, context_path: format!("groups/{group_id}"), context_name, root_account_id }))
}

impl TopicBroadcast {
    /// A child broadcast can create a default policy for the same channel
    /// the parent planned. Resolve the parent's policies again after it.
    pub async fn refresh_policies(&mut self, pool: &canvas_db::PgPool) -> Result<(), crate::api::Fallback> {
        if !self.item.1.policies.is_empty() {
            if let Some(item) = plan_context(pool, "New Discussion Topic", &self.users, self.root_account_id, self.course.as_slice()).await? {
                self.item = item;
            }
        }
        Ok(())
    }

    pub async fn send(
        mut self,
        pool: &canvas_db::PgPool,
        base: &str,
        topic_id: i64,
        title: &str,
        message: Option<&str>,
        now: chrono::NaiveDateTime,
    ) -> Result<(), Fallback> {
        // `DelayedNotification#process` reads the users and their policies when
        // the broadcast runs, after the save's own writes (the stream item's
        // `touch_all` moves the users the plan walks in heap order)
        if let Some(item) = plan_context(pool, "New Discussion Topic", &self.users, self.root_account_id, self.course.as_slice()).await? {
            self.item = item;
        }
        let (n, p) = &self.item;
        let rendered = if p.deliveries.is_empty() {
            Vec::new()
        } else {
            let r = new_discussion_topic(base, &self.context_path, &self.context_name, topic_id, title, message.unwrap_or(""));
            vec![r; p.deliveries.len()]
        };
        write_notice(pool, n, p, ("DiscussionTopic", topic_id), Some(self.root_account_id), &rendered, now, |_| {
            let text = canvas_a11y::html_text::message_text(message.unwrap_or_default(), base).unwrap_or_default();
            let link = format!("{base}/{}/discussion_topics/{topic_id}", self.context_path);
            (format!("New Discussion - {title}: {}", self.context_name), Some(link), format!("\n  {}\n", truncate_text(&text, 200)))
        }).await?;
        Ok(())
    }
}

/// `new_discussion_topic.email.erb` and `.email.html.erb` for an available topic
/// without an attachment.
fn new_discussion_topic(base: &str, context_path: &str, course_name: &str, topic_id: i64, title: &str, message: &str) -> Rendered {
    let link = format!("{base}/{context_path}/discussion_topics/{topic_id}");
    let text = canvas_a11y::html_text::message_text(message, base).unwrap_or_default();
    let simple = canvas_a11y::sanitize::html_to_simple_html(message, false, base).unwrap_or_default();
    let body = format!(
        "\nA new discussion has been started that may be interesting to you:\n\n{title}\n\n  {text}\n\n\nJoin the conversation here:\n{link}\n"
    );
    let inner = format!(
        "\n<p>A new discussion has been started that may be interesting to you:</p>\n\n<p><strong>{t}</strong></p>\n\n  {simple}\n\n",
        t = html_escape(title)
    );
    let footer = format!("<a href=\"{}\">\n    Click here to join the conversation\n  </a>", html_escape(&link));
    Rendered {
        subject: format!("New Discussion - {title}: {course_name}"),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(course_name.to_string()),
        reply_to_name: None,
    }
}

/// `DelayedMessage#set_send_at` for one summary: daily at 6pm in the user's zone
/// (Denver without one), weekly in the user's bucket of the 24 hours from
/// Saturday midnight Eastern (`User#weekly_notification_time`).
pub fn summary_send_at(
    s: &ns::Summary,
    shard_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<chrono::NaiveDateTime, crate::api::Fallback> {
    use crate::routes::calendar::tz::CalTz;
    use chrono::{Datelike, Duration, NaiveTime};
    let six_pm = NaiveTime::from_hms_opt(18, 0, 0).unwrap_or_default();
    let midnight = NaiveTime::from_hms_opt(0, 0, 0).unwrap_or_default();
    if s.frequency == "weekly" {
        let tz = CalTz::resolve(Some("America/New_York"))?;
        let local = tz.utc_to_local(now).date();
        let saturday = local + Duration::days(7 - local.weekday().num_days_from_monday() as i64) - Duration::days(2);
        // `weekly_notification_bucket`
        let account_bucket = (shard_id + s.pseudonym_account_id.unwrap_or(0)).rem_euclid(4);
        let minutes = Duration::minutes(account_bucket * 360 + s.user_id.rem_euclid(360));
        let mut target = tz.local_to_utc(saturday.and_time(midnight));
        if target + minutes < now {
            target = tz.local_to_utc((saturday + Duration::days(7)).and_time(midnight));
        }
        return Ok(target + minutes);
    }
    let tz = CalTz::resolve(Some(s.time_zone.as_deref().unwrap_or("America/Denver")))?;
    let local = tz.utc_to_local(now).date();
    let target = tz.local_to_utc(local.and_time(six_pm));
    Ok(if target < now { tz.local_to_utc((local + Duration::days(1)).and_time(six_pm)) } else { target })
}

/// The assignment an assignment notification is about, as its templates read it.
pub struct AssignmentMsg<T = chrono::NaiveDateTime> {
    pub course_id: i64,
    pub assignment_id: i64,
    pub title: String,
    pub due_at: Option<T>,
}

/// Which assignment notification a [`AssignmentBroadcast`] sends.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AssignmentNote {
    Created,
    /// The broadcast asset is the reply-to-topic checkpoint. Its email
    /// links to the parent and displays both checkpoint dates.
    CheckpointsCreated {
        parent_id: i64,
        topic_due: Option<crate::time_parse::WideTime>,
        entry_due: Option<crate::time_parse::WideTime>,
        replies: i32,
    },
    Changed,
    DueDateChanged,
    /// `AssignmentOverride`'s `assignment_due_date_override_changed` to admins
    OverrideDueDateChanged,
}

impl AssignmentNote {
    fn name(self) -> &'static str {
        match self {
            Self::Created => "Assignment Created",
            Self::CheckpointsCreated { .. } => "Checkpoints Created",
            Self::Changed => "Assignment Changed",
            Self::DueDateChanged => "Assignment Due Date Changed",
            Self::OverrideDueDateChanged => "Assignment Due Date Override Changed",
        }
    }
}

/// An assignment broadcast to the course's participants (`AssignmentParticipants`),
/// planned before the assignment's writes: immediate mail, daily or weekly
/// summaries and dashboard items, rendered in each recipient's time zone and
/// inferred locale (`LocaleSelection#infer_locale`).
pub struct AssignmentBroadcast {
    note: AssignmentNote,
    n: Notification,
    plan: Plan,
    course_name: String,
    course_code: String,
    course_locale: Option<String>,
    acct_locale: Option<String>,
    root_account_id: i64,
    /// `filter_asset_by_recipient`'s `overridden_for(user)` due dates
    due_by_user: std::collections::HashMap<i64, Option<crate::time_parse::WideTime>>,
    multiple_dates: std::collections::HashSet<i64>,
    /// the `AssignmentOverride` asset (id, title) of an override broadcast
    override_asset: Option<(i64, String)>,
    /// the `AssignmentOverride` that broadcast, when the asset is its assignment
    origin_override: Option<i64>,
}

/// Plans `note` for an assignment with no overrides in an available course.
/// `None` when Rails sends nothing (no such notification, or suppressed).
pub async fn plan_assignment(
    pool: &canvas_db::PgPool,
    note: AssignmentNote,
    course_id: i64,
    root_account_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<Option<AssignmentBroadcast>, crate::api::Fallback> {
    plan_assignment_excluding(pool, note, course_id, root_account_id, &[], now).await
}

/// [`plan_assignment`] with `excluded_user_ids`: `Assignment Due Date Changed`
/// leaves out `participants_with_overridden_due_at`, whose overrides notify them.
pub async fn plan_assignment_excluding(
    pool: &canvas_db::PgPool,
    note: AssignmentNote,
    course_id: i64,
    root_account_id: i64,
    excluded: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<Option<AssignmentBroadcast>, crate::api::Fallback> {
    let Some(n) = ns::notification_by_name(pool, note.name()).await? else {
        return Ok(None);
    };
    if suppressed(pool, root_account_id, n.category.as_deref().unwrap_or("")).await? {
        return Ok(None);
    }
    // `context_sendable?`: available (the caller checks) and not concluded
    if ns::course_concluded(pool, course_id, now).await? {
        return Ok(None);
    }
    // `participants(include_observers: true, by_date: true)`: `context.participants`
    // without differentiated assignments
    let users = ns::course_participants_with_observers_by_date_excluding(pool, course_id, excluded).await?;
    plan_assignment_to(pool, note, n, course_id, root_account_id, &users).await.map(Some)
}

/// Plans `note` to `users` (an `AssignmentOverride` broadcast's recipients);
/// `None` when Rails sends nothing.
pub async fn plan_assignment_override(
    pool: &canvas_db::PgPool,
    note: AssignmentNote,
    course_id: i64,
    root_account_id: i64,
    users: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<Option<AssignmentBroadcast>, crate::api::Fallback> {
    let Some(n) = ns::notification_by_name(pool, note.name()).await? else {
        return Ok(None);
    };
    if suppressed(pool, root_account_id, n.category.as_deref().unwrap_or("")).await? {
        return Ok(None);
    }
    if ns::course_concluded(pool, course_id, now).await? {
        return Ok(None);
    }
    plan_assignment_to(pool, note, n, course_id, root_account_id, users).await.map(Some)
}

async fn plan_assignment_to(
    pool: &canvas_db::PgPool,
    note: AssignmentNote,
    n: Notification,
    course_id: i64,
    root_account_id: i64,
    users: &[i64],
) -> Result<AssignmentBroadcast, crate::api::Fallback> {
    let plan = ns::plan_for(pool, &n, users, &[course_id], Some(root_account_id), None, None).await?;
    let (course_locale, acct_locale) = ns::course_default_locale(pool, course_id).await?;
    let (course_name, course_code) = ns::course_names(pool, course_id).await?;
    Ok(AssignmentBroadcast {
        note,
        n,
        plan,
        course_name,
        course_code,
        course_locale,
        acct_locale,
        root_account_id,
        due_by_user: std::collections::HashMap::new(),
        multiple_dates: Default::default(),
        override_asset: None,
        origin_override: None,
    })
}

/// `LocaleSelection#infer_locale(user:, context: course, ignore_browser_locale: true)`.
pub fn infer_course_locale<'a>(
    course_locale: Option<&'a str>,
    user_locale: Option<&'a str>,
    acct_locale: Option<&'a str>,
) -> &'a str {
    course_locale
        .filter(|s| !s.is_empty())
        .or_else(|| user_locale.filter(|s| !s.is_empty()))
        .or_else(|| acct_locale.filter(|s| !s.is_empty()))
        .unwrap_or("en")
}

impl AssignmentBroadcast {
    pub fn with_multiple_dates(mut self, users: std::collections::HashSet<i64>) -> Self {
        self.multiple_dates = users;
        self
    }

    /// Each recipient's `overridden_for(user).due_at`; others get the message's.
    pub fn with_due_by_user(mut self, due: std::collections::HashMap<i64, Option<impl Into<crate::time_parse::WideTime>>>) -> Self {
        self.due_by_user = due.into_iter().map(|(id, d)| (id, d.map(Into::into))).collect();
        self
    }

    /// The `AssignmentOverride` the messages hang off, and its title.
    pub fn for_override(mut self, override_id: i64, title: String) -> Self {
        self.override_asset = Some((override_id, title));
        self.origin_override = Some(override_id);
        self
    }

    /// The `AssignmentOverride` whose policy broadcast this (its summaries hang off it).
    pub fn from_override(mut self, override_id: i64) -> Self {
        self.origin_override = Some(override_id);
        self
    }

    pub async fn send(
        self,
        pool: &canvas_db::PgPool,
        base: &str,
        a: &AssignmentMsg<impl Copy + Into<crate::time_parse::WideTime>>,
        now: chrono::NaiveDateTime,
    ) -> Result<(), crate::api::Fallback> {
        let p = &self.plan;
        if p.channel_roots.is_empty() && p.policies.is_empty() && p.deliveries.is_empty() && p.summaries.is_empty() && p.dashboard.is_empty() {
            return Ok(());
        }
        let mut users: Vec<i64> = p.deliveries.iter().map(|d| d.user_id).chain(p.summaries.iter().map(|s| s.user_id)).collect();
        users.extend(&p.dashboard);
        users.sort_unstable();
        users.dedup();
        let zones = Zones::load(pool, &users, self.root_account_id).await?;
        type RenderKey = (String, String, String, Option<crate::time_parse::WideTime>, bool);
        let mut renders: std::collections::HashMap<RenderKey, (Rendered, String, String)> = std::collections::HashMap::new();
        let override_title = self.override_asset.as_ref().map(|o| o.1.as_str());
        // without an asset `context`, `from_name` is the account's default
        let default_from = match &self.override_asset {
            Some(_) => Some(outgoing_email_default_name(pool, self.root_account_id).await?),
            None => None,
        };
        let mut render_for = |user_id: i64| -> (Rendered, String, String) {
            let zone = zones.of(user_id);
            let locale = infer_course_locale(
                self.course_locale.as_deref(),
                p.user_locales.get(&user_id).map(String::as_str),
                self.acct_locale.as_deref(),
            );
            let due_at = self.due_by_user.get(&user_id).map_or_else(|| a.due_at.map(Into::into), |d| *d);
            let multiple = self.multiple_dates.contains(&user_id);
            let course_name = p.nicknames.get(&user_id).unwrap_or(&self.course_name);
            renders
                .entry((course_name.clone(), zone.iana.clone(), locale.to_string(), due_at, multiple))
                .or_insert_with(|| {
                    let a = AssignmentMsg { course_id: a.course_id, assignment_id: a.assignment_id, title: a.title.clone(), due_at };
                    let mut out = assignment_message(base, self.note, course_name, &a, multiple, override_title, zone, locale, now);
                    if let Some(name) = &default_from {
                        out.0.from_name = Some(name.clone());
                    }
                    out
                })
                .clone()
        };
        let email: Vec<Rendered> = p.deliveries.iter().map(|d| render_for(d.user_id).0).collect();
        let shard_id = canvas_db::default_shard_id(pool).await?;
        let mut summaries = Vec::with_capacity(p.summaries.len());
        for s in &p.summaries {
            let (r, sum_subject, summary) = render_for(s.user_id);
            summaries.push(ns::SummaryText {
                subject: sum_subject,
                url: r.url,
                body: summary,
                send_at: summary_send_at(s, shard_id, now)?,
            });
        }
        let dashboard: Vec<Rendered> = p.dashboard.iter().map(|&u| render_for(u).0).collect();
        let stream = ns::StreamCtx { context_type: "Course", context_id: a.course_id, short_name: &self.course_code };
        let (asset_type, asset_id) = match &self.override_asset {
            Some((id, _)) => ("AssignmentOverride", *id),
            None => ("Assignment", a.assignment_id),
        };
        let ctx = ns::WriteCtx {
            delayed: self.origin_override.map_or((asset_type, asset_id), |id| ("AssignmentOverride", id)),
            // an `AssignmentOverride` has no `context`
            asset_has_context: self.override_asset.is_none(),
        };
        ns::write_full_ctx(
            pool,
            &self.n,
            p,
            asset_type,
            asset_id,
            Some(self.root_account_id),
            &email,
            &summaries,
            &dashboard,
            &stream,
            &ctx,
            now,
        )
        .await?;
        Ok(())
    }
}

const ASSIGNMENT_HR: &str = "<hr style=\"border: 0;\n    height: 1px;\n    background: #333;\n    background-image: -webkit-linear-gradient(left, #ddd, #aaa, #eee);\n    background-image:    -moz-linear-gradient(left, #ddd, #aaa, #eee);\n    background-image:     -ms-linear-gradient(left, #ddd, #aaa, #eee);\n    background-image:      -o-linear-gradient(left, #ddd, #aaa, #eee);\" />";

/// `assignment_<note>.email.erb`, `.email.html.erb` and `.summary.erb`
/// for an assignment without overrides, with dates in `zone` and strings in `locale`.
/// Returns `(email_and_dashboard_rendered, summary_subject, summary_body)`.
#[allow(clippy::too_many_arguments)]
fn assignment_message(
    base: &str,
    note: AssignmentNote,
    course: &str,
    a: &AssignmentMsg<crate::time_parse::WideTime>,
    multiple: bool,
    override_title: Option<&str>,
    zone: &crate::routes::calendar::tz::CalTz,
    locale: &str,
    now: chrono::NaiveDateTime,
) -> (Rendered, String, String) {
    let link_id = match note {
        AssignmentNote::CheckpointsCreated { parent_id, .. } => parent_id,
        _ => a.assignment_id,
    };
    let link = format!("{base}/courses/{}/assignments/{link_id}", a.course_id);
    let format_date = |d| notification_time(zone, d, now, locale);
    let due = a.due_at.map(|date| notification_time(zone, date, now, locale));
    let title = &a.title;
    let (subject, sum_subject, body, inner, footer_text, summary) = match note {
        AssignmentNote::Created | AssignmentNote::CheckpointsCreated { .. } => {
            let due_text = match &due {
                _ if multiple => crate::i18n::t_inferred(locale, "due: Multiple Dates", &[]),
                Some(d) => crate::i18n::t_inferred(
                    locale,
                    "due: %{assignment_due_date_time}",
                    &[("assignment_due_date_time", d)],
                ),
                None => crate::i18n::t_inferred(locale, "due: No Due Date", &[]),
            };
            let sentence = crate::i18n::t_inferred(
                locale,
                "A new assignment has been created for your course, %{course_name}",
                &[("course_name", course)],
            );
            let subj = crate::i18n::t_inferred(
                locale,
                "Assignment Created - %{assignment_name}, %{course_name}",
                &[("assignment_name", title), ("course_name", course)],
            );
            let checkpoints = matches!(note, AssignmentNote::CheckpointsCreated { .. });
            let click_label = crate::i18n::before_label(
                locale,
                &crate::i18n::t(
                    locale,
                    if checkpoints {
                        "messages.checkpoints_created.email.labels.click_to_see_assignment"
                    } else {
                        "messages.assignment_created.email.labels.click_to_see_assignment"
                    },
                    "Click here to view the assignment",
                    &[],
                ),
            );
            let view_txt = crate::i18n::t_inferred(locale, "View the assignment", &[]);
            let (plain, html) = if let AssignmentNote::CheckpointsCreated { topic_due, entry_due, replies, .. } = note {
                let date = |at: Option<crate::time_parse::WideTime>| at.map(format_date)
                    .unwrap_or_else(|| crate::i18n::t_inferred(locale, "No Due Date", &[]));
                let topic = crate::i18n::t_inferred(
                    locale, "due: reply to topic: %{assignment_due_date_time}",
                    &[("assignment_due_date_time", &date(topic_due))],
                );
                let entry = crate::i18n::t_inferred(
                    locale, "additional replies (%{reply_to_entry_required_count}): %{assignment_due_date_time}",
                    &[("reply_to_entry_required_count", &replies.to_string()), ("assignment_due_date_time", &date(entry_due))],
                );
                (
                    format!("{topic}\n    {entry}\n"),
                    format!("{}<br />\n  &nbsp;&nbsp;&nbsp;&nbsp;{}", html_escape(&topic), html_escape(&entry)),
                )
            } else {
                (format!("\n{due_text}"), html_escape(&due_text).to_string())
            };
            let body = format!("\n{sentence}\n\n{title}\n\n\n{plain}\n{click_label}\n{link}\n");
            let summary = if checkpoints { body.clone() } else { format!("\n\n\n{due_text}\n") };
            let hr = if checkpoints { ASSIGNMENT_HR.replace("\n    ", "\n  ") } else { ASSIGNMENT_HR.to_string() };
            (
                subj.clone(),
                subj,
                body,
                format!(
                    "\n<p>{}</p>\n\n{hr}\n\n<p style=\"font-weight: bold;\">{}</p>\n\n\n<p>\n  {}\n</p>\n",
                    html_escape(&sentence),
                    html_escape(title),
                    html
                ),
                view_txt,
                summary,
            )
        }
        AssignmentNote::Changed => {
            let subj = crate::i18n::t(
                locale,
                "messages.assignment_changed.email.html.subject",
                "Assignment Changed: %{title}, %{course}",
                &[("title", title), ("course", course)],
            );
            let sum_subj = crate::i18n::t(
                locale,
                "messages.assignment_changed.summary.subject",
                "Assignment Changed: %{title}, %{course}",
                &[("title", title), ("course", course)],
            );
            let email_body = crate::i18n::t(
                locale,
                "messages.assignment_changed.email.body",
                "The assignment \"%{title}\" for %{course} has changed.  \n\nClick here to view the assignment: \n%{url}",
                &[("title", title), ("course", course), ("url", &link)],
            );
            let html_p = crate::i18n::t(
                locale,
                "messages.assignment_changed.email.html.body",
                "The assignment \"%{title}\" for %{course} has changed.",
                &[("title", title), ("course", course)],
            );
            let link_txt = crate::i18n::t(
                locale,
                "messages.assignment_changed.email.html.link",
                "Click here to view the assignment",
                &[],
            );
            (
                subj,
                sum_subj,
                format!("  \n{email_body}"),
                format!("  \n<p>{}</p>\n", html_escape(&html_p)),
                link_txt,
                String::new(),
            )
        }
        AssignmentNote::DueDateChanged => {
            let subj = crate::i18n::t(
                locale,
                "messages.assignment_due_date_changed.email.html.assignment_due_date_changed",
                "Assignment Due Date Changed: %{assignment_name}, %{course_name}",
                &[("assignment_name", title), ("course_name", course)],
            );
            let sum_subj = crate::i18n::t(
                locale,
                "messages.assignment_due_date_changed.summary.assignment_due_date_changed",
                "Assignment Due Date Changed: %{assignment_name}, %{course_name}",
                &[("assignment_name", title), ("course_name", course)],
            );
            let email_sentence = crate::i18n::t(
                locale,
                "messages.assignment_due_date_changed.email.assignment_due_date_changed_sentence",
                "The due date for the assignment, %{assignment_name}, for the course, %{course_name}, has changed to:",
                &[("assignment_name", title), ("course_name", course)],
            );
            let html_sentence = crate::i18n::t(
                locale,
                "messages.assignment_due_date_changed.email.html.assignment_due_date_changed_sentence",
                "The due date for the assignment, %{assignment_name}, for the course, %{course_name}, has changed to:",
                &[("assignment_name", title), ("course_name", course)],
            );
            let email_when = due.clone().unwrap_or_else(|| {
                crate::i18n::t(locale, "messages.assignment_due_date_changed.email.no_due_date", "No Due Date", &[])
            });
            let html_when = due.clone().unwrap_or_else(|| {
                crate::i18n::t(
                    locale,
                    "messages.assignment_due_date_changed.email.html.no_due_date",
                    "No Due Date",
                    &[],
                )
            });
            let click_label = crate::i18n::before_label(
                locale,
                &crate::i18n::t(
                    locale,
                    "messages.assignment_due_date_changed.email.labels.click_to_see_assignment",
                    "Click here to view the assignment",
                    &[],
                ),
            );
            let link_txt = crate::i18n::t(
                locale,
                "messages.assignment_due_date_changed.email.html.link_text",
                "View the assignment",
                &[],
            );
            let sum_body = match &due {
                Some(d) => format!(
                    "\n  {}\n",
                    crate::i18n::t(
                        locale,
                        "messages.assignment_due_date_changed.summary.due_at",
                        "due: %{assignment_due_date_time}",
                        &[("assignment_due_date_time", d)],
                    )
                ),
                None => format!(
                    "\n  {}\n",
                    crate::i18n::t(
                        locale,
                        "messages.assignment_due_date_changed.summary.no_due_date",
                        "due: No Due Date",
                        &[],
                    )
                ),
            };
            (
                subj,
                sum_subj,
                format!("\n{email_sentence}\n\n  {email_when}\n\n\n{click_label} \n{link}\n"),
                format!("      \n<p>{}</p>\n\n<p>\n  {}\n</p>\n", html_escape(&html_sentence), html_escape(&html_when)),
                link_txt,
                sum_body,
            )
        }
        AssignmentNote::OverrideDueDateChanged => {
            let ov = override_title.unwrap_or("");
            let args = [("assignment_name", title.as_str()), ("course_name", course), ("override", ov)];
            let key = |k: &str| format!("messages.assignment_due_date_override_changed.{k}");
            let subj = crate::i18n::t(
                locale,
                &key("email.html.assignment_due_date_changed"),
                "Assignment Due Date Changed: %{assignment_name}, %{course_name} (%{override})",
                &args,
            );
            let sum_subj = crate::i18n::t(
                locale,
                &key("summary.assignment_due_date_changed"),
                "Assignment Due Date Changed: %{assignment_name}, %{course_name} (%{override})",
                &args,
            );
            let sentence_default =
                "The due date for the assignment, %{assignment_name}, for the course, %{course_name} (%{override}), has changed to:";
            let email_sentence = crate::i18n::t(locale, &key("email.assignment_due_date_changed_sentence"), sentence_default, &args);
            let html_sentence = crate::i18n::t(locale, &key("email.html.assignment_due_date_changed_sentence"), sentence_default, &args);
            let email_when = due.clone().unwrap_or_else(|| crate::i18n::t(locale, &key("email.no_due_date"), "No Due Date", &[]));
            let html_when = due.clone().unwrap_or_else(|| crate::i18n::t(locale, &key("email.html.no_due_date"), "No Due Date", &[]));
            let click_label = crate::i18n::before_label(
                locale,
                &crate::i18n::t(locale, &key("email.labels.click_to_see_assignment"), "Click here to view the assignment", &[]),
            );
            let link_txt = crate::i18n::t(locale, &key("email.html.link"), "Click here to view the assignment", &[]);
            let sum_line = match &due {
                Some(d) => crate::i18n::t(locale, &key("summary.due_at"), "due: %{assignment_due_date_time}", &[("assignment_due_date_time", d)]),
                None => crate::i18n::t(locale, &key("summary.no_due_date"), "due: No Due Date", &[]),
            };
            (
                subj,
                sum_subj,
                format!("      \n{email_sentence}\n\n  {email_when}\n\n\n{click_label} \n{link}\n"),
                format!("      \n<p>{}</p>\n<p>\n  {}\n</p>\n", html_escape(&html_sentence), html_escape(&html_when)),
                link_txt,
                format!("      \n  {sum_line}\n"),
            )
        }
    };
    let footer = format!("<a href=\"{}\">\n    {}\n  </a>", html_escape(&link), html_escape(&footer_text));
    let r = Rendered {
        subject,
        body: with_footer_loc(base, locale, &body),
        html_body: layout_loc(base, locale, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(course.to_string()),
        reply_to_name: None,
    };
    (r, sum_subject, summary)
}

fn ruby_float_str(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e16 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

async fn notif_flag_on(
    fenv: &canvas_flags::Env<'_>,
    target_ref: canvas_db::feature_flags::ContextRef,
    flag: &str,
) -> bool {
    let Ok(Some(t)) = canvas_flags::Target::load(fenv, target_ref).await else {
        return false;
    };
    fenv.feature_enabled(&t, flag).await.unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
async fn notif_restrict_quantitative_data(
    pool: &canvas_db::PgPool,
    fenv: &canvas_flags::Env<'_>,
    registry: &canvas_flags::Registry,
    course_settings: &canvas_policy::facts::Settings,
    root_account_id: i64,
    account_id: i64,
    user_id: i64,
    now: chrono::NaiveDateTime,
) -> bool {
    if !course_settings.truthy("restrict_quantitative_data") {
        return false;
    }
    if !notif_flag_on(
        fenv,
        canvas_db::feature_flags::ContextRef::Account(root_account_id),
        "restrict_quantitative_data",
    )
    .await
    {
        return false;
    }
    use canvas_policy::Policy;
    use canvas_policy::ids::{AccountId, UserId};
    use canvas_policy::load::{Scope, load};
    let Ok(facts) = load(
        pool,
        &Scope {
            users: vec![UserId(user_id)],
            accounts: vec![AccountId(account_id)],
            courses: vec![],
        },
    )
    .await
    else {
        return false;
    };
    let mut pf = crate::policy_flags::PolicyFlags::new(registry);
    let is_account_admin = if let Some(acc) = facts.accounts.get(&AccountId(account_id)) {
        pf.settle(fenv, |f| {
            Policy::new(&facts, f, now).grants(acc, Some(UserId(user_id)), "manage")
        })
        .await
        .unwrap_or(false)
    } else {
        false
    };
    !is_account_admin
}

/// Renders and writes a pre-planned `Submission Graded` or `Submission Grade Changed`
/// broadcast (`BroadcastPolicies::SubmissionPolicy`).
pub async fn send_grade_notification(
    app: &crate::AppState,
    domain_root_account_id: i64,
    base: &str,
    ev: &canvas_db::module_events::GradeNotificationEvent,
    now: chrono::NaiveDateTime,
) -> Result<(), crate::api::Fallback> {
    let pool = app.db.default_pool();
    if ev.plan.channel_roots.is_empty() && ev.plan.policies.is_empty() && ev.plan.deliveries.is_empty() && ev.plan.summaries.is_empty() {
        return Ok(());
    }
    // Rails passes `[submission.user] + observers` as `User` records (no `User.where(id:)` heap
    // reorder), so put the student first and observers in ascending user_id order.
    let mut plan = ev.plan.clone();
    let order_key = |uid: i64| (uid != ev.student_id, uid);
    let mut cc_user: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
    for d in &plan.deliveries {
        cc_user.insert(d.channel_id, d.user_id);
    }
    for s in &plan.summaries {
        cc_user.insert(s.channel_id, s.user_id);
    }
    let mut pol_order: Vec<usize> = (0..plan.policies.len()).collect();
    pol_order.sort_by_key(|&i| {
        let cid = plan.policies[i].0;
        cc_user.get(&cid).map(|&u| order_key(u)).unwrap_or((true, i64::MAX))
    });
    let mut old_to_new = vec![0usize; plan.policies.len()];
    for (new_idx, &old_idx) in pol_order.iter().enumerate() {
        old_to_new[old_idx] = new_idx;
    }
    plan.policies = pol_order.iter().map(|&i| plan.policies[i]).collect();
    plan.deliveries.sort_by_key(|d| order_key(d.user_id));
    plan.summaries.sort_by_key(|s| order_key(s.user_id));
    for s in &mut plan.summaries {
        if let ns::PolicyRef::New(idx) = &mut s.policy {
            *idx = old_to_new[*idx];
        }
    }
    plan.dashboard.sort_by_key(|&u| order_key(u));
    let p = &plan;
    let mut users: Vec<i64> = p
        .deliveries
        .iter()
        .map(|d| d.user_id)
        .chain(p.summaries.iter().map(|s| s.user_id))
        .collect();
    users.sort_unstable();
    users.dedup();

    let zones = Zones::load(pool, &users, ev.root_account_id).await?;
    let fenv = canvas_flags::Env {
        pool,
        registry: &app.flags,
        site_admin_id: crate::site_admin::id_at(app, now).await.ok(),
        domain_root_account_id: Some(domain_root_account_id),
        local: app.test_mode,
    };
    let a2_student = notif_flag_on(
        &fenv,
        canvas_db::feature_flags::ContextRef::Course(ev.course_id),
        "assignments_2_student",
    )
    .await;

    let root_settings_raw = ns::account_settings(pool, ev.root_account_id).await?;
    let root_settings = canvas_policy::facts::Settings::parse(root_settings_raw.as_deref());
    let allow_scores_in_emails = root_settings
        .get("allow_sending_scores_in_emails")
        .and_then(|v| v.as_bool())
        != Some(false);

    let course_settings_raw = canvas_db::module_events::course_settings_yaml(pool, ev.course_id).await?;
    let course_settings = canvas_policy::facts::Settings::parse(course_settings_raw.as_deref());
    let rqd = notif_restrict_quantitative_data(
        pool,
        &fenv,
        &app.flags,
        &course_settings,
        ev.root_account_id,
        ev.course_account_id,
        ev.student_id,
        now,
    )
    .await;

    let default_shard = canvas_db::default_shard_id(pool).await?;
    let course_gid = canvas_db::shards::global_id(default_shard, ev.course_id);
    let override_sub_key = format!("course_{course_gid}");

    // Load per-recipient preferences (`send_observed_names_in_notifications`, `send_scores_in_emails`, override)
    let mut user_prefs: std::collections::HashMap<i64, (bool, bool)> = std::collections::HashMap::new();
    for &uid in &users {
        let raw_prefs = canvas_db::module_events::user_preferences_yaml(pool, uid).await?;
        let parsed = canvas_policy::facts::Settings::parse(raw_prefs.as_deref());
        let send_obs_name = parsed
            .get("send_observed_names_in_notifications")
            .and_then(|v| v.as_bool())
            == Some(true);
        let send_scores = if !allow_scores_in_emails {
            false
        } else {
            let ov_raw = canvas_db::module_events::user_pref_value_yaml(
                pool,
                uid,
                "send_scores_in_emails_override",
                &override_sub_key,
            )
            .await?;
            match ov_raw.as_deref().and_then(|s| canvas_core::yaml::decode(s).ok()) {
                Some(canvas_core::yaml::Value::Bool(b)) => b,
                Some(canvas_core::yaml::Value::Nil) | None => parsed
                    .get("send_scores_in_emails")
                    .is_some_and(|v| !v.is_null() && v.as_bool() != Some(false)),
                Some(_) => true,
            }
        };
        user_prefs.insert(uid, (send_obs_name, send_scores));
    }

    let (course_locale, account_locale) = ns::course_default_locale(pool, ev.course_id).await?;
    let render_for = |uid: i64, slack: bool| {
        let locale = infer_course_locale(
            course_locale.as_deref(),
            p.user_locales.get(&uid).map(String::as_str),
            account_locale.as_deref(),
        );
        let (observe, scores) = user_prefs.get(&uid).copied().unwrap_or_default();
        render_grade_notification_message(
            base,
            ev,
            a2_student,
            uid != ev.student_id && observe,
            scores,
            rqd,
            zones.of(uid),
            now,
            locale,
            slack,
        )
    };
    let email: Vec<Rendered> = p.deliveries.iter().map(|d| {
        let slack = p.paths.get(&d.channel_id).is_some_and(|v| v == "slack");
        let mut message = render_for(d.user_id, slack).0;
        // Message#infer_from_name uses the recipient's nickname. The
        // submission template reads the assignment's original course name.
        if let Some(name) = p.nicknames.get(&d.user_id) {
            message.from_name = Some(name.clone());
        }
        message
    }).collect();
    let mut summaries = Vec::with_capacity(p.summaries.len());
    for s in &p.summaries {
        let (_, subject, body, url) = render_for(s.user_id, false);
        summaries.push(ns::SummaryText {
            subject,
            url: Some(url),
            body,
            send_at: summary_send_at(s, default_shard, now)?,
        });
    }
    let stream = ns::StreamCtx {
        context_type: "Course",
        context_id: ev.course_id,
        short_name: &ev.course_code,
    };
    ns::write_full(
        pool,
        &ev.notification,
        p,
        "Submission",
        ev.submission_id,
        Some(ev.root_account_id),
        &email,
        &summaries,
        &[],
        &stream,
        now,
    )
    .await?;
    Ok(())
}

fn notification_time(zone: &CalTz, utc: crate::time_parse::WideTime, now: chrono::NaiveDateTime, locale: &str) -> String {
    let date = zone.utc_to_local(utc.representative);
    let year = utc.with_clock(date).year;
    let clock_year = chrono::Datelike::year(&date);
    let now = zone.utc_to_local(now);
    let date = if locale == "en" {
        canvas_serializers::locked_for::datetime_string_event(date, now)
    } else {
        crate::i18n::datetime_string_event(locale, date, now)
    };
    if i64::from(clock_year) == year {
        date
    } else {
        date.replace(&clock_year.to_string(), &year.to_string())
    }
}

#[allow(clippy::too_many_arguments)]
fn render_grade_notification_message(
    base: &str,
    ev: &canvas_db::module_events::GradeNotificationEvent,
    a2_student: bool,
    send_name: bool,
    send_score: bool,
    rqd: bool,
    zone: &CalTz,
    now: chrono::NaiveDateTime,
    locale: &str,
    slack: bool,
) -> (Rendered, String, String, String) {
    use canvas_db::module_events::GradeNotificationKind::{Graded, GradeChanged, Posted};

    let link = if a2_student && ev.kind != Posted {
        format!("{base}/courses/{}/assignments/{}", ev.course_id, ev.assignment_id)
    } else {
        format!(
            "{base}/courses/{}/assignments/{}/submissions/{}",
            ev.course_id, ev.assignment_id, ev.student_id
        )
    };
    let scope = match ev.kind {
        Graded => "submission_graded",
        GradeChanged => "submission_grade_changed",
        Posted => "submission_posted",
    };
    let date = notification_time(zone, ev.graded_at.unwrap_or_else(|| now.into()), now, locale);
    let title = ev.assignment_title.as_str();
    let context = ev.course_name.as_str();
    let vars = [
        ("assignment", title),
        ("assignment_title", title),
        ("title", title),
        ("context", context),
        ("course", context),
        ("name", ev.student_name.as_str()),
        ("link", link.as_str()),
        ("date", date.as_str()),
        ("letter_grade", ev.letter_grade.as_deref().unwrap_or_default()),
    ];
    let translate = |format: &str, key: &str, default: &str| {
        crate::i18n::t(locale, &format!("messages.{scope}.{format}.{key}"), default, &vars)
    };
    let inferred = |default: &str| crate::i18n::t_inferred(locale, default, &vars);
    let subject = |format: &str| match ev.kind {
        Graded => translate(format, "subject", "Assignment Graded: %{assignment}, %{context}"),
        GradeChanged if format == "summary" => translate(format, "subject", "Grade Changed: %{title}, %{context}"),
        GradeChanged => translate(format, "subject", "Grade Changed: %{assignment}, %{context}"),
        Posted if format == "summary" => inferred("Grade changes and new comments released for: %{title}, %{course}"),
        Posted => inferred("Submission Posted: %{title}, %{course}"),
    };
    let intro = |format: &str| match ev.kind {
        Graded if send_name => inferred("%{assignment} has been graded for %{name}."),
        Graded => translate(format, "body", "Your assignment %{assignment} has been graded."),
        GradeChanged if send_name => inferred("The grade on assignment %{assignment_title} has been changed for %{name}."),
        GradeChanged => translate(format, "body", "The grade on your assignment %{assignment_title} has been changed."),
        Posted => translate(format, "body", "Your instructor has released grade changes and new comments for %{title}. These changes are now viewable."),
    };
    let graded = |format: &str| match ev.kind {
        GradeChanged => translate(format, "regraded_date", "re-graded: %{date}"),
        _ => translate(format, "graded_date", "graded: %{date}"),
    };
    let score_line = |format: &str| {
        if !send_score {
            return None;
        }
        if ev.excused && format != "summary" {
            return Some(translate(format, "excused", "This assignment has been excused."));
        }
        let score = ev.score?;
        if rqd {
            return Some(translate(format, "grade", "grade: %{letter_grade}"));
        }
        let separator = crate::i18n::t(locale, "number.format.separator", ".", &[]);
        let format_number = |n| ruby_float_str(n).replace('.', &separator);
        let total = ev
            .points_possible
            .map(format_number)
            .unwrap_or_else(|| translate(format, "not_applicable", "N/A"));
        Some(crate::i18n::t(
            locale,
            &format!("messages.{scope}.{format}.score"),
            "score: %{score} out of %{total}",
            &[("score", &format_number(score)), ("total", &total)],
        ))
    };
    let pending = |format: &str| {
        if !ev.pending_review {
            return String::new();
        }
        let key = if ev.kind == GradeChanged {
            "score_pending"
        } else {
            "score_pending_review"
        };
        translate(format, key, "score pending review by the teacher")
    };

    // The three ERB templates use different paragraph breaks and indentation.
    let mut body = match ev.kind {
        Graded => format!("{}\n\n", intro("email")),
        GradeChanged => format!("\n{}\n\n", intro("email")),
        Posted => format!("\n{}\n", intro("email")),
    };
    let escaped = html_escape(&intro("email.html"));
    let mut inner = match ev.kind {
        Graded => format!("\n{escaped}\n\n"),
        GradeChanged => format!("\n  <p>{escaped}</p>\n\n"),
        Posted => format!("\n<p>{escaped}</p>\n\n"),
    };
    let mut summary = String::new();
    if matches!(ev.kind, Graded | Posted) {
        summary.push('\n');
    }
    if send_name && ev.kind != Posted {
        summary.push_str(&format!("  {}\n", inferred("For %{name}")));
    }
    if ev.kind != Posted || ev.graded_at.is_some() {
        let indent = if ev.kind == Posted { "  " } else { "" };
        body.push_str(&format!("{indent}{}\n", graded("email")));
        inner.push_str(&format!("{indent}<p>{}</p>\n", html_escape(&graded("email.html"))));
        summary.push_str(&format!("{indent}{}\n", graded("summary")));
    }
    inner.push('\n');
    if ev.kind == Posted {
        body.push('\n');
    }
    if let Some(line) = score_line("email") {
        let indent = if ev.excused { "    " } else { "      " };
        let prefix = if ev.kind == Graded { "" } else { indent };
        body.push_str(&format!("{prefix}{line}\n"));
        inner.push_str(&format!(
            "{indent}<p>{}</p>\n",
            html_escape(&score_line("email.html").unwrap_or_default())
        ));
    }
    if let Some(line) = score_line("summary") {
        summary.push_str(&format!("    {line}\n"));
    }
    if ev.kind == GradeChanged {
        body.push('\n');
    }
    body.push_str(&format!("{}\n\n", pending("email")));
    summary.push_str(&format!("{}\n", pending("summary")));
    inner.push_str(&format!("\n<p>{}</p>\n", html_escape(&pending("email.html"))));
    let label = if ev.kind == Posted {
        body.push_str(&format!(
            "{}\n",
            translate("email", "link_message", "You can view it here: %{link}.")
        ));
        translate("email.html", "link", "You can view it here")
    } else {
        body.push_str(&format!(
            "{}\n{link}\n",
            translate("email", "link_message", "You can review the assignment here:")
        ));
        translate("email.html", "link_message", "You can review the assignment here")
    };
    let footer = format!(
        "<a href=\"{}\">\n    {}\n  </a>",
        html_escape(&link),
        html_escape(&label)
    );
    let summary_url = if ev.kind == Graded {
        format!("{base}/courses/{}/assignments/{}", ev.course_id, ev.assignment_id)
    } else {
        format!(
            "{base}/courses/{}/assignments/{}/submissions/{}",
            ev.course_id, ev.assignment_id, ev.student_id
        )
    };
    if slack {
        let mut body = match ev.kind {
            Graded if send_name => intro("sms"),
            Graded => translate("sms", "sms_body", "%{assignment} has been graded."),
            GradeChanged => format!("  {}\n\n{}", translate("sms", "body_sms", "Your grade for %{title} in %{context} just changed."), graded("sms")),
            Posted => translate("sms", "body", "Your instructor has released grade changes and new comments for %{title}, %{course}."),
        };
        body.push('\n');
        if ev.kind == Posted && ev.graded_at.is_some() {
            body.push_str(&format!("\n  {}\n", graded("sms")));
        }
        if ev.score.is_some() {
            if let Some(score) = score_line("sms") {
                body.push_str(&format!("    {score}\n"));
            }
        }
        match ev.kind {
            Graded => body.push('\n'),
            GradeChanged => body.push_str(&format!("{}\n\nMore info at {}\n", pending("sms"), base.split_once("://").map_or(base, |(_, host)| host))),
            Posted => body.push_str(&format!("\nMore info at {summary_url}.\n")),
        }
        let r = Rendered {
            subject: crate::i18n::t(locale, "message.default_subject", "Canvas Alert", &[]),
            body,
            html_body: String::new(),
            url: (ev.kind == Posted).then(|| summary_url.clone()),
            from_name: Some(ev.course_name.clone()),
            reply_to_name: None,
        };
        return (r, subject("summary"), summary, summary_url);
    }
    let r = Rendered {
        subject: subject("email.html"),
        body: with_footer_loc(base, locale, &body),
        html_body: layout_loc(base, locale, &inner, Some(&footer)),
        url: Some(link.clone()),
        from_name: Some(ev.course_name.clone()),
        reply_to_name: None,
    };
    (r, subject("summary"), summary, summary_url)
}

pub struct SubmissionCommentNotif<'a> {
    pub comment_id: i64,
    #[allow(dead_code)]
    pub submission_id: i64,
    pub assignment_id: i64,
    pub assignment_title: &'a str,
    pub course_id: i64,
    pub course_name: &'a str,
    pub course_code: &'a str,
    pub root_account_id: i64,
    pub student_id: i64,
    pub student_short_name: &'a str,
    pub anonymous_id: Option<&'a str>,
    pub author_id: i64,
    pub author_name: &'a str,
    pub author_short_name: &'a str,
    pub author_email: &'a str,
    pub author_is_instructor: bool,
    pub author_anonymous_id: Option<&'a str>,
    pub anonymize_students: bool,
    pub anonymize_author: bool,
    pub comment_text: &'a str,
    pub media_comment: bool,
    pub assignment_published: bool,
    pub course_available: bool,
    pub comments_posted: bool,
    pub student_can_read_course: bool,
}

pub async fn send_submission_comment_notifications(
    app: &crate::AppState,
    domain_root_account_id: i64,
    base: &str,
    ev: &SubmissionCommentNotif<'_>,
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    let pool = app.db.default_pool();
    if !canvas_db::submissions_rows::any_notifications_exist(pool).await? {
        return Ok(());
    }
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let fenv = canvas_flags::Env {
        pool,
        registry: &app.flags,
        site_admin_id: crate::site_admin::id_at(app, now).await.ok(),
        domain_root_account_id: Some(domain_root_account_id),
        local: app.test_mode,
    };
    let a2_student = notif_flag_on(
        &fenv,
        canvas_db::feature_flags::ContextRef::Course(ev.course_id),
        "assignments_2_student",
    )
    .await;
    let stream = ns::StreamCtx {
        context_type: "Course",
        context_id: ev.course_id,
        short_name: ev.course_code,
    };

    // 1. `Submission Comment` (to student + observers, excluding author)
    let want_student = ev.course_available
        && ev.comments_posted
        && ev.student_can_read_course
        && (!ev.author_is_instructor || ev.assignment_published);
    if want_student {
        let active_participant = canvas_db::submissions_rows::student_active_by_date_in_course(
            pool,
            ev.course_id,
            ev.student_id,
            now,
        )
        .await?;
        if active_participant {
            let mut recips: Vec<i64> = vec![ev.student_id];
            let obs = canvas_db::submissions_rows::observers_for_student_in_course(
                pool,
                ev.course_id,
                ev.student_id,
            )
            .await?;
            for o in obs {
                if !recips.contains(&o) {
                    recips.push(o);
                }
            }
            recips.retain(|&u| u != ev.author_id);
            if !recips.is_empty() {
                if let Some((notif, plan)) =
                    plan_context(pool, "Submission Comment", &recips, ev.root_account_id, &[ev.course_id]).await?
                {
                    let link = if a2_student {
                        format!("{base}/courses/{}/assignments/{}", ev.course_id, ev.assignment_id)
                    } else {
                        format!(
                            "{base}/courses/{}/assignments/{}/submissions/{}",
                            ev.course_id, ev.assignment_id, ev.student_id
                        )
                    };
                    let summary_link = format!(
                        "{base}/courses/{}/assignments/{}/submissions/{}",
                        ev.course_id, ev.assignment_id, ev.student_id
                    );
                    let author_label = if ev.anonymize_author { "Anonymous User" } else { ev.author_name };
                    let subject = format!(
                        "Submission Comment: {}, {}, {}",
                        ev.student_short_name, ev.assignment_title, ev.course_name
                    );
                    let intro = format!(
                        "{author_label} just made a new comment on the submission for {} for {}",
                        ev.student_short_name, ev.assignment_title
                    );
                    let tail = if ev.media_comment {
                        format!("This message includes media comments. To listen or reply, click this link: {link}.  When allowed, if you need to include an attachment, please log in to Canvas and reply to the submission.")
                    } else {
                        format!("You can review the submission details by clicking this link: {link}.")
                    };
                    let body = format!("{intro}\n\n{}\n\n{tail}\n", ev.comment_text);
                    let mut inner = format!(
                        "<p>{}</p>\n\n{}\n",
                        html_escape(&intro),
                        simple_comment_html(ev.comment_text)
                    );
                    if !ev.anonymize_author {
                        inner.push_str(&format!(
                            "\n    <p height=\"30px\"></p>\n    <p>\n      <b>{}</b>\n      <br/>\n      <a href=\"mailto:{}\">\n        {}\n      </a>\n    </p>\n",
                            html_escape(ev.author_short_name),
                            html_escape(ev.author_email),
                            html_escape(ev.author_email),
                        ));
                    }
                    let html_tail = if ev.media_comment {
                        "This message includes media comments. To listen or reply, click the link below:"
                    } else {
                        "You can review the submission details using the link below."
                    };
                    inner.push_str(&format!("\n<p>{html_tail}</p>\n"));
                    let footer = format!(
                        "<a href=\"{}\">\n    Click here to view the comment\n  </a>",
                        html_escape(&link)
                    );
                    let rendered = Rendered {
                        subject: subject.clone(),
                        body: with_footer(base, &body),
                        html_body: layout(base, &inner, Some(&footer)),
                        url: Some(link.clone()),
                        from_name: Some(author_label.to_string()),
                        reply_to_name: Some(format!("{author_label} via Canvas Notifications")),
                    };
                    let email: Vec<Rendered> = plan.deliveries.iter().map(|_| rendered.clone()).collect();
                    let summary_body = format!("{intro}.\n");
                    let mut summaries = Vec::with_capacity(plan.summaries.len());
                    for s in &plan.summaries {
                        summaries.push(ns::SummaryText {
                            subject: subject.clone(),
                            url: Some(summary_link.clone()),
                            body: summary_body.clone(),
                            send_at: summary_send_at(s, default_shard, now)?,
                        });
                    }
                    ns::write_full(
                        pool,
                        &notif,
                        &plan,
                        "SubmissionComment",
                        ev.comment_id,
                        Some(ev.root_account_id),
                        &email,
                        &summaries,
                        &[],
                        &stream,
                        now,
                    )
                    .await?;
                }
            }
        }
    }

    // 2. `Submission Comment For Teacher` (only when student authored the comment)
    if ev.student_id == ev.author_id {
        let candidates = canvas_db::submissions_rows::instructor_enrollments_in_charge_of(
            pool,
            ev.course_id,
            ev.author_id,
            now,
        )
        .await?;
        let mut recips: Vec<i64> = candidates
            .into_iter()
            .map(|(_, uid)| uid)
            .filter(|&uid| uid != ev.author_id)
            .collect();
        recips.sort_unstable();
        recips.dedup();
        if !recips.is_empty() {
            if let Some((notif, plan)) =
                plan_context(pool, "Submission Comment For Teacher", &recips, ev.root_account_id, &[ev.course_id])
                    .await
                    .map_err(Fallback::after_write)?
            {
                let link = if ev.anonymize_students {
                    format!(
                        "{base}/courses/{}/gradebook/speed_grader?anonymous_id={}&assignment_id={}",
                        ev.course_id,
                        ev.anonymous_id.unwrap_or(""),
                        ev.assignment_id
                    )
                } else {
                    format!(
                        "{base}/courses/{}/assignments/{}/submissions/{}",
                        ev.course_id, ev.assignment_id, ev.student_id
                    )
                };
                let subject = if ev.anonymize_students {
                    format!(
                        "Anonymous Submission Comment: Student ({}), {}, {}",
                        ev.anonymous_id.unwrap_or(""),
                        ev.assignment_title,
                        ev.course_name
                    )
                } else {
                    format!(
                        "Submission Comment: {}, {}, {}",
                        ev.student_short_name, ev.assignment_title, ev.course_name
                    )
                };
                let intro = if ev.anonymize_students {
                    if let Some(aid) = ev.author_anonymous_id.filter(|s| !s.is_empty()) {
                        format!(
                            "Student ({aid}) just made a new comment on the anonymous submission for Student ({}) for {}",
                            ev.anonymous_id.unwrap_or(""),
                            ev.assignment_title
                        )
                    } else {
                        format!(
                            "Someone just made a new comment on the anonymous submission for Student ({}) for {}",
                            ev.anonymous_id.unwrap_or(""),
                            ev.assignment_title
                        )
                    }
                } else {
                    format!(
                        "{} just made a new comment on the submission for {} for {}",
                        ev.author_name, ev.student_short_name, ev.assignment_title
                    )
                };
                let tail = if ev.media_comment {
                    format!("This message includes media comments. To listen or reply, click this link: {link}.")
                } else {
                    format!("You can review the submission details using this link: {link}.")
                };
                let body = format!("{intro}\n\n{}\n\n{tail}\n", ev.comment_text);
                let mut inner = format!(
                    "<p>\n  {}\n</p>\n\n{}\n",
                    html_escape(&intro),
                    simple_comment_html(ev.comment_text)
                );
                if !ev.anonymize_students {
                    inner.push_str(&format!(
                        "\n    <p height=\"30px\"></p>\n    <p>\n      <b>{}</b>\n      <br/>\n      <a href=\"mailto:{}\">\n        {}\n      </a>\n    </p>\n",
                        html_escape(ev.author_short_name),
                        html_escape(ev.author_email),
                        html_escape(ev.author_email),
                    ));
                }
                let html_tail = if ev.media_comment {
                    "This message includes media comments. To listen or reply, click the link below:"
                } else {
                    "You can review the submission details by clicking the link below:"
                };
                inner.push_str(&format!("\n<p>{html_tail}</p>\n"));
                let footer = format!(
                    "<a href=\"{}\">\n    Click here to review the submission\n  </a>",
                    html_escape(&link)
                );
                let author_label = if ev.anonymize_students { "Anonymous User" } else { ev.author_name };
                let rendered = Rendered {
                    subject: subject.clone(),
                    body: with_footer(base, &body),
                    html_body: layout(base, &inner, Some(&footer)),
                    url: Some(link.clone()),
                    from_name: Some(author_label.to_string()),
                    reply_to_name: Some(format!("{author_label} via Canvas Notifications")),
                };
                let email: Vec<Rendered> = plan.deliveries.iter().map(|_| rendered.clone()).collect();
                let summary_body = if ev.anonymize_students && ev.author_anonymous_id.is_some() {
                    format!("{intro}\n")
                } else {
                    format!("{intro}.\n")
                };
                let mut summaries = Vec::with_capacity(plan.summaries.len());
                for s in &plan.summaries {
                    summaries.push(ns::SummaryText {
                        subject: subject.clone(),
                        url: Some(link.clone()),
                        body: summary_body.clone(),
                        send_at: summary_send_at(s, default_shard, now).map_err(Fallback::after_write)?,
                    });
                }
                ns::write_full(
                    pool,
                    &notif,
                    &plan,
                    "SubmissionComment",
                    ev.comment_id,
                    Some(ev.root_account_id),
                    &email,
                    &summaries,
                    &[],
                    &stream,
                    now,
                )
                .await?;
            }
        }
    }
    Ok(())
}

fn simple_comment_html(text: &str) -> String {
    if text.contains('<') {
        text.to_string()
    } else {
        format!("<p>{}</p>", html_escape(text).replace('\n', "<br/>"))
    }
}

/// Instructor messages sent by BroadcastPolicies::SubmissionPolicy.
pub async fn send_instructor_notice(
    pool: &canvas_db::PgPool,
    base: &str,
    kind: canvas_db::module_events::InstructorNotice,
    notice: &Notification,
    submission_id: i64,
    recipients: &[i64],
    now: chrono::NaiveDateTime,
) -> Result<(), Fallback> {
    use canvas_db::module_events::InstructorNotice as Kind;
    if recipients.is_empty() { return Ok(()); }
    let Some(sub)=canvas_db::submissions_grading::load_submission_by_id(pool,submission_id).await? else {return Ok(())};
    let Some(asg)=canvas_db::speedgrader_rows::assignment_by_id(pool,sub.assignment_id).await? else {return Ok(())};
    let root=match asg.root_account_id.or(sub.root_account_id) {
        Some(id)=>id,
        None=>canvas_db::courses_rows::course_by_id(pool,asg.context_id).await?.ok_or(Fallback::AFTER_WRITE)?.root_account_id,
    };
    if suppressed(pool,root,notice.category.as_deref().unwrap_or("")).await? { return Ok(()); }
    let plan = ns::plan_for(pool, notice, recipients, &[asg.context_id], Some(root), None, Some(now)).await?;
    let course_id = asg.context_id;
    let (course_name, course_code) = ns::course_names(pool, course_id).await?;
    let anonymous = crate::routes::speedgrader::common::anonymize_students(pool, &asg).await?;
    let name = canvas_db::assignments_store::user_name_by_id(pool, sub.user_id)
        .await?
        .unwrap_or_default();
    let title = asg.title.as_deref().unwrap_or_default();
    let assignment = asg.id;
    let link = match kind {
        Kind::GroupLate(_) => format!("{base}/courses/{course_id}/assignments/{assignment}"),
        _ if anonymous => format!(
            "{base}/courses/{course_id}/gradebook/speed_grader?anonymous_id={}&assignment_id={assignment}",
            sub.anonymous_id.as_deref().unwrap_or_default()
        ),
        _ => format!(
            "{base}/courses/{course_id}/assignments/{assignment}/submissions/{}",
            sub.user_id
        ),
    };
    let group = match kind {
        Kind::GroupLate(id) => canvas_db::users_rows::active_collaborative_group_names(pool, &[id])
            .await?
            .pop()
            .map(|(_, name)| name)
            .unwrap_or_default(),
        _ => String::new(),
    };
    let (course_locale, account_locale) = ns::course_default_locale(pool, course_id).await?;
    let recipient_locale = |uid: i64| infer_course_locale(
        course_locale.as_deref(), plan.user_locales.get(&uid).map(String::as_str), account_locale.as_deref(),
    );
    let vars = [
        ("assignment_title", title),
        ("assignment_name", title),
        ("user_name", name.as_str()),
        ("course_name", course_name.as_str()),
        ("group_name", group.as_str()),
    ];
    let (subject, summary_subject, body, scope) = match (kind, anonymous) {
        (Kind::Submitted, true) => (
            "Anonymous Submission: %{assignment_title}",
            "Anonymous Submission: %{assignment_title}",
            "A student has just turned in a submission for %{assignment_title} in the course %{course_name}",
            "messages.assignment_submitted.email",
        ),
        (Kind::Submitted, false) => (
            "Submission: %{user_name}, %{assignment_title}",
            "Submission: %{user_name}, %{assignment_title}",
            "%{user_name} has just turned in a submission for %{assignment_title} in the course %{course_name}",
            "messages.assignment_submitted.email",
        ),
        (Kind::Resubmitted, true) => (
            "Anonymous Re-Submission: %{assignment_title}",
            "Anonymous Re-Submission: %{assignment_title}",
            "A student has just turned in a re-submission for %{assignment_title} in the course %{course_name}",
            "messages.assignment_resubmitted.email",
        ),
        (Kind::Resubmitted, false) => (
            "Re-Submission: %{user_name}, %{assignment_title}",
            "Re-Submission: %{user_name}, %{assignment_title}",
            "%{user_name} has just turned in a re-submission for %{assignment_title} in the course %{course_name}",
            "messages.assignment_resubmitted.email",
        ),
        (Kind::Late, true) => (
            "Late anonymous assignment: A student has submitted late for %{assignment_title}",
            "Late Anonymous Assignment: %{assignment_name}",
            "A student has just turned in a late submission for %{assignment_name} in the course %{course_name}",
            "messages.assignment_submitted_late.email",
        ),
        (Kind::Late, false) => (
            "Late assignment: %{user_name} has submitted late for %{assignment_title}",
            "Late Assignment: %{user_name}, %{assignment_name}",
            "%{user_name} has just turned in a late submission for %{assignment_name} in the course %{course_name}",
            "messages.assignment_submitted_late.email",
        ),
        (Kind::GroupLate(_), _) => (
            "Late Assignment: %{group_name}, %{assignment_name}",
            "Late Assignment: %{group_name}, %{assignment_name}",
            "The group %{group_name} has just turned in a late submission for %{assignment_name} in the course %{course_name}.",
            "messages.group_assignment_submitted_late.email",
        ),
    };
    let is_group = matches!(kind, Kind::GroupLate(_));
    let render = |uid: i64| {
        let locale = recipient_locale(uid);
        let translate = |key: &str, text: &str| crate::i18n::t(locale, &format!("{scope}.{key}"), text, &vars);
        let view = "You can view the submission here";
        let click = "Click here to view the submission";
        let label = match kind {
            Kind::GroupLate(_) => translate("html.view_submission_here", view),
            Kind::Late => translate("html.link", click),
            _ => crate::i18n::t_inferred(locale, click, &[]),
        };
        let footer = format!(
            "<a href=\"{}\">\n    {}\n  </a>",
            html_escape(&link),
            html_escape(&label)
        );
        let label = translate(
            if is_group {
                "view_submission_here"
            } else {
                "view_submission"
            },
            view,
        );
        let label = crate::i18n::before_label(locale, &label);
        let (subject, text, inner) = if is_group {
            (
                translate("html.subject", subject),
                translate("body", body),
                format!("<p>{}</p>", html_escape(&translate("html.body", body))),
            )
        } else {
            let text = crate::i18n::t_inferred(locale, body, &vars);
            let inner = format!("<p>\n  {}\n</p>", html_escape(&text));
            (crate::i18n::t_inferred(locale, subject, &vars), text, inner)
        };
        // The late submission templates have a presenter assignment and
        // an extra blank line on either side of the message.
        let pad = if matches!(kind, Kind::Late) && !is_group {
            "\n"
        } else {
            ""
        };
        Rendered {
            subject,
            body: with_footer_loc(base, locale, &format!("{pad}{text}\n\n{label}\n{link}{pad}")),
            html_body: layout_loc(base, locale, &format!("{pad}{inner}{pad}"), Some(&footer)),
            url: Some(link.clone()),
            from_name: Some(course_name.clone()),
            reply_to_name: None,
        }
    };
    let email: Vec<_> = plan.deliveries.iter().map(|d| render(d.user_id)).collect();
    let dashboard: Vec<_> = plan.dashboard.iter().copied().map(render).collect();
    let zones = Zones::load(pool, recipients, root).await?;
    let default_shard = canvas_db::default_shard_id(pool).await?;
    let mut summaries = Vec::new();
    for item in &plan.summaries {
        let locale = recipient_locale(item.user_id);
        let (subject, body) = if is_group {
            (
                crate::i18n::t(
                    locale,
                    "messages.group_assignment_submitted_late.summary.subject",
                    summary_subject,
                    &vars,
                ),
                crate::i18n::t(
                    locale,
                    "messages.group_assignment_submitted_late.summary.body",
                    "The group %{group_name} turned in a late submission for %{assignment_name} in the course %{course_name}.",
                    &vars,
                ),
            )
        } else {
            let zone = zones.of(item.user_id);
            let date = notification_time(zone, sub.submitted_at.unwrap_or_else(|| now.into()), now, locale);
            (
                crate::i18n::t_inferred(locale, summary_subject, &vars),
                crate::i18n::t_inferred(locale, "turned in: %{submission_date}", &[("submission_date", &date)]) + "\n",
            )
        };
        summaries.push(ns::SummaryText {
            subject,
            url: Some(link.clone()),
            body,
            send_at: summary_send_at(item, default_shard, now)?,
        });
    }
    let stream = ns::StreamCtx {
        context_type: "Course",
        context_id: course_id,
        short_name: &course_code,
    };
    ns::write_full(
        pool,
        notice,
        &plan,
        "Submission",
        submission_id,
        Some(root),
        &email,
        &summaries,
        &dashboard,
        &stream,
        now,
    )
    .await?;
    Ok(())
}

/// The author block of the conversation and discussion email templates
/// (`avatar_enabled?` picks the table layout).
#[allow(clippy::too_many_arguments)]
pub fn author_card_html(
    avatars_enabled: bool,
    author_short_name: &str,
    author_avatar_url: Option<&str>,
    author_email: Option<&str>,
    include_email: bool,
    link_href: Option<&str>,
    no_reply_suffix: bool,
) -> String {
    let name_html = if no_reply_suffix {
        format!(
            "<b>{} Please do not reply to this email, it will not be delivered.</b>",
            html_escape(author_short_name)
        )
    } else {
        format!("<b>{}</b>", html_escape(author_short_name))
    };
    let email_val = author_email.unwrap_or_default();
    let email_href = match link_href {
        Some(href) => html_escape(href),
        None => format!("mailto:{}", html_escape(email_val)),
    };
    if avatars_enabled {
        let src = author_avatar_url.unwrap_or("");
        let email_row = if include_email {
            format!(
                "\n          <tr>\n            <td valign=\"top\" align=\"left\">\n              <a href=\"{email_href}\">\n                {}\n              </a>\n            </td>\n          </tr>",
                html_escape(email_val)
            )
        } else {
            String::new()
        };
        format!(
            "  <table border=\"0\" style=\"border-collapse: collapse\">\n    <tr height=\"30px\">\n      <td></td>\n    </tr>\n    <tr >\n      <td align=\"left\" width=\"50\" style=\"width: 50px\"><img style=\"border-radius: 50px; height: 50px; width: 50px;\" height=\"50\" width=\"50\" src=\"{}\" alt=\"{}\"> </td>\n      <td width=\"10\"></td>\n      <td>\n        <table border=\"0\" style=\"font-size: 14px; color: #444444; background-color: #ffffff; font-family: 'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif';\" valign=\"top\" align=\"left\">\n          <tr>\n            <td valign=\"bottom\" align=\"left\">\n              {name_html}\n            </td>\n          </tr>{email_row}\n        </table>\n      </td>\n    </tr>\n  </table>",
            html_escape(src),
            html_escape(author_short_name),
        )
    } else if include_email {
        format!(
            "  <p height=\"30px\"></p>\n  <p>\n    {name_html}\n    <br/>\n    <a href=\"{email_href}\">\n      {}\n    </a>\n  </p>",
            html_escape(email_val)
        )
    } else {
        format!("  <p height=\"30px\"></p>\n  <p>\n    {name_html}\n  </p>")
    }
}

/// `Attachment#readable_size`.
pub fn readable_size(size: Option<i64>) -> String {
    let bytes = size.unwrap_or(0).max(0) as f64;
    if bytes < 1024.0 {
        let n = bytes as i64;
        return if n == 1 {
            "1 Byte".into()
        } else {
            format!("{n} Bytes")
        };
    }
    let units = ["KB", "MB", "GB", "TB"];
    let mut val = bytes / 1024.0;
    let mut idx = 0;
    while val >= 1024.0 && idx + 1 < units.len() {
        val /= 1024.0;
        idx += 1;
    }
    let formatted = if val >= 100.0 {
        format!("{val:.0}")
    } else if val >= 10.0 {
        format!("{val:.1}")
    } else {
        format!("{val:.2}")
    };
    let trimmed = if formatted.contains('.') {
        formatted.trim_end_matches('0').trim_end_matches('.')
    } else {
        formatted.as_str()
    };
    format!("{trimmed} {}", units[idx])
}
