//! Renders notification messages the way `Message#parse!` does for the email
//! path (`app/messages/<name>.email.erb`, `.email.html.erb`, the email layout
//! and footer), and sends them through `canvas_db::notify_store`.
//!
//! Each notification gets one render function; anything it can't render the
//! way Rails does is an `Err(reason)` for the caller to fall back on before it
//! writes.

use canvas_db::notify_store::{self as ns, Notification, Plan, Rendered};

use crate::redirect::html_escape;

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

/// Every message's origin (`HostUrl.protocol` is http in test).
pub(crate) fn base_url(ctx: &crate::ctx::Ctx) -> String {
    format!("http://{}", ctx.test_host.as_deref().unwrap_or("localhost"))
}

/// `apply_html_template`: the layout around `inner`, with the footer link if any.
fn layout(base: &str, inner: &str, footer_link: Option<&str>) -> String {
    let mut s = String::with_capacity(LAYOUT_HEAD.len() + inner.len() + 2048);
    s.push_str(LAYOUT_HEAD);
    s.push_str(inner);
    s.push_str(LAYOUT_MID);
    if let Some(f) = footer_link {
        s.push_str("\n                ");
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
    })
}

/// A reservation (a child calendar event of an appointment group slot).
pub(crate) struct ReservationMsg<'a> {
    pub ag_id: i64,
    pub title: &'a str,
    pub start_at: chrono::NaiveDateTime,
    /// The participant (`asset.context.name`): a user.
    pub attendee: &'a str,
    /// `contexts_for_user(recipient)` names joined.
    pub courses: &'a str,
    pub available_slots: Option<i64>,
    pub updating_user: &'a str,
    pub cancel_reason: Option<&'a str>,
}

/// `appointment_canceled_by_user.email.erb` and `.email.html.erb` for a user
/// appointment group and a recipient who can read the event (an instructor).
pub(crate) fn appointment_canceled_by_user(
    base: &str,
    m: &ReservationMsg,
    now: chrono::NaiveDateTime,
) -> Rendered {
    let link = format!("{base}/appointment_groups/{}", m.ag_id);
    let when = canvas_serializers::locked_for::datetime_string_event(m.start_at, now);
    let reason = m.cancel_reason.unwrap_or("none given");
    let mut body = format!(
        "\n{u} canceled his/her reservation for \"{t}\".\n\nAppointment details:\nDate/time: {when}\nAttendee: {a}\nCourse: {c}\n",
        u = m.updating_user,
        t = m.title,
        a = m.attendee,
        c = m.courses
    );
    if let Some(n) = m.available_slots {
        body.push_str(&format!("Available time slots: {n}\n"));
    }
    body.push_str(&format!("\nReason for canceling:\n{reason}\n\nView the appointment at the following link: {link}\n"));
    let row = |indent: &str, label: &str, value: &str| {
        format!(
            "{indent}<tr>\n{indent}    <td style=\"padding-right: 10px;\" valign=\"top\">{label}:</td>\n{indent}    <td valign=\"top\">{}</td>\n{indent}</tr>\n",
            html_escape(value)
        )
    };
    let mut inner = format!(
        "\n<p>{} canceled his/her reservation for {}.</p>\n\n<strong>Appointment Details:</strong>\n<p>\n<table border=\"0\" style=\"font-size: 14px; color: #444444;\n    font-family: 'Open Sans', 'Lucida Grande', 'Segoe UI', Arial, Verdana, 'Lucida Sans Unicode', Tahoma, 'Sans Serif';\n    border-collapse: collapse;\">\n",
        html_escape(m.updating_user),
        html_escape(m.title)
    );
    inner.push_str(&row("    ", "Date/Time", &when));
    inner.push_str(&row("      ", "Attendee", m.attendee));
    inner.push_str(&format!(
        "    <tr>\n      <td style=\"padding-right: 10px;\" valign=\"top\">Course:</td>\n      <td valign=\"top\">{}</td>\n    </tr>\n",
        html_escape(m.courses)
    ));
    if let Some(n) = m.available_slots {
        inner.push_str(&row("      ", "Available time slots", &n.to_string()));
    }
    inner.push_str(&format!(
        "</table>\n<p style=\"font-weight: bold;\">Reason for canceling</p>\n<p>{}</p>\n",
        html_escape(reason)
    ));
    let footer = format!("<a href=\"{}\">\n    Click here to view the appointment\n  </a>", html_escape(&link));
    Rendered {
        subject: format!("Reservation canceled for {} ({})", m.title, m.courses),
        body: with_footer(base, &body),
        html_body: layout(base, &inner, Some(&footer)),
        url: Some(link),
        from_name: Some(m.updating_user.to_string()),
    }
}
