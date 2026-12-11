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
pub(crate) struct Zones {
    root: CalTz,
    users: std::collections::HashMap<i64, CalTz>,
}

impl Zones {
    pub(crate) async fn load(pool: &canvas_db::PgPool, user_ids: &[i64], root_account_id: i64) -> Result<Zones, crate::api::Fallback> {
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
    pub(crate) fn of(&self, user_id: i64) -> &CalTz {
        self.users.get(&user_id).unwrap_or(&self.root)
    }

    /// One message per delivery, each rendered in its recipient's zone.
    pub(crate) fn render(&self, plan: &Plan, render: impl Fn() -> Rendered) -> Vec<Rendered> {
        self.render_by(plan, |_| render())
    }

    /// [`Zones::render`] for a message that depends on its recipient.
    pub(crate) fn render_by(&self, plan: &Plan, render: impl Fn(i64) -> Rendered) -> Vec<Rendered> {
        plan.deliveries
            .iter()
            .map(|d| {
                let zone = self.of(d.user_id);
                canvas_serializers::locked_for::in_zone(crate::time_parse::to_local(zone), || render(d.user_id))
            })
            .collect()
    }
}

/// Every message's origin (`HostUrl.protocol` is http in test).
pub(crate) fn base_url(ctx: &crate::ctx::Ctx) -> String {
    format!("http://{}", ctx.test_host.as_deref().unwrap_or("localhost"))
}

/// `apply_html_template`: the layout around `inner`, with the footer link if any.
pub(crate) fn layout(base: &str, inner: &str, footer_link: Option<&str>) -> String {
    let mut s = String::with_capacity(LAYOUT_HEAD.len() + inner.len() + 2048);
    s.push_str(LAYOUT_HEAD);
    s.push_str(inner);
    s.push_str(LAYOUT_MID);
    // the blank line before the trimmed `if`, then the link line when present
    s.push('\n');
    if let Some(f) = footer_link {
        s.push_str("                ");
        s.push_str(f);
        s.push_str(" &nbsp;|&nbsp;\n");
    }
    s.push_str(&LAYOUT_TAIL.replace("{profile}", &format!("{base}/profile/communication")));
    s
}

/// `populate_body`'s email footer after the text body.
fn with_footer(base: &str, body: &str) -> String {
    format!(
        "{body}\n\n\n\n\n\n________________________________________\n\nYou received this email because you are participating in one or more classes using Canvas.  To change or turn off email notifications, visit:\n{base}/profile/communication\n\n"
    )
}

/// `String#titleize` for words that are lowercase, Capitalized or digits
/// (where `underscore` and `humanize` change nothing but case).
pub(crate) fn titleize(s: &str) -> Result<String, &'static str> {
    let mut out = String::with_capacity(s.len());
    for (i, word) in s.split(' ').enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let mut cs = word.chars();
        let ok = word.chars().all(|c| c.is_ascii_alphanumeric())
            && cs.next().is_none_or(|_| cs.all(|c| !c.is_ascii_uppercase()));
        if !ok {
            return Err("notification: titleize");
        }
        let mut cs = word.chars();
        if let Some(f) = cs.next() {
            out.push(f.to_ascii_uppercase());
            out.extend(cs.map(|c| c.to_ascii_lowercase()));
        }
    }
    if s.ends_with(" id") || s == "id" {
        return Err("notification: titleize");
    }
    Ok(out)
}

/// `html_to_text(html, base_url: ...)`: only for markup without links or
/// images (where `base_url` changes nothing).
fn html_text(html: &str) -> Result<String, &'static str> {
    let lower = html.to_ascii_lowercase();
    if lower.contains("<a") || lower.contains("<img") || lower.contains("<iframe") {
        return Err("notification: html_to_text links");
    }
    canvas_a11y::html_text::html_to_text(html).map_err(|_| "notification: html_to_text")
}

/// The plan for `name` to `users`, or `None` when Rails has no such notification
/// (`by_name` finds nothing and the broadcast is a no-op).
/// A root account under `suppress_notifications` (`create_message` returns early) is
/// `None` too.
pub(crate) async fn plan(
    pool: &canvas_db::PgPool,
    name: &str,
    users: &[i64],
    root_account_id: i64,
) -> Result<Option<(Notification, Plan)>, crate::api::Fallback> {
    let Some(n) = ns::notification_by_name(pool, name).await? else {
        return Ok(None);
    };
    if suppressed(pool, root_account_id, n.category.as_deref().unwrap_or("")).await? {
        return Ok(None);
    }
    match ns::plan(pool, &n, users).await? {
        Ok(p) => Ok(Some((n, p))),
        Err(why) => Err(crate::api::Fallback(why)),
    }
}

/// `Account#suppress_notification?(notification)` for the root account.
pub(crate) async fn suppressed(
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
/// `outgoing_email_default_name` setting, defaulting to `"Instructure Canvas"`.
pub(crate) async fn outgoing_email_default_name(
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
    Ok("Instructure Canvas".to_string())
}

/// The page a wiki page message is about.
pub(crate) struct WikiPageMsg<'a> {
    pub course_id: i64,
    pub course_name: &'a str,
    pub url: &'a str,
    pub title: &'a str,
    pub body: Option<&'a str>,
}

/// `updated_wiki_page.email.erb` and `.email.html.erb` for a recipient the page
/// is available to (`available_for?`; the caller checks).
pub(crate) fn updated_wiki_page(base: &str, p: &WikiPageMsg) -> Result<Rendered, &'static str> {
    let link = format!("{base}/courses/{}/pages/{}", p.course_id, p.url);
    let title = titleize(p.title)?;
    let text = html_text(p.body.unwrap_or(""))?;
    let body = format!(
        "\nThe page {name} has been updated.\n\n{title}\n\n  {text}\n\nYou can review it here: {link}\n",
        name = p.course_name
    );
    let inner = format!(
        "\n<p>The page {name} has been updated.</p>\n\n<p><strong>{title}</strong></p>\n\n  <p>{text}</p>\n",
        name = html_escape(p.course_name),
        title = html_escape(&title),
        text = html_escape(&text),
    );
    let footer = format!("<a href=\"{}\">\n    Click here to review it\n  </a>", html_escape(&link));
    Ok(Rendered {
        subject: format!("Updated Page: {title}, {}", p.course_name),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(p.course_name.to_string()),
        reply_to_name: None,
    })
}

/// ActiveSupport's `Array#to_sentence` in English.
pub(crate) fn to_sentence(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [head @ .., last] => format!("{}, and {last}", head.join(", ")),
    }
}

/// A reservation (a child calendar event of an appointment group slot).
pub(crate) struct ReservationMsg<'a> {
    pub ag_id: i64,
    pub title: &'a str,
    pub start_at: Option<chrono::NaiveDateTime>,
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
pub(crate) fn appointment_canceled_by_user(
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
pub(crate) fn appointment_deleted_for_user(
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
pub(crate) fn appointment_group_deleted(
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
pub(crate) struct AnnouncementBroadcast {
    items: Vec<(Notification, Plan)>,
    course_id: i64,
    course_name: String,
    root_account_id: i64,
    replyable: bool,
}

/// What `plan_announcement` needs about the course and topic.
pub(crate) struct AnnouncementFacts<'a> {
    pub course_id: i64,
    pub root_account_id: i64,
    pub author: Option<i64>,
    /// After the save.
    pub locked: bool,
    pub section_specific: bool,
    pub message: Option<&'a str>,
}

pub(crate) async fn plan_announcement(
    pool: &canvas_db::PgPool,
    f: &AnnouncementFacts<'_>,
) -> Result<Option<AnnouncementBroadcast>, crate::api::Fallback> {
    use crate::api::Fallback;
    // `send_notification_for_context?`
    if !ns::course_available(pool, f.course_id).await? {
        return Ok(None);
    }
    let mut items = Vec::new();
    // `new_announcement_recipients`: participants (observers too) who can read
    // announcements, minus the author
    let recipients = {
        let names = ["New Announcement", "Announcement Created By You"];
        if !canvas_db::calendar_rows::has_any_notification(pool, &names).await? {
            return Ok(None);
        }
        if f.section_specific {
            return Err(Fallback("notification: section-specific announcement"));
        }
        if ns::course_has_observers(pool, f.course_id).await? {
            return Err(Fallback("notification: announcement observers"));
        }
        if ns::role_overrides_any(pool, &["read_announcements", "post_to_forum"]).await? {
            return Err(Fallback("notification: announcement role overrides"));
        }
        let mut users = ns::course_participants_by_date(pool, f.course_id).await?;
        users.retain(|u| Some(*u) != f.author);
        users
    };
    if let Some(p) = plan(pool, "New Announcement", &recipients, f.root_account_id).await? {
        items.push(p);
    }
    if let Some(author) = f.author {
        if let Some((n, p)) = plan(pool, "Announcement Created By You", &[author], f.root_account_id).await? {
            if !p.deliveries.is_empty() {
                return Err(Fallback("notification: announcement created by you template"));
            }
            items.push((n, p));
        }
    }
    if items.iter().any(|(_, p)| !p.deliveries.is_empty()) {
        // the html template's reply note (`grants_right?(user, :reply)`): students
        // reply unless the topic is locked; comments_disabled isn't modeled
        if ns::course_locks_announcements(pool, f.course_id).await? {
            return Err(Fallback("notification: announcement comments disabled"));
        }
        if canvas_db::assignments_store::course_may_be_concluded(pool, f.course_id).await? {
            return Err(Fallback("notification: announcement in a concluded course"));
        }
        let users: Vec<i64> = items.iter().flat_map(|(_, p)| p.deliveries.iter().map(|d| d.user_id)).collect();
        if !ns::all_students(pool, f.course_id, &users).await? {
            return Err(Fallback("notification: announcement recipient role"));
        }
        simple_paragraphs(f.message.unwrap_or(""))?;
    }
    let course_name = ns::names(pool, "courses", &[f.course_id]).await?.pop().unwrap_or_default();
    Ok(Some(AnnouncementBroadcast {
        items,
        course_id: f.course_id,
        course_name,
        root_account_id: f.root_account_id,
        replyable: !f.locked,
    }))
}

/// Markup `html_to_simple_html` and `html_to_text` leave as written: `<p>` paragraphs
/// of plain text.
fn simple_paragraphs(html: &str) -> Result<(), crate::api::Fallback> {
    let mut rest = html;
    if rest.is_empty() {
        return Err(crate::api::Fallback("notification: announcement message markup"));
    }
    while !rest.is_empty() {
        let Some(inner) = rest.strip_prefix("<p>") else {
            return Err(crate::api::Fallback("notification: announcement message markup"));
        };
        let Some(end) = inner.find("</p>") else {
            return Err(crate::api::Fallback("notification: announcement message markup"));
        };
        let text = &inner[..end];
        if text.is_empty() || text.contains(['<', '>', '&']) || text.trim() != text {
            return Err(crate::api::Fallback("notification: announcement message markup"));
        }
        rest = &inner[end + 4..];
    }
    Ok(())
}

impl AnnouncementBroadcast {
    pub(crate) async fn send(
        self,
        pool: &canvas_db::PgPool,
        base: &str,
        topic_id: i64,
        title: &str,
        message: Option<&str>,
        now: chrono::NaiveDateTime,
    ) -> Result<(), crate::api::Fallback> {
        for (n, p) in &self.items {
            let rendered = if p.deliveries.is_empty() {
                Vec::new()
            } else {
                let r = new_announcement(base, self.course_id, &self.course_name, topic_id, title, message.unwrap_or(""), self.replyable)?;
                vec![r; p.deliveries.len()]
            };
            ns::write(pool, n, p, "DiscussionTopic", topic_id, Some(self.root_account_id), &rendered, now).await?;
        }
        Ok(())
    }
}

/// `new_announcement.email.erb` and `.email.html.erb` for a student recipient (who
/// can reply unless the topic is locked), with a message [`simple_paragraphs`] accepted.
fn new_announcement(
    base: &str,
    course_id: i64,
    course_name: &str,
    topic_id: i64,
    title: &str,
    message: &str,
    replyable: bool,
) -> Result<Rendered, crate::api::Fallback> {
    let link = format!("{base}/courses/{course_id}/announcements/{topic_id}");
    let text = html_text(message).map_err(crate::api::Fallback)?;
    let body = format!("{text}\n\n\n{link}\n");
    let inner = if replyable {
        format!(
            "\n{message}\n\n\n<p>\n    Replies to this email will be posted as a reply to the announcement, which will be seen by everyone in the course.\n</p>\n"
        )
    } else {
        format!("\n{message}\n\n\n")
    };
    let footer = format!("<a href=\"{}\">\n    View announcement\n  </a>", html_escape(&link));
    Ok(Rendered {
        subject: format!("{title}: {course_name}"),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(course_name.to_string()),
        reply_to_name: None,
    })
}

/// `event_date_changed.email.erb` and `.email.html.erb` for a course event, in UTC.
pub(crate) fn event_date_changed(
    base: &str,
    ctx_path: &str,
    course_name: &str,
    event_id: i64,
    title: &str,
    start_at: Option<chrono::NaiveDateTime>,
    end_at: Option<chrono::NaiveDateTime>,
    now: chrono::NaiveDateTime,
) -> Rendered {
    let link = format!("{base}{ctx_path}/calendar_events/{event_id}");
    let dt = |d| canvas_serializers::locked_for::datetime_string_event(d, now);
    let when = match (start_at, end_at) {
        (None, None) => "No Time Set".to_string(),
        (Some(s), None) => dt(s),
        (Some(s), Some(e)) if e == s => dt(s),
        (Some(s), Some(e)) => format!("from {} to {}", dt(s), dt(e)),
        (None, Some(e)) => format!("from  to {}", dt(e)),
    };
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
pub(crate) fn new_event_created(
    base: &str,
    ctx_path: &str,
    course_name: &str,
    event_id: i64,
    title: &str,
    start_at: Option<chrono::NaiveDateTime>,
    end_at: Option<chrono::NaiveDateTime>,
    now: chrono::NaiveDateTime,
) -> Rendered {
    new_event_created_with_rrule(base, ctx_path, course_name, event_id, title, start_at, end_at, None, now)
}

/// [`new_event_created`] with an optional series recurrence description (`rrule_to_natural_language`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn new_event_created_with_rrule(
    base: &str,
    ctx_path: &str,
    course_name: &str,
    event_id: i64,
    title: &str,
    start_at: Option<chrono::NaiveDateTime>,
    end_at: Option<chrono::NaiveDateTime>,
    rrule_nl: Option<&str>,
    now: chrono::NaiveDateTime,
) -> Rendered {
    let link = format!("{base}{ctx_path}/calendar_events/{event_id}");
    let dt = |d| canvas_serializers::locked_for::datetime_string_event(d, now);
    let when = match (start_at, end_at) {
        (None, None) => "No Time Set".to_string(),
        (Some(s), None) => dt(s),
        (Some(s), Some(e)) if e == s => dt(s),
        (Some(s), Some(e)) => format!("from {} to {}", dt(s), dt(e)),
        (None, Some(e)) => format!("from  to {}", dt(e)),
    };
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

/// `web_conference_invitation.email.erb` and `.email.html.erb` for a course conference.
pub(crate) fn web_conference_invitation(base: &str, course_id: i64, course_name: &str, title: &str) -> Rendered {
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
pub(crate) fn rubric_assessment_submission_reminder(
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
    let inner = format!("\n<p>{}</p>\n", html_escape(&sentence));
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
pub(crate) fn peer_review_invitation(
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
        "\n<p>You've been invited to peer review {}. Follow the link below to review them!</p>\n",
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
pub(crate) struct AppointmentGroupMsg<'a> {
    pub ag_id: i64,
    pub title: &'a str,
    pub start_at: Option<chrono::NaiveDateTime>,
    pub end_at: Option<chrono::NaiveDateTime>,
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
fn date_range_no_words(start: Option<chrono::NaiveDateTime>, end: Option<chrono::NaiveDateTime>, now: chrono::NaiveDateTime) -> String {
    let Some(s) = start else { return String::new() };
    let local = canvas_serializers::locked_for::local;
    let now = local(now);
    let day = |d: chrono::NaiveDateTime| local(d).date().and_hms_opt(0, 0, 0).unwrap_or(d);
    let sd = crate::i18n::date_string("en", day(s), now);
    match end.map(day) {
        Some(e) if e != day(s) => crate::i18n::t(
            "en",
            "time.ranges.different_days",
            "%{start_date_and_time} to %{end_date_and_time}",
            &[("start_date_and_time", &sd), ("end_date_and_time", &crate::i18n::date_string("en", e, now))],
        ),
        _ => sd,
    }
}

/// `appointment_group_published.email.erb` and `.email.html.erb`.
pub(crate) fn appointment_group_published(base: &str, m: &AppointmentGroupMsg, now: chrono::NaiveDateTime) -> Rendered {
    appointment_group_notice(base, m, now, false)
}

/// `appointment_group_updated`: [`appointment_group_published`] with its own
/// subject and sentence (new time slots on an active group).
pub(crate) fn appointment_group_updated(base: &str, m: &AppointmentGroupMsg, now: chrono::NaiveDateTime) -> Rendered {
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
pub(crate) fn appointment_reserved(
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
pub(crate) struct EntryFacts<'a> {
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
pub(crate) struct EntryBroadcast {
    items: Vec<(Notification, Plan)>,
    topic_id: i64,
    title: String,
    context_type: String,
    context_id: i64,
    context_name: String,
    author_name: String,
    root_account_id: i64,
    message: String,
}

const ENTRY_NOTIFICATIONS: [&str; 2] = ["New Discussion Entry", "Announcement Reply"];

pub(crate) async fn plan_entry(
    pool: &canvas_db::PgPool,
    f: &EntryFacts<'_>,
) -> Result<Option<EntryBroadcast>, crate::api::Fallback> {
    use crate::api::Fallback;
    if !canvas_db::calendar_rows::has_any_notification(pool, &ENTRY_NOTIFICATIONS).await? {
        return Ok(None);
    }
    // `discussion_topic.subscribers - [user] - mentioned_users` (the caller refuses
    // mentions)
    let mut subscribers = ns::topic_subscriber_ids(pool, f.topic_id, f.context_type, f.context_id).await?;
    subscribers.retain(|u| *u != f.author);
    if f.graded && !subscribers.is_empty() {
        // `filter_message_users`: only admins are modeled (students need assignment
        // visibility, observers their students')
        if f.context_type != "Course" {
            return Err(Fallback("notification: graded group topic subscribers"));
        }
        let admins = ns::course_participating_admin_ids(pool, f.context_id).await?;
        if subscribers.iter().any(|u| !admins.contains(u)) {
            return Err(Fallback("notification: graded topic subscribers"));
        }
    }
    let mut items = Vec::new();
    if let Some(p) = plan(pool, ENTRY_NOTIFICATIONS[0], &subscribers, f.root_account_id).await? {
        items.push(p);
    }
    if let Some(owner) = f.topic_user_id.filter(|_| f.is_announcement) {
        if let Some(p) = plan(pool, ENTRY_NOTIFICATIONS[1], &[owner], f.root_account_id).await? {
            items.push(p);
        }
    }
    let author_name = ns::user_short_name(pool, f.author).await?;
    if items.iter().any(|(_, p)| !p.deliveries.is_empty()) {
        if f.anonymous {
            return Err(Fallback("notification: anonymous topic entry"));
        }
        let (services, settings) = ns::account_services_and_settings(pool, f.root_account_id).await?;
        if canvas_serializers::submissions_ext::avatars_service_enabled(services.as_deref()) {
            return Err(Fallback("notification: entry message avatars"));
        }
        if canvas_policy::facts::Settings::parse(settings.as_deref()).truthy("author_email_in_notifications") {
            return Err(Fallback("notification: entry message author email"));
        }
        // `CanvasTextHelper.truncate_text(name, max_length: 50)`
        if author_name.chars().count() > 50 {
            return Err(Fallback("notification: entry message long author name"));
        }
        simple_paragraphs(f.message)?;
    }
    let table = if f.context_type == "Group" { "groups" } else { "courses" };
    let context_name = ns::names(pool, table, &[f.context_id]).await?.pop().unwrap_or_default();
    Ok(Some(EntryBroadcast {
        items,
        topic_id: f.topic_id,
        title: f.title.to_string(),
        context_type: f.context_type.to_string(),
        context_id: f.context_id,
        context_name,
        author_name,
        root_account_id: f.root_account_id,
        message: f.message.to_string(),
    }))
}

impl EntryBroadcast {
    pub(crate) async fn send(
        self,
        pool: &canvas_db::PgPool,
        base: &str,
        entry_id: i64,
        now: chrono::NaiveDateTime,
    ) -> Result<(), canvas_db::Error> {
        let seg = if self.context_type == "Group" { "groups" } else { "courses" };
        let link = format!(
            "{base}/{seg}/{}/discussion_topics/{}?entry_id={entry_id}#entry-{entry_id}",
            self.context_id, self.topic_id
        );
        for (n, p) in &self.items {
            let rendered = if p.deliveries.is_empty() {
                Vec::new()
            } else {
                let r = if n.name == ENTRY_NOTIFICATIONS[0] {
                    new_discussion_entry(base, &link, &self)
                } else {
                    announcement_reply(base, &link, &self)
                };
                vec![r; p.deliveries.len()]
            };
            ns::write(pool, n, p, "DiscussionEntry", entry_id, Some(self.root_account_id), &rendered, now).await?;
        }
        Ok(())
    }
}

/// The author block both entry templates show without avatars (and with no
/// author email).
fn entry_author_block(name: &str) -> String {
    format!(
        "  <p height=\"30px\"></p>\n  <p>\n    <b>{}</b>\n    <br/>\n    <a href=\"mailto:\">\n      \n    </a>\n  </p>\n",
        html_escape(name)
    )
}

/// `new_discussion_entry.email.erb` and `.email.html.erb` for a message
/// [`simple_paragraphs`] accepted, with reply-by-email on (`reply_to_disabled`
/// unset in `outgoing_mail.yml`).
fn new_discussion_entry(base: &str, link: &str, e: &EntryBroadcast) -> Rendered {
    let intro = format!("{} replied to {}, {}", e.author_name, e.title, e.context_name);
    let text = canvas_a11y::html_text::html_to_text(&e.message).unwrap_or_default();
    let body = format!(
        "\n{intro}:\n\n{text}\n\n  Comment by replying to this message, or join the conversation using this link: {link}. When allowed, if you need to include an attachment, please log in to Canvas and reply to the discussion.\n\n"
    );
    let inner = format!(
        "{author}\n<p>{intro}:</p>\n\n<p>\n{msg}\n</p>\n  <p>Join the conversation using the link below, or comment by replying to this message.  When allowed, if you need to include an attachment, please log in to Canvas and reply to the discussion.</p>\n\n",
        author = entry_author_block(&e.author_name),
        intro = html_escape(&intro),
        msg = e.message,
    );
    let footer = format!("<a href=\"{}\">\n    Click here to join the conversation\n  </a>", html_escape(link));
    Rendered {
        subject: intro,
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link.to_string()),
        from_name: Some(e.author_name.clone()),
        reply_to_name: Some(format!("{} via Canvas Notifications", e.author_name)),
    }
}

/// `announcement_reply.email.erb` and `.email.html.erb`, as [`new_discussion_entry`].
fn announcement_reply(base: &str, link: &str, e: &EntryBroadcast) -> Rendered {
    let intro = format!(
        "{} posted a new comment on the announcement: {} for {}",
        e.author_name, e.title, e.context_name
    );
    let text = canvas_a11y::html_text::html_to_text(&e.message).unwrap_or_default();
    let body = format!(
        "\n{intro}:\n\n{text}\n\n  Comment by replying to this message, or join the conversation using this link: {link}.When allowed, if you need to include an attachment, please log in to Canvas and reply to the announcement.\n"
    );
    let inner = format!(
        "\n<p>{intro}:</p>\n\n<p>\n  {msg}\n</p>\n\n{author}\n<p>Join the conversation using the link below, or comment by replying to this message.  When allowed, if you need to include an attachment, please log in to Canvas and reply to the announcement.</p>\n",
        intro = html_escape(&intro),
        msg = e.message,
        author = entry_author_block(&e.author_name),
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
pub(crate) struct TopicBroadcast {
    item: (Notification, Plan),
    course_id: i64,
    course_name: String,
    root_account_id: i64,
}

/// `users_with_permissions(active_participants_with_visibility)`: the course's
/// participants by date and the author, who can read the forum.
pub(crate) async fn plan_new_topic(
    pool: &canvas_db::PgPool,
    course_id: i64,
    root_account_id: i64,
    author: i64,
    message: Option<&str>,
) -> Result<Option<TopicBroadcast>, crate::api::Fallback> {
    use crate::api::Fallback;
    if ns::role_overrides_any(pool, &["read_forum"]).await? {
        return Err(Fallback("notification: discussion topic role overrides"));
    }
    let mut users = ns::course_participants_by_date(pool, course_id).await?;
    if !users.contains(&author) {
        users.push(author);
    }
    let users = ns::course_forum_readers(pool, course_id, &users).await?;
    let Some(item) = plan(pool, "New Discussion Topic", &users, root_account_id).await? else {
        return Ok(None);
    };
    if !item.1.deliveries.is_empty() {
        simple_paragraphs(message.unwrap_or(""))?;
    }
    let course_name = ns::names(pool, "courses", &[course_id]).await?.pop().unwrap_or_default();
    Ok(Some(TopicBroadcast { item, course_id, course_name, root_account_id }))
}

impl TopicBroadcast {
    pub(crate) async fn send(
        self,
        pool: &canvas_db::PgPool,
        base: &str,
        topic_id: i64,
        title: &str,
        message: Option<&str>,
        now: chrono::NaiveDateTime,
    ) -> Result<(), canvas_db::Error> {
        let (n, p) = &self.item;
        let rendered = if p.deliveries.is_empty() {
            Vec::new()
        } else {
            let r = new_discussion_topic(base, self.course_id, &self.course_name, topic_id, title, message.unwrap_or(""));
            vec![r; p.deliveries.len()]
        };
        ns::write(pool, n, p, "DiscussionTopic", topic_id, Some(self.root_account_id), &rendered, now).await?;
        Ok(())
    }
}

/// `new_discussion_topic.email.erb` and `.email.html.erb` for an available topic
/// without an attachment and a message [`simple_paragraphs`] accepted.
fn new_discussion_topic(base: &str, course_id: i64, course_name: &str, topic_id: i64, title: &str, message: &str) -> Rendered {
    let link = format!("{base}/courses/{course_id}/discussion_topics/{topic_id}");
    let text = canvas_a11y::html_text::html_to_text(message).unwrap_or_default();
    let body = format!(
        "\nA new discussion has been started that may be interesting to you:\n\n{title}\n\n  {text}\n\n\nJoin the conversation here:\n{link}\n"
    );
    let inner = format!(
        "\n<p>A new discussion has been started that may be interesting to you:</p>\n\n<p><strong>{t}</strong></p>\n\n  {message}\n\n",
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
fn summary_send_at(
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
pub(crate) struct AssignmentMsg {
    pub course_id: i64,
    pub assignment_id: i64,
    pub title: String,
    pub due_at: Option<chrono::NaiveDateTime>,
}

/// Which assignment notification a [`AssignmentBroadcast`] sends.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AssignmentNote {
    Created,
    Changed,
    DueDateChanged,
}

impl AssignmentNote {
    fn name(self) -> &'static str {
        match self {
            Self::Created => "Assignment Created",
            Self::Changed => "Assignment Changed",
            Self::DueDateChanged => "Assignment Due Date Changed",
        }
    }
}

/// An assignment broadcast to the course's participants (`AssignmentParticipants`),
/// planned before the assignment's writes: immediate mail, daily or weekly
/// summaries and dashboard items. Only the shape every recipient sees alike is
/// modeled: no overrides, no observers, rendered in UTC and English.
pub(crate) struct AssignmentBroadcast {
    note: AssignmentNote,
    n: Notification,
    plan: Plan,
    course_name: String,
    course_code: String,
    root_account_id: i64,
}

/// Plans `note` for an assignment with no overrides in an available course.
/// `None` when Rails sends nothing (no such notification, or suppressed).
pub(crate) async fn plan_assignment(
    pool: &canvas_db::PgPool,
    note: AssignmentNote,
    course_id: i64,
    root_account_id: i64,
    now: chrono::NaiveDateTime,
) -> Result<Option<AssignmentBroadcast>, crate::api::Fallback> {
    use crate::api::Fallback;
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
    let users = ns::course_participants_with_observers_by_date(pool, course_id).await?;
    let plan = match ns::plan_with(pool, &n, &users, ns::PlanOpts { summaries: true, dashboard: true }).await? {
        Ok(p) => p,
        Err(why) => return Err(Fallback(why)),
    };
    let any = !(plan.deliveries.is_empty() && plan.summaries.is_empty() && plan.dashboard.is_empty());
    if any && ns::course_locale_set(pool, course_id).await? {
        return Err(Fallback("notification: assignment course locale"));
    }
    let (course_name, course_code) = ns::course_names(pool, course_id).await?;
    Ok(Some(AssignmentBroadcast { note, n, plan, course_name, course_code, root_account_id }))
}

impl AssignmentBroadcast {
    pub(crate) async fn send(
        self,
        pool: &canvas_db::PgPool,
        base: &str,
        a: &AssignmentMsg,
        now: chrono::NaiveDateTime,
    ) -> Result<(), crate::api::Fallback> {
        let p = &self.plan;
        if p.policies.is_empty() && p.deliveries.is_empty() && p.summaries.is_empty() && p.dashboard.is_empty() {
            return Ok(());
        }
        let mut users: Vec<i64> = p.deliveries.iter().map(|d| d.user_id).chain(p.summaries.iter().map(|s| s.user_id)).collect();
        users.extend(&p.dashboard);
        users.sort_unstable();
        users.dedup();
        let zones = Zones::load(pool, &users, self.root_account_id).await?;
        let mut renders: std::collections::HashMap<String, (Rendered, String)> = std::collections::HashMap::new();
        let mut render_for = |user_id: i64| -> (Rendered, String) {
            let zone = zones.of(user_id);
            renders
                .entry(zone.iana.clone())
                .or_insert_with(|| assignment_message(base, self.note, &self.course_name, a, zone, now))
                .clone()
        };
        let email: Vec<Rendered> = p.deliveries.iter().map(|d| render_for(d.user_id).0).collect();
        let shard_id = canvas_db::default_shard_id(pool).await?;
        let mut summaries = Vec::with_capacity(p.summaries.len());
        for s in &p.summaries {
            let (r, summary) = render_for(s.user_id);
            summaries.push(ns::SummaryText {
                subject: r.subject,
                url: r.url,
                body: summary,
                send_at: summary_send_at(s, shard_id, now)?,
            });
        }
        let dashboard: Vec<Rendered> = p.dashboard.iter().map(|&u| render_for(u).0).collect();
        let stream = ns::StreamCtx { context_type: "Course", context_id: a.course_id, short_name: &self.course_code };
        ns::write_full(
            pool,
            &self.n,
            p,
            "Assignment",
            a.assignment_id,
            Some(self.root_account_id),
            &email,
            &summaries,
            &dashboard,
            &stream,
            now,
        )
        .await?;
        Ok(())
    }
}

const ASSIGNMENT_HR: &str = "<hr style=\"border: 0;\n    height: 1px;\n    background: #333;\n    background-image: -webkit-linear-gradient(left, #ddd, #aaa, #eee);\n    background-image:    -moz-linear-gradient(left, #ddd, #aaa, #eee);\n    background-image:     -ms-linear-gradient(left, #ddd, #aaa, #eee);\n    background-image:      -o-linear-gradient(left, #ddd, #aaa, #eee);\" />";

/// `assignment_<note>.email.erb`, `.email.html.erb` and `.summary.erb` (its body)
/// for an assignment without overrides, with dates in `zone`.
fn assignment_message(
    base: &str,
    note: AssignmentNote,
    course: &str,
    a: &AssignmentMsg,
    zone: &crate::routes::calendar::tz::CalTz,
    now: chrono::NaiveDateTime,
) -> (Rendered, String) {
    let link = format!("{base}/courses/{}/assignments/{}", a.course_id, a.assignment_id);
    let due = a
        .due_at
        .map(|d| canvas_serializers::locked_for::datetime_string_event(zone.utc_to_local(d), zone.utc_to_local(now)));
    let title = &a.title;
    let (subject, body, inner, footer_text, summary) = match note {
        AssignmentNote::Created => {
            let due_text = due.as_ref().map_or("due: No Due Date".to_string(), |d| format!("due: {d}"));
            let sentence = format!("A new assignment has been created for your course, {course}");
            (
                format!("Assignment Created - {title}, {course}"),
                format!("\n{sentence}\n\n{title}\n\n\n\n{due_text}\nClick here to view the assignment:\n{link}\n"),
                format!(
                    "\n<p>{}</p>\n\n{ASSIGNMENT_HR}\n\n<p style=\"font-weight: bold;\">{}</p>\n\n\n<p>\n  {}\n</p>\n",
                    html_escape(&sentence),
                    html_escape(title),
                    html_escape(&due_text)
                ),
                "View the assignment",
                format!("\n\n\n{due_text}\n"),
            )
        }
        AssignmentNote::Changed => (
            format!("Assignment Changed: {title}, {course}"),
            format!("  \nThe assignment \"{title}\" for {course} has changed.  \n\nClick here to view the assignment: \n{link}"),
            format!("  \n<p>{}</p>\n", html_escape(&format!("The assignment \"{title}\" for {course} has changed."))),
            "Click here to view the assignment",
            String::new(),
        ),
        AssignmentNote::DueDateChanged => {
            let sentence = format!(
                "The due date for the assignment, {title}, for the course, {course}, has changed to:"
            );
            let when = due.clone().unwrap_or_else(|| "No Due Date".to_string());
            (
                format!("Assignment Due Date Changed: {title}, {course}"),
                format!("\n{sentence}\n\n  {when}\n\n\nClick here to view the assignment: \n{link}\n"),
                format!("      \n<p>{}</p>\n\n<p>\n  {}\n</p>\n", html_escape(&sentence), html_escape(&when)),
                "View the assignment",
                match &due {
                    Some(d) => format!("\n  due: {d}\n"),
                    None => "\n  due: No Due Date\n".to_string(),
                },
            )
        }
    };
    let footer = format!("<a href=\"{}\">\n    {footer_text}\n  </a>", html_escape(&link));
    let r = Rendered {
        subject,
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(course.to_string()),
        reply_to_name: None,
    };
    (r, summary)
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
pub(crate) async fn send_grade_notification(
    app: &crate::AppState,
    domain_root_account_id: i64,
    base: &str,
    ev: &canvas_db::module_events::GradeNotificationEvent,
    now: chrono::NaiveDateTime,
) -> Result<(), crate::api::Fallback> {
    let pool = app.db.default_pool();
    if ev.plan.policies.is_empty() && ev.plan.deliveries.is_empty() && ev.plan.summaries.is_empty() {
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
    let course_gid = if default_shard == 0 {
        ev.course_id
    } else {
        default_shard * 10_000_000_000_000 + ev.course_id
    };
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

    let render_for = |uid: i64| -> (Rendered, String, String) {
        let zone = zones.of(uid);
        let (send_obs_name, send_score) = user_prefs.get(&uid).copied().unwrap_or((false, false));
        let send_name = uid != ev.student_id && send_obs_name;
        render_grade_notification_message(base, ev, a2_student, send_name, send_score, rqd, zone, now)
    };

    let email: Vec<Rendered> = p.deliveries.iter().map(|d| render_for(d.user_id).0).collect();
    let mut summaries = Vec::with_capacity(p.summaries.len());
    for s in &p.summaries {
        let (r, summary_body, summary_url) = render_for(s.user_id);
        summaries.push(ns::SummaryText {
            subject: r.subject,
            url: Some(summary_url),
            body: summary_body,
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
) -> (Rendered, String, String) {
    use canvas_db::module_events::GradeNotificationKind;

    let link = if a2_student {
        format!("{base}/courses/{}/assignments/{}", ev.course_id, ev.assignment_id)
    } else {
        format!(
            "{base}/courses/{}/assignments/{}/submissions/{}",
            ev.course_id, ev.assignment_id, ev.student_id
        )
    };
    let graded_str = canvas_serializers::locked_for::datetime_string_event(
        zone.utc_to_local(ev.graded_at),
        zone.utc_to_local(now),
    );
    let total_str = ev
        .points_possible
        .map(ruby_float_str)
        .unwrap_or_else(|| "N/A".to_string());

    let (subject, body, inner, summary, summary_url) = match ev.kind {
        GradeNotificationKind::Graded => {
            let subject = format!("Assignment Graded: {}, {}", ev.assignment_title, ev.course_name);
            let mut body = String::new();
            if send_name {
                body.push_str(&format!(
                    "{} has been graded for {}.\n\n",
                    ev.assignment_title, ev.student_name
                ));
            } else {
                body.push_str(&format!(
                    "Your assignment {} has been graded.\n\n",
                    ev.assignment_title
                ));
            }
            body.push_str(&format!("graded: {graded_str}\n"));
            if send_score {
                if ev.excused {
                    body.push_str("This assignment has been excused.\n");
                } else if let Some(sc) = ev.score {
                    if rqd {
                        body.push_str(&format!("grade: {}\n", ev.letter_grade.as_deref().unwrap_or("")));
                    } else {
                        body.push_str(&format!("score: {} out of {total_str}\n", ruby_float_str(sc)));
                    }
                }
            }
            if ev.pending_review {
                body.push_str("score pending review by the teacher");
            }
            body.push_str(&format!("\n\nYou can review the assignment here:\n{link}\n"));

            let mut inner = String::from("\n");
            if send_name {
                inner.push_str(&format!(
                    "{}\n\n",
                    html_escape(&format!(
                        "{} has been graded for {}.",
                        ev.assignment_title, ev.student_name
                    ))
                ));
            } else {
                inner.push_str(&format!(
                    "{}\n\n",
                    html_escape(&format!(
                        "Your assignment {} has been graded.",
                        ev.assignment_title
                    ))
                ));
            }
            inner.push_str(&format!("<p>{}</p>\n\n", html_escape(&format!("graded: {graded_str}"))));
            if send_score {
                if ev.excused {
                    inner.push_str("    <p>This assignment has been excused.</p>\n");
                } else if let Some(sc) = ev.score {
                    if rqd {
                        inner.push_str(&format!(
                            "      <p>{}</p>\n",
                            html_escape(&format!("grade: {}", ev.letter_grade.as_deref().unwrap_or("")))
                        ));
                    } else {
                        inner.push_str(&format!(
                            "      <p>{}</p>\n",
                            html_escape(&format!("score: {} out of {total_str}", ruby_float_str(sc)))
                        ));
                    }
                }
            }
            let pending_txt = if ev.pending_review {
                "score pending review by the teacher"
            } else {
                ""
            };
            inner.push_str(&format!("\n<p>{pending_txt}</p>\n"));

            let mut summary = String::from("\n");
            if send_name {
                summary.push_str(&format!("  For {}\n", ev.student_name));
            }
            summary.push_str(&format!("graded: {graded_str}\n"));
            if send_score {
                if let Some(sc) = ev.score {
                    if rqd {
                        summary.push_str(&format!(
                            "    grade: {}\n",
                            ev.letter_grade.as_deref().unwrap_or("")
                        ));
                    } else {
                        summary.push_str(&format!(
                            "    score: {} out of {total_str}\n",
                            ruby_float_str(sc)
                        ));
                    }
                }
            }
            if ev.pending_review {
                summary.push_str("score pending review by the teacher");
            }
            summary.push('\n');

            let summary_url = format!("{base}/courses/{}/assignments/{}", ev.course_id, ev.assignment_id);
            (subject, body, inner, summary, summary_url)
        }
        GradeNotificationKind::GradeChanged => {
            let subject = format!("Grade Changed: {}, {}", ev.assignment_title, ev.course_name);
            let mut body = String::from("\n");
            if send_name {
                body.push_str(&format!(
                    "The grade on assignment {} has been changed for {}.\n\n",
                    ev.assignment_title, ev.student_name
                ));
            } else {
                body.push_str(&format!(
                    "The grade on your assignment {} has been changed.\n\n",
                    ev.assignment_title
                ));
            }
            body.push_str(&format!("re-graded: {graded_str}\n"));
            if send_score {
                if ev.excused {
                    body.push_str("    This assignment has been excused.\n");
                } else if let Some(sc) = ev.score {
                    if rqd {
                        body.push_str(&format!(
                            "      grade: {}\n",
                            ev.letter_grade.as_deref().unwrap_or("")
                        ));
                    } else {
                        body.push_str(&format!(
                            "      score: {} out of {total_str}\n",
                            ruby_float_str(sc)
                        ));
                    }
                }
            }
            body.push('\n');
            if ev.pending_review {
                body.push_str("score pending review by the teacher");
            }
            body.push_str(&format!("\n\nYou can review the assignment here:\n{link}\n"));

            let mut inner = String::from("\n");
            if send_name {
                inner.push_str(&format!(
                    "  <p>{}</p>\n",
                    html_escape(&format!(
                        "The grade on assignment {} has been changed for {}.",
                        ev.assignment_title, ev.student_name
                    ))
                ));
            } else {
                inner.push_str(&format!(
                    "  <p>{}</p>\n",
                    html_escape(&format!(
                        "The grade on your assignment {} has been changed.",
                        ev.assignment_title
                    ))
                ));
            }
            inner.push_str(&format!(
                "\n<p>{}</p>\n\n",
                html_escape(&format!("re-graded: {graded_str}"))
            ));
            if send_score {
                if ev.excused {
                    inner.push_str("    <p>This assignment has been excused.</p>\n");
                } else if let Some(sc) = ev.score {
                    if rqd {
                        inner.push_str(&format!(
                            "      <p>{}</p>\n",
                            html_escape(&format!("grade: {}", ev.letter_grade.as_deref().unwrap_or("")))
                        ));
                    } else {
                        inner.push_str(&format!(
                            "      <p>{}</p>\n",
                            html_escape(&format!("score: {} out of {total_str}", ruby_float_str(sc)))
                        ));
                    }
                }
            }
            let pending_txt = if ev.pending_review {
                "score pending review by the teacher"
            } else {
                ""
            };
            inner.push_str(&format!("\n<p>{pending_txt}</p>\n"));

            let mut summary = String::new();
            if send_name {
                summary.push_str(&format!("  For {}\n", ev.student_name));
            }
            summary.push_str(&format!("re-graded: {graded_str}\n"));
            if send_score {
                if let Some(sc) = ev.score {
                    if rqd {
                        summary.push_str(&format!(
                            "    grade: {}\n",
                            ev.letter_grade.as_deref().unwrap_or("")
                        ));
                    } else {
                        summary.push_str(&format!(
                            "    score: {} out of {total_str}\n",
                            ruby_float_str(sc)
                        ));
                    }
                }
            }
            if ev.pending_review {
                summary.push_str("score pending review by the teacher");
            }
            summary.push('\n');

            let summary_url = format!(
                "{base}/courses/{}/assignments/{}/submissions/{}",
                ev.course_id, ev.assignment_id, ev.student_id
            );
            (subject, body, inner, summary, summary_url)
        }
    };

    let footer = format!(
        "<a href=\"{}\">\n    You can review the assignment here\n  </a>",
        html_escape(&link)
    );
    let r = Rendered {
        subject,
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(ev.course_name.clone()),
        reply_to_name: None,
    };
    (r, summary, summary_url)
}

pub(crate) struct SubmissionCommentNotif<'a> {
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

pub(crate) async fn send_submission_comment_notifications(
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
                    plan(pool, "Submission Comment", &recips, ev.root_account_id).await?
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
                plan(pool, "Submission Comment For Teacher", &recips, ev.root_account_id)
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
