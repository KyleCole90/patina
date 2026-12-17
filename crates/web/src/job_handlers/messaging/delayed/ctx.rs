//! Shared rendering context, asset helpers, URL builders, i18n/date/HTML
//! formatting, and `Message#parse!` layout/footer wrappers for
//! `DelayedNotification.process`.

use canvas_core::yaml::Value as Y;
use canvas_db::PgPool;
use canvas_db::notify_store::Notification;
use canvas_jobs::ruby::RubyValue as R;
use canvas_jobs::worker::JobError;
use canvas_policy::facts::Settings;
use canvas_web_core::api::Call as WebCall;
use canvas_web_core::notifications as mail;
use canvas_web_core::redirect::html_escape;
use canvas_web_core::routes::calendar::tz::CalTz;
use chrono::{Datelike, NaiveDateTime, Timelike};
use sqlx::FromRow;

use super::super::{field, instant, job_error, text, yaml};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PathKind {
    Email,
    Summary,
    Sms,
    Slack,
    Push,
}

#[derive(Debug, Clone, Default)]
pub(super) struct RenderedParts {
    pub subject: String,
    pub body: String,
    pub html_body: String,
    pub url: Option<String>,
    pub transmission_errors: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct DataMap {
    pub raw: R,
}

impl DataMap {
    pub fn new(raw: R) -> Self {
        Self { raw }
    }

    pub fn get(&self, key: &str) -> &R {
        field(&self.raw, key)
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        text(self.get(key))
    }

    pub fn string(&self, key: &str) -> Option<String> {
        match self.get(key) {
            R::Str(s) | R::Symbol(s) => Some(s.clone()),
            R::Int(i) => Some(i.to_string()),
            R::UInt(i) => Some(i.to_string()),
            _ => None,
        }
    }

    pub fn i64(&self, key: &str) -> Option<i64> {
        match self.get(key) {
            R::Int(i) => Some(*i),
            R::UInt(i) => i64::try_from(*i).ok(),
            R::Str(s) => s.parse().ok(),
            R::ActiveRecord { id, .. } => Some(*id),
            _ => None,
        }
    }

    pub fn bool(&self, key: &str) -> bool {
        matches!(self.get(key), R::Bool(true))
    }

    pub fn strings(&self, key: &str) -> Vec<String> {
        match self.get(key) {
            R::Array(items) => items
                .iter()
                .filter_map(|v| match v {
                    R::Str(s) | R::Symbol(s) => Some(s.clone()),
                    R::Int(i) => Some(i.to_string()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn i64s(&self, key: &str) -> Vec<i64> {
        match self.get(key) {
            R::Array(items) => items
                .iter()
                .filter_map(|v| match v {
                    R::Int(i) => Some(*i),
                    R::UInt(i) => i64::try_from(*i).ok(),
                    R::Str(s) => s.parse().ok(),
                    R::ActiveRecord { id, .. } => Some(*id),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn time(&self, key: &str) -> Option<NaiveDateTime> {
        let val = self.get(key);
        if matches!(val, R::Nil) {
            return None;
        }
        let encoded = yaml::encode_ruby(val);
        let parsed = canvas_web_core::api::raised::yaml(&encoded).ok()?;
        instant(&parsed).ok()
    }

    pub async fn updating_user_name(&self, pool: &PgPool) -> String {
        if let Some(name) = self.str("updating_user_name") {
            if !name.is_empty() {
                return name.to_owned();
            }
        }
        if let R::ActiveRecord { id, .. } = self.get("updating_user") {
            if let Ok(Some(name)) =
                sqlx::query_scalar::<_, Option<String>>("SELECT name FROM users WHERE id = $1")
                    .bind(*id)
                    .fetch_optional(pool)
                    .await
            {
                if let Some(n) = name {
                    return n;
                }
            }
        }
        String::new()
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct Recipient {
    pub id: i64,
    pub name: String,
    pub short_name: String,
    pub email: String,
    pub workflow_state: String,
    pub locale: Option<String>,
    pub time_zone: Option<String>,
    pub preferences: Option<String>,
    pub primary_domain: Option<String>,
}

impl Recipient {
    pub fn registered(&self) -> bool {
        self.workflow_state == "registered"
    }

    pub fn send_scores_in_emails(&self, allow_in_root: bool) -> bool {
        if !allow_in_root {
            return false;
        }
        Settings::parse(self.preferences.as_deref()).truthy("send_scores_in_emails")
    }

    pub fn send_observed_names_in_notifications(&self) -> bool {
        Settings::parse(self.preferences.as_deref()).truthy("send_observed_names_in_notifications")
    }
}

pub(super) struct RenderCtx<'a> {
    pub pool: &'a PgPool,
    pub call: &'a WebCall,
    pub notification: &'a Notification,
    pub asset_class: &'a str,
    pub asset_id: i64,
    pub user: &'a Recipient,
    pub data: &'a DataMap,
    pub base_url: String,
    pub host: String,
    pub locale: String,
    pub tz: CalTz,
    pub now: NaiveDateTime,
    pub root_account_id: i64,
    pub custom_logo: Option<String>,
    pub reply_to_enabled: bool,
    pub allow_scores_in_emails: bool,
    pub course_nickname: Option<String>,
    pub author_email_in_notifications: bool,
    pub avatars_enabled: bool,
}

impl<'a> RenderCtx<'a> {
    pub fn dashboard_url(&self) -> String {
        format!("{}/", self.base_url)
    }

    pub fn profile_url(&self) -> String {
        format!("{}/profile", self.base_url)
    }

    pub fn settings_profile_url(&self) -> String {
        if let Some(host) = self.user.primary_domain.as_deref().filter(|s| !s.is_empty()) {
            format!("http://{host}/profile/settings")
        } else {
            format!("{}/profile/settings", self.base_url)
        }
    }

    pub fn login_url(&self) -> String {
        format!("{}/login", self.base_url)
    }

    pub fn reg_confirm_url(&self, code: &str, host_override: Option<&str>) -> String {
        let base = match host_override {
            Some(h) if !h.is_empty() => format!("http://{h}"),
            _ => self.base_url.clone(),
        };
        format!("{base}/register/{code}")
    }

    pub fn confirm_change_password_url(
        &self,
        pseudonym_id: i64,
        code: &str,
        host_override: Option<&str>,
    ) -> String {
        let base = match host_override {
            Some(h) if !h.is_empty() => format!("http://{h}"),
            _ => self.base_url.clone(),
        };
        format!("{base}/pseudonyms/{pseudonym_id}/change_password/{code}")
    }

    pub fn context_prefix(&self, ctx_type: &str, ctx_id: i64) -> String {
        let seg = match ctx_type {
            "Course" => "courses",
            "Group" => "groups",
            "Account" => "accounts",
            "User" => "users",
            other => other,
        };
        format!("{}/{seg}/{ctx_id}", self.base_url)
    }

    pub fn apply_course_name(&self, course_name: &str) -> String {
        self.course_nickname
            .clone()
            .unwrap_or_else(|| course_name.to_owned())
    }

    pub fn datetime_string(&self, dt: impl Into<canvas_db::civil_date::WideTime>) -> String {
        canvas_serializers::locked_for::in_zone(
            canvas_web_core::time_parse::to_local(&self.tz),
            || canvas_serializers::locked_for::datetime_string_event(dt, self.now),
        )
    }

    pub fn datetime_range(&self, start: Option<canvas_db::civil_date::WideTime>, end: Option<canvas_db::civil_date::WideTime>) -> String {
        match (start, end) {
            (None, None) => "No Time Set".into(),
            (Some(s), None) => self.datetime_string(s),
            (Some(s), Some(e)) if s == e => self.datetime_string(s),
            (Some(s), Some(e)) => canvas_serializers::locked_for::in_zone(
                canvas_web_core::time_parse::to_local(&self.tz),
                || {
                    let s_str = canvas_serializers::locked_for::datetime_string_event(s, self.now);
                    let e_str = canvas_serializers::locked_for::datetime_string_event(e, self.now);
                    format!("from {s_str} to {e_str}")
                },
            ),
            (None, Some(e)) => self.datetime_string(e),
        }
    }

    pub fn appointment_datetime(&self, start: Option<canvas_db::civil_date::WideTime>, _end: Option<canvas_db::civil_date::WideTime>) -> String {
        start
            .map(|s| self.datetime_string(s))
            .unwrap_or_default()
    }

    pub fn date_range_no_words(
        &self,
        start: Option<canvas_db::civil_date::WideTime>,
        end: Option<canvas_db::civil_date::WideTime>,
    ) -> String {
        canvas_serializers::locked_for::in_zone(
            canvas_web_core::time_parse::to_local(&self.tz),
            || mail::date_range_no_words(start, end, self.now),
        )
    }

    pub fn html_to_text(&self, html: &str) -> String {
        canvas_a11y::html_text::message_text(html, &self.dashboard_url())
            .unwrap_or_else(|_| canvas_serializers::submissions_ext::html_to_text(html))
    }

    pub fn html_to_simple_html(&self, html: &str) -> String {
        canvas_a11y::sanitize::html_to_simple_html(html, false, &self.dashboard_url())
            .unwrap_or_else(|_| html_escape(html))
    }

    pub fn format_message(&self, text: &str) -> String {
        canvas_web_core::html_text::format_message(text)
    }

    pub fn strip_and_truncate(&self, html: &str, max_length: usize) -> String {
        let plain = self.html_to_text(html);
        let collapsed: String = plain.split_whitespace().collect::<Vec<_>>().join(" ");
        mail::truncate_text(&collapsed, max_length)
    }

    pub fn wrap_email(
        &self,
        subject: String,
        url: Option<String>,
        text_body: &str,
        html_inner: Option<&str>,
        footer_link: Option<&str>,
        remove_profile_url: bool,
    ) -> RenderedParts {
        let is_reg = self.notification.category.as_deref() == Some("Registration");
        let body = if is_reg {
            text_body.to_owned()
        } else {
            mail::with_footer_loc(&self.base_url, &self.locale, text_body)
        };
        let html_body = match html_inner {
            Some(inner) => {
                let mut wrapped = mail::layout_with_profile(
                    &self.base_url,
                    &self.locale,
                    inner,
                    footer_link,
                    !remove_profile_url,
                );
                if let Some(logo) = self.custom_logo.as_deref().filter(|s| !s.is_empty()) {
                    wrapped = wrapped.replacen(
                        "https://du11hjcvx0uqb.cloudfront.net/dist/images/email_signature-d2c5880612.png",
                        &html_escape(logo),
                        1,
                    );
                }
                wrapped
            }
            None => String::new(),
        };
        RenderedParts {
            subject,
            body,
            html_body,
            url,
            transmission_errors: None,
        }
    }

    pub fn wrap_plain(
        &self,
        subject: String,
        url: Option<String>,
        body: String,
    ) -> RenderedParts {
        RenderedParts {
            subject,
            body,
            html_body: String::new(),
            url,
            transmission_errors: None,
        }
    }

    pub async fn course_flag_enabled(&self, course_id: i64, flag: &str) -> Result<bool, JobError> {
        let site_admin = canvas_web_core::site_admin::id_at(super::super::super::app(), self.now)
            .await
            .map_err(job_error)?;
        let fenv = canvas_flags::Env {
            pool: self.pool,
            registry: &super::super::super::app().flags,
            site_admin_id: Some(site_admin),
            domain_root_account_id: Some(self.root_account_id),
            local: super::super::super::app().test_mode,
        };
        let target = canvas_flags::Target::existing(
            &fenv,
            canvas_db::feature_flags::ContextRef::Course(course_id),
        )
        .await
        .map_err(|e| JobError::new(format!("flag target: {e:?}")))?;
        fenv.feature_enabled(&target, flag)
            .await
            .map_err(|e| JobError::new(format!("flag eval: {e:?}")))
    }

    pub async fn context_host(&self, _account_id: Option<i64>) -> String {
        self.host.clone()
    }

    pub fn author_card_html(
        &self,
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
        if self.avatars_enabled {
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
}

pub(super) fn readable_size(size: Option<i64>) -> String {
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

pub(super) fn titleize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut cap = true;
    for ch in s.chars() {
        if ch == '_' || ch == '-' {
            out.push(' ');
            cap = true;
        } else if ch.is_whitespace() {
            out.push(ch);
            cap = true;
        } else if cap {
            for up in ch.to_uppercase() {
                out.push(up);
            }
            cap = false;
        } else {
            out.push(ch);
        }
    }
    out
}

pub(super) fn format_score(score: f64) -> String {
    let s = format!("{score}");
    if s.contains('.') {
        s
    } else {
        format!("{s}.0")
    }
}

pub(super) fn format_long_date(dt: NaiveDateTime) -> String {
    let month = match dt.month() {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "",
    };
    format!(
        "{month} {:02}, {} {:02}:{:02}",
        dt.day(),
        dt.year(),
        dt.hour(),
        dt.minute()
    )
}

#[derive(Debug, Clone, FromRow)]
pub(super) struct ContextInfo {
    pub context_type: String,
    pub context_id: i64,
    pub name: String,
    pub root_account_id: i64,
}

pub(super) async fn load_context(
    pool: &PgPool,
    ctx_type: &str,
    ctx_id: i64,
) -> Result<Option<ContextInfo>, sqlx::Error> {
    let row: Option<(String, Option<i64>)> = match ctx_type {
        "Course" => {
            sqlx::query_as("SELECT COALESCE(name, ''), root_account_id FROM courses WHERE id = $1")
                .bind(ctx_id)
                .fetch_optional(pool)
                .await?
        }
        "Group" => {
            sqlx::query_as("SELECT COALESCE(name, ''), root_account_id FROM groups WHERE id = $1")
                .bind(ctx_id)
                .fetch_optional(pool)
                .await?
        }
        "Account" => {
            sqlx::query_as(
                "SELECT COALESCE(name, ''), COALESCE(root_account_id, id) FROM accounts WHERE id = $1",
            )
            .bind(ctx_id)
            .fetch_optional(pool)
            .await?
        }
        "User" => {
            sqlx::query_as("SELECT COALESCE(name, ''), NULL::bigint FROM users WHERE id = $1")
                .bind(ctx_id)
                .fetch_optional(pool)
                .await?
        }
        _ => None,
    };
    Ok(row.map(|(name, root)| ContextInfo {
        context_type: ctx_type.to_owned(),
        context_id: ctx_id,
        name,
        root_account_id: root.unwrap_or(0),
    }))
}

pub(super) async fn load_user_name(
    pool: &PgPool,
    user_id: i64,
) -> Result<(String, String, Option<String>, Option<String>), sqlx::Error> {
    let row: Option<(Option<String>, Option<String>, Option<String>, Option<String>)> =
        sqlx::query_as(
            "SELECT u.name, u.short_name, u.avatar_image_url,
                    (SELECT path FROM communication_channels WHERE user_id = u.id AND path_type = 'email'
                     AND workflow_state <> 'retired' ORDER BY position, id LIMIT 1)
               FROM users u WHERE u.id = $1",
        )
        .bind(user_id)
        .fetch_optional(pool)
        .await?;
    Ok(match row {
        Some((name, short, avatar, email)) => {
            let n = name.unwrap_or_default();
            let s = short.filter(|v| !v.is_empty()).unwrap_or_else(|| n.clone());
            (n, s, avatar, email)
        }
        None => (String::new(), String::new(), None, None),
    })
}

pub(super) fn readable_role_type(role_name: Option<&str>, base_type: &str) -> String {
    if let Some(name) = role_name.filter(|s| !s.is_empty()) {
        return match name {
            "StudentEnrollment" => "Student".into(),
            "TeacherEnrollment" => "Teacher".into(),
            "TaEnrollment" => "TA".into(),
            "DesignerEnrollment" => "Designer".into(),
            "ObserverEnrollment" => "Observer".into(),
            "AccountAdmin" => "Account Admin".into(),
            other => other.to_owned(),
        };
    }
    match base_type {
        "StudentEnrollment" => "Student".into(),
        "TeacherEnrollment" => "Teacher".into(),
        "TaEnrollment" => "TA".into(),
        "DesignerEnrollment" => "Designer".into(),
        "ObserverEnrollment" => "Observer".into(),
        "AccountAdmin" => "Account Admin".into(),
        other => other.to_owned(),
    }
}

pub(super) fn yaml_value_to_naive(v: &Y) -> Option<NaiveDateTime> {
    instant(v).ok()
}
