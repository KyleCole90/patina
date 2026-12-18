//! Wave 16/21: `GetAccountNotificationPreferences` and
//! `UpdateAccountNotificationPreferences`
//! (`ui/features/account_notification_settings/graphql/*.js`).
//!
//! `NotificationPolicy.find_all_for` reads a channel's policies and
//! `Notification.all_cached` with no ORDER BY and writes a default policy for
//! every notification without one. Rust issues the same reads without ORDER BY
//! and inserts the missing policies in the same order, so both servers answer
//! from the same heap order and assign the same ids.
use super::raised::db_err;
use std::collections::HashMap;
use std::sync::OnceLock;

use canvas_core::yaml::{self, Value as YVal};
use canvas_db::graphql_notif_prefs as db;
use canvas_policy::Policy;
use canvas_policy::ids::UserId;
use canvas_policy::load::{Scope, load as load_policy_facts};
use serde_json::{Map, Value, json};

use super::doc::doc_hash;
use super::helpers::{
    Prepared, data_response, field_path_pos, invalid_input_message, prepare_relay_or_legacy_id,
    prepared_find_id, root_field_error, user_node_visible, var_id, var_str,
};
use super::variables::{invalid, required_variable};
use super::{GqlRequest, Outcome, flag_env};
use crate::after_write::RubyError;
use crate::api::{ApiError, Fallback};
use crate::policy_flags::PolicyFlags;

const DOC_GET: &str = include_str!("docs/get_account_notification_preferences.graphql");
const DOC_UPDATE: &str = include_str!("docs/update_account_notification_preferences.graphql");

struct Hashes {
    get: String,
    update: String,
}

/// Registers this module's documents with `doc::doc_hash`.
pub(super) fn warm() {
    hashes();
}

fn hashes() -> &'static Hashes {
    static H: OnceLock<Hashes> = OnceLock::new();
    H.get_or_init(|| Hashes { get: doc_hash(DOC_GET), update: doc_hash(DOC_UPDATE) })
}

pub(super) fn lookup(req: super::Operation) -> Option<super::Resolver> {
    let h = hashes();
    match req.op_name {
        "GetAccountNotificationPreferences" if req.doc_hash == h.get => Some(resolver!(get)),
        "UpdateAccountNotificationPreferences" if req.doc_hash == h.update => Some(resolver!(update)),
        _ => None,
    }
}

/// `Notification.valid_configurable_types` (the `NotificationCategoryType` enum).
const CONFIGURABLE: &[&str] = &[
    "Account_Notification", "Added_To_Conversation", "All_Submissions", "Announcement",
    "Announcement_Created_By_You", "Appointment_Availability", "Appointment_Cancelations",
    "Appointment_Signups", "Blueprint", "Calendar", "Content_Link_Error", "Conversation_Created",
    "Conversation_Message", "Course_Content", "Discussion", "DiscussionEntry", "DiscussionMention",
    "ReportedReply", "Due_Date", "Files", "Grading", "Grading_Policies", "Invitation", "Late_Grading",
    "Membership_Update", "Other", "Recording_Ready", "Student_Appointment_Signups", "Submission_Comment",
];

/// `ERB::Util.h` HTML escaping (matches Rails `TextHelper#markdown`).
fn html_escape_erb(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Inline `*...*` -> `<em>...</em>` matching Redcarpet XHTML for notification legends.
fn render_inline_em(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'*' {
            if let Some(rel_end) = s[i + 1..].find('*') {
                let inner = &s[i + 1..i + 1 + rel_end];
                if !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                    out.push_str("<em>");
                    out.push_str(inner);
                    out.push_str("</em>");
                    i += rel_end + 2;
                    continue;
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// `TextHelper#markdown(translated, :auto)` for notification category descriptions.
fn render_simple_mt(translated: &str) -> String {
    let escaped = html_escape_erb(translated.trim());
    let mut blocks: Vec<String> = Vec::new();
    let mut cur_lines: Vec<&str> = Vec::new();
    let flush = |lines: &mut Vec<&str>, blocks: &mut Vec<String>| {
        if lines.is_empty() {
            return;
        }
        let is_list = lines.iter().all(|l| l.trim_start().starts_with("* "));
        if is_list {
            let mut ul = String::from("<ul>\n");
            for l in lines.iter() {
                let item = l.trim_start().strip_prefix("* ").unwrap_or(l).trim();
                ul.push_str("<li>");
                ul.push_str(&render_inline_em(item));
                ul.push_str("</li>\n");
            }
            ul.push_str("</ul>");
            blocks.push(ul);
        } else {
            let joined = lines
                .iter()
                .map(|l| l.trim())
                .collect::<Vec<_>>()
                .join("\n");
            blocks.push(format!("<p>{}</p>", render_inline_em(&joined)));
        }
        lines.clear();
    };
    for line in escaped.lines() {
        if line.trim().is_empty() {
            flush(&mut cur_lines, &mut blocks);
        } else {
            cur_lines.push(line);
        }
    }
    flush(&mut cur_lines, &mut blocks);
    let mut res = blocks.join("\n\n");
    if blocks.len() == 1 && res.starts_with("<p>") && res.ends_with("</p>") {
        res = res[3..res.len() - 4].to_string();
    }
    res.trim().to_string()
}

/// `Notification#category_display_name` and `#category_description` in English
/// (fast path) and via `crate::i18n` for any other locale.
fn category_text(locale: &str, category: &str) -> (String, String) {
    if locale == "en" {
        if let Some((d, s)) = category_text_en(category) {
            return (d.to_string(), s.to_string());
        }
        let t = format!("For {category} notifications");
        return (t.clone(), t);
    }
    let tr = |k: &str, def: &str| crate::i18n::t(locale, k, def, &[]);
    let tri = |def: &str| crate::i18n::t_inferred(locale, def, &[]);
    let mt = |k: &str, def: &str| render_simple_mt(&crate::i18n::t(locale, k, def, &[]));
    let display = match category {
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
    };
    let desc = match category {
        "Announcement" => tr("notification.announcement_description_legend", "New Announcement in your course"),
        "Announcement Created By You" => mt("notification.announcement_created_by_you_description_legend", "* Announcements created by you\n* Replies to announcements you've created"),
        "Course Content" => mt("notification.course_content_description_legend", "Change to course content:\n\n* Page content\n* Quiz content\n* Assignment content"),
        "Files" => tr("notification.files_description_legend", "New file added to your course"),
        "Discussion" => tr("notification.discussion_description_legend", "New Discussion topic in your course"),
        "DiscussionEntry" => tr("notification.discussion_post_description_legend", "New reply on a topic you're subscribed to"),
        "DiscussionMention" => mt("notification.discussion_mention_description_legend", "New Mention in a Discussion\n\n*(Discussion Mentions are only available for courses or accounts that have the Discussions/Announcements Redesign feature flag turned on)*"),
        "ReportedReply" => tr("notification.reported_reply_description_legend", "New reported reply in a Discussion"),
        "Due Date" => tr("notification.due_date_description_legend", "Assignment due date change"),
        "Grading" => mt("notification.grading_description_legend", "Includes:\n\n* Assignment/submission grade entered/changed\n* Grade weight changed"),
        "Late Grading" => mt("notification.late_grading_description_legend", "*(Instructor and Admin only)* Late assignment submission"),
        "All Submissions" => mt("notification.all_submissions_description_legend", "*(Instructor and Admin only)* Assignment submission/resubmission, except quizzes"),
        "Submission Comment" => tr("notification.submission_comment_description_legend", "Assignment submission comment"),
        "Grading Policies" => tr("notification.grading_policies_description_legend", "Course grading policy change"),
        "Invitation" => mt("notification.invitation_description_legend", "Invitation for:\n\n* Web conference\n* Group\n* Collaboration\n* Peer Review & reminder"),
        "Other" => mt("notification.other_description_legend", "*(Instructor and Admin only)*\n\n* Course enrollment\n* Report generated\n* Content export\n* Migration report\n* New account user\n* New student group"),
        "Calendar" => tr("notification.calendar_description_legend", "New and changed items on your course calendar"),
        "Student Appointment Signups" => mt("notification.student_appointment_description_legend", "*(Instructor and Admin only)* Student appointment sign-up"),
        "Appointment Availability" => tri("New appointment timeslots are available for signup"),
        "Appointment Signups" => tr("notification.appointment_signups_description_legend", "New appointment on your calendar"),
        "Appointment Cancelations" => tr("notification.appointment_cancelations_description_legend", "Appointment cancellation"),
        "Conversation Message" => tr("notification.conversation_message_description_legend", "New Inbox messages"),
        "Added To Conversation" => tr("notification.added_to_conversation_description_legend", "You are added to a conversation"),
        "Conversation Created" => tr("notification.conversation_created_description_legend", "You created a conversation"),
        "Recording Ready" => tr("notification.web_conference_recording_ready_legend", "A conference recording is ready"),
        "Membership Update" => mt("notification.membership_update_description_legend", "*(Admin only)*\n\n* pending enrollment activated\n* Group enrollment accepted/rejected"),
        "Blueprint" => mt("notification.blueprint_description_legend", "*(Instructor and Admin only)* Content was synced from a blueprint course to associated courses"),
        "Content Link Error" => mt("notification.content_link_error_description_legend", "*(Instructor and Admin only)* Location and content of a failed link that a student has interacted with"),
        "Account Notification" => mt("notification.account_notification_description_legend", "Institution-wide announcements (also displayed on Dashboard pages)"),
        _ => crate::i18n::t(locale, "notification.missing_description_description_legend", "For %{category} notifications", &[("category", category)]),
    };
    (display, desc)
}

/// `Notification#category_display_name` and `#category_description` in English.
fn category_text_en(category: &str) -> Option<(&'static str, &'static str)> {
    Some(match category {
        "Announcement" => ("Announcement", "New Announcement in your course"),
        "Grading" => ("Grading", "<p>Includes:</p>\n\n<ul>\n<li>Assignment/submission grade entered/changed</li>\n<li>Grade weight changed</li>\n</ul>"),
        "Late Grading" => ("Late Grading", "<em>(Instructor and Admin only)</em> Late assignment submission"),
        "Invitation" => ("Invitation", "<p>Invitation for:</p>\n\n<ul>\n<li>Web conference</li>\n<li>Group</li>\n<li>Collaboration</li>\n<li>Peer Review &amp; reminder</li>\n</ul>"),
        "Grading Policies" => ("Grading Policies", "Course grading policy change"),
        "Submission Comment" => ("Submission Comment", "Assignment submission comment"),
        "All Submissions" => ("All Submissions", "<em>(Instructor and Admin only)</em> Assignment submission/resubmission, except quizzes"),
        "Account Notification" => ("Global Announcements", "Institution-wide announcements (also displayed on Dashboard pages)"),
        "Due Date" => ("Due Date", "Assignment due date change"),
        "Announcement Created By You" => ("Announcement Created By You", "<ul>\n<li>Announcements created by you</li>\n<li>Replies to announcements you&#39;ve created</li>\n</ul>"),
        "Course Content" => ("Course Content", "<p>Change to course content:</p>\n\n<ul>\n<li>Page content</li>\n<li>Quiz content</li>\n<li>Assignment content</li>\n</ul>"),
        "Files" => ("Files", "New file added to your course"),
        "Discussion" => ("New Topic", "New Discussion topic in your course"),
        "DiscussionEntry" => ("New Reply", "New reply on a topic you're subscribed to"),
        "DiscussionMention" => ("New Mention", "<p>New Mention in a Discussion</p>\n\n<p><em>(Discussion Mentions are only available for courses or accounts that have the Discussions/Announcements Redesign feature flag turned on)</em></p>"),
        "ReportedReply" => ("Reported Reply", "New reported reply in a Discussion"),
        "Other" => ("Administrative Notifications", "<p><em>(Instructor and Admin only)</em></p>\n\n<ul>\n<li>Course enrollment</li>\n<li>Report generated</li>\n<li>Content export</li>\n<li>Migration report</li>\n<li>New account user</li>\n<li>New student group</li>\n</ul>"),
        "Calendar" => ("Calendar", "New and changed items on your course calendar"),
        "Student Appointment Signups" => ("Student Appointment Signups", "<em>(Instructor and Admin only)</em> Student appointment sign-up"),
        "Appointment Availability" => ("Appointment Availability", "New appointment timeslots are available for signup"),
        "Appointment Signups" => ("Appointment Signups", "New appointment on your calendar"),
        "Appointment Cancelations" => ("Appointment Cancellations", "Appointment cancellation"),
        "Conversation Message" => ("Conversation Message", "New Inbox messages"),
        "Added To Conversation" => ("Added To Conversation", "You are added to a conversation"),
        "Conversation Created" => ("Conversations Created By Me", "You created a conversation"),
        "Membership Update" => ("Membership Update", "<p><em>(Admin only)</em></p>\n\n<ul>\n<li>pending enrollment activated</li>\n<li>Group enrollment accepted/rejected</li>\n</ul>"),
        "Reminder" => ("Reminder", "For Reminder notifications"),
        "Recording Ready" => ("Recording Ready", "A conference recording is ready"),
        "Blueprint" => ("Blueprint Sync", "<em>(Instructor and Admin only)</em> Content was synced from a blueprint course to associated courses"),
        "Content Link Error" => ("Content Link Error", "<em>(Instructor and Admin only)</em> Location and content of a failed link that a student has interacted with"),
        _ => return None,
    })
}

/// `Notification#default_frequency(user)`.
fn default_frequency(category: Option<&str>, disabled: bool) -> &'static str {
    if disabled {
        return "never";
    }
    match category.unwrap_or("") {
        "All Submissions" | "Announcement Created By You" | "Announcement Reply" | "Calendar"
        | "Course Content" | "Conversation Created" | "Discussion" | "Files"
        | "Student Appointment Signups" | "TestNever" => "never",
        "Account Notification" | "Added To Conversation" | "Announcement" | "Appointment Availability"
        | "Appointment Signups" | "Appointment Cancelations" | "Conversation Message" | "Grading"
        | "Invitation" | "DiscussionMention" | "Migration" | "Recording Ready" | "Registration"
        | "ReportedReply" | "TestImmediately" => "immediately",
        "Due Date" | "Grading Policies" | "TestWeekly" => "weekly",
        _ => "daily",
    }
}

/// ActiveSupport `String#titleize`: `underscore` -> `humanize` -> capitalize each word.
fn active_support_titleize(s: &str) -> String {
    // 1. underscore: split CamelCase boundaries and replace `-` with `_`
    let chars: Vec<char> = s.chars().collect();
    let mut underscored = String::with_capacity(s.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        if c == '-' {
            underscored.push('_');
            continue;
        }
        if c.is_ascii_uppercase() && i > 0 {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            if prev.is_ascii_lowercase()
                || prev.is_ascii_digit()
                || (prev.is_ascii_uppercase() && next_lower)
            {
                underscored.push('_');
            }
        }
        underscored.push(c.to_ascii_lowercase());
    }
    // 2. humanize: strip trailing `_id`, replace `_` with space
    let humanized = underscored
        .strip_suffix("_id")
        .unwrap_or(&underscored)
        .replace('_', " ");
    // 3. titleize: capitalize first char of each word (preserving spacing like ActiveSupport)
    let mut out = String::with_capacity(humanized.len());
    let mut at_word_start = true;
    for c in humanized.chars() {
        if c.is_ascii_alphabetic() {
            if at_word_start {
                out.push(c.to_ascii_uppercase());
                at_word_start = false;
            } else {
                out.push(c);
            }
        } else if c.is_ascii_digit() {
            out.push(c);
            at_word_start = false;
        } else {
            out.push(c);
            if c.is_whitespace() || c == '/' || c == '-' {
                at_word_start = true;
            }
        }
    }
    out
}

/// Ruby `Object#to_s` for a YAML scalar value.
fn yaml_to_s(v: &YVal) -> String {
    match v {
        YVal::Nil => String::new(),
        YVal::Bool(b) => b.to_string(),
        YVal::Int(n) => n.to_string(),
        YVal::Float(f) => format!("{f}"),
        YVal::Str(s) | YVal::Symbol(s) | YVal::BigDecimal(s) => s.clone(),
        other => format!("{other:?}"),
    }
}

/// The user's `preferences` hash (plain Ruby `Hash`, symbol keys indexed by `:key`).
struct Prefs(Vec<(YVal, YVal)>);

impl Prefs {
    fn parse(raw: Option<&str>) -> Result<Self, Fallback> {
        let entries = match raw.filter(|s| !s.trim().is_empty()) {
            None => vec![],
            Some(s) => match crate::api::raised::yaml(s)? {
                YVal::Nil => vec![],
                YVal::Hash(e) => e,
                YVal::Str(_) | YVal::Array(_) | YVal::Int(_) => {
                    return Err(Fallback::after_write(RubyError {
                        class: "TypeError",
                        message: "no implicit conversion of Symbol into Integer".into(),
                    }));
                }
                YVal::Bool(b) => {
                    return Err(Fallback::after_write(RubyError {
                        class: "NoMethodError",
                        message: format!("undefined method '[]' for {b}"),
                    }));
                }
                other => {
                    return Err(Fallback::after_write(RubyError {
                        class: "NoMethodError",
                        message: format!("undefined method '[]' for {}", yaml_to_s(&other)),
                    }));
                }
            },
        };
        Ok(Prefs(entries))
    }

    /// Plain Ruby `Hash#[]` with a Symbol key: ignores string keys.
    fn get(&self, key: &str) -> Option<&YVal> {
        let mut found = None;
        for (k, v) in &self.0 {
            if let YVal::Symbol(s) = k {
                if s == key {
                    found = Some(v);
                }
            }
        }
        found
    }

    fn is_true(&self, key: &str) -> bool {
        matches!(self.get(key), Some(YVal::Bool(true)))
    }

    /// Sets the key; true when the hash changed.
    fn set(&mut self, key: &str, val: YVal) -> bool {
        if let Some((_, v)) = self
            .0
            .iter_mut()
            .find(|(k, _)| matches!(k, YVal::Symbol(s) if s == key))
        {
            if *v == val {
                return false;
            }
            *v = val;
        } else {
            self.0.push((YVal::Symbol(key.into()), val));
        }
        true
    }
}

fn notification_json(
    req: &GqlRequest,
    locale: &str,
    n: Option<&db::Notif>,
    description: bool,
    path_prefix: &[Value],
    errors: &mut Vec<Value>,
) -> Value {
    let Some(n) = n else { return Value::Null };
    let doc = req.incoming_query.as_deref().unwrap_or(&req.raw_query);
    // In `DOC_GET` / `DOC_UPDATE`, field order is `_id`, `category`, ... `name`.
    // If a non-nullable field (`category` or `name`) is NULL, graphql-ruby records
    // a non-null error and bubbles null up to the nullable `notification` field.
    let missing_field = if n.category.is_none() {
        Some("category")
    } else if n.name.is_none() {
        Some("name")
    } else {
        None
    };
    if let Some(field) = missing_field {
        let mut path = path_prefix.to_vec();
        path.push(json!("notification"));
        path.push(json!(field));
        let str_path: Vec<&str> = path
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        let (line, column) = field_path_pos(doc, &str_path).unwrap_or((17, 15));
        errors.push(json!({
            "message": format!("Cannot return null for non-nullable field Notification.{field}"),
            "locations": [{"line": line, "column": column}],
            "path": path,
        }));
        return Value::Null;
    }
    let name = n.name.as_deref().unwrap();
    let category = n.category.as_deref().unwrap();
    let (display, desc) = category_text(locale, category);
    let mut m = Map::new();
    m.insert("_id".into(), json!(n.id.to_string()));
    m.insert("category".into(), json!(category));
    if description {
        m.insert("categoryDescription".into(), json!(desc));
    }
    m.insert("categoryDisplayName".into(), json!(display));
    m.insert("name".into(), json!(name));
    m.insert("__typename".into(), json!("Notification"));
    Value::Object(m)
}

#[allow(clippy::too_many_arguments)]
fn policy_json(
    req: &GqlRequest,
    locale: &str,
    p: &db::Policy,
    notifs: &HashMap<i64, db::Notif>,
    description: bool,
    path_prefix: &[Value],
    errors: &mut Vec<Value>,
) -> Value {
    let mut m = Map::new();
    m.insert("communicationChannelId".into(), json!(p.communication_channel_id.to_string()));
    m.insert("frequency".into(), p.frequency.clone().map_or(Value::Null, Value::String));
    let n = p.notification_id.and_then(|id| notifs.get(&id));
    m.insert(
        "notification".into(),
        notification_json(req, locale, n, description, path_prefix, errors),
    );
    m.insert("__typename".into(), json!("NotificationPolicy"));
    Value::Object(m)
}

/// What both operations read before resolving channels.
struct Shared {
    notifs: Vec<db::Notif>,
    by_id: HashMap<i64, db::Notif>,
    disabled_defaults: bool,
}

/// `NotificationPolicy.find_all_for(channel)`.
// write-safety: a lazy find-or-create; Rails' rerun finds the policies
async fn find_all_for(req: &GqlRequest, s: &Shared, cc_id: i64) -> Result<Vec<db::Policy>, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let mut policies = db::policies(pool, cc_id).await.map_err(db_err)?;
    let now = req.call.ctx.clock.now_naive();
    for n in &s.notifs {
        if policies.iter().any(|p| p.notification_id == Some(n.id)) {
            continue;
        }
        let freq = default_frequency(n.category.as_deref(), s.disabled_defaults);
        if let Some(p) = db::create_policy(pool, cc_id, n.id, freq, now).await.map_err(db_err)? {
            policies.push(p);
        }
    }
    Ok(policies)
}

/// Loads preferences and notification catalog for `target_user_id`.
async fn load_for_user(req: &GqlRequest, target_user_id: i64) -> Result<(Prefs, Shared), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let user = db::user_facts(pool, target_user_id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;
    let prefs = Prefs::parse(user.preferences.as_deref())?;
    let disabled_defaults = !matches!(
        prefs.get("default_notifications_disabled"),
        None | Some(YVal::Nil) | Some(YVal::Bool(false))
    );
    let notifs = db::notifications(pool).await.map_err(db_err)?;
    let by_id = notifs.iter().map(|n| (n.id, n.clone())).collect();
    Ok((prefs, Shared { notifs, by_id, disabled_defaults }))
}

/// `context[:domain_root_account].enable_push_notifications?` (default true;
/// in Ruby `add_setting :enable_push_notifications, boolean: true, default: true`,
/// only `false` disables it; `nil` uses default `true` and strings are truthy).
async fn push_enabled(req: &GqlRequest) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let (settings, _) = db::account_settings_and_locale(pool, req.call.ctx.domain_root_account.id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback::NOT_FOUND)?;
    let parsed = match settings.as_deref().filter(|s| !s.trim().is_empty()) {
        None => YVal::Nil,
        Some(s) => crate::api::raised::yaml(s)?,
    };
    Ok(!matches!(parsed.get("enable_push_notifications"), Some(YVal::Bool(false))))
}

/// `sendScoresInEmails` (no course) and `sendObservedNamesInNotifications`.
async fn pref_fields(
    req: &GqlRequest,
    target_user_id: i64,
    prefs: &Prefs,
    m: &mut Map<String, Value>,
) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    m.insert("sendScoresInEmails".into(), json!(prefs.is_true("send_scores_in_emails")));
    let observer = db::is_observer(pool, target_user_id).await.map_err(db_err)?;
    let names = if observer {
        json!(prefs.is_true("send_observed_names_in_notifications"))
    } else {
        Value::Null
    };
    m.insert("sendObservedNamesInNotifications".into(), names);
    Ok(())
}

/// `target.grants_all_rights?(current_user, :read_profile, :read_email_addresses)`.
async fn can_read_user_notif_prefs(req: &GqlRequest, target_user_id: i64) -> Result<bool, Fallback> {
    if target_user_id == req.user_id {
        return Ok(true);
    }
    let pool = req.call.ctx.app.db.default_pool();
    let scope = Scope {
        users: vec![UserId(req.user_id), UserId(target_user_id)],
        ..Default::default()
    };
    let facts = load_policy_facts(pool, &scope).await.map_err(db_err)?;
    let env = flag_env(&req.call).await?;
    let mut flags = PolicyFlags::new(&req.call.ctx.app.flags);
    let now = req.call.ctx.clock.now_naive();
    let ok = flags
        .settle(&env, |f| {
            let p = Policy::new(&facts, f, now);
            let me = Some(UserId(req.user_id));
            facts.users.get(&UserId(target_user_id)).is_some_and(|u| {
                p.grants(u, me, "read_profile") && p.grants(u, me, "read_email_addresses")
            })
        })
        .await
        .map_err(db_err)?;
    Ok(ok)
}

/// `GetAccountNotificationPreferences`.
async fn get(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(raw_uid) = var_id(&req.variables, "userId") else {
        return required_variable(req, "userId");
    };
    let Some(raw_aid) = var_id(&req.variables, "accountId") else {
        return required_variable(req, "accountId");
    };

    // `legacyNode(_id: $userId, type: User)` resolves via `GraphQLNodeLoader.load("User", raw_uid)`.
    let user_id = match super::helpers::loader_id(req, &raw_uid, "User").await? {
        Some(id) => id,
        None => {
            let mut data = Map::new();
            data.insert("legacyNode".into(), Value::Null);
            return Ok(req.call.json(data_response(data)));
        }
    };
    if db::user_facts(pool, user_id).await.map_err(db_err)?.is_none()
        || !user_node_visible(req, user_id).await?
    {
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Null);
        return Ok(req.call.json(data_response(data)));
    }
    if !can_read_user_notif_prefs(req, user_id).await? {
        let mut user = Map::new();
        user.insert("_id".into(), json!(user_id.to_string()));
        user.insert("notificationPreferences".into(), Value::Null);
        user.insert("__typename".into(), json!("User"));
        let mut data = Map::new();
        data.insert("legacyNode".into(), Value::Object(user));
        return Ok(req.call.json(data_response(data)));
    }

    let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
    let (prefs, shared) = load_for_user(req, user_id).await?;

    // `notificationPolicyOverrides(accountId: $accountId)` uses `relay_or_legacy_id_prepare_func("Account")`.
    let prepared_aid = prepare_relay_or_legacy_id(&raw_aid, "Account");
    let account_id_opt: Option<i64> = match &prepared_aid {
        Prepared::Id(t) => crate::api::find::where_id(t),
        Prepared::WrongType | Prepared::InvalidInput => None,
    };
    let account_exists = match account_id_opt {
        Some(aid) => db::account_root(pool, aid).await.map_err(db_err)?.is_some(),
        None => false,
    };

    let mut np = Map::new();
    pref_fields(req, user_id, &prefs, &mut np).await?;
    let push = push_enabled(req).await?;
    let all_channels: Vec<_> = db::channels(pool, user_id)
        .await
        .map_err(db_err)?
        .into_iter()
        .filter(|cc| push || cc.path_type != "push")
        .collect();
    // In Rails, a dangling `notification_id` raises `RecordNotFound` inside the
    // request's transaction (`GraphqlPostgresTimeout`), rolling back any lazy
    // `find_all_for` policy inserts. Check before creating policies.
    for cc in &all_channels {
        let existing = db::policies(pool, cc.id).await.map_err(db_err)?;
        if existing
            .iter()
            .any(|p| p.notification_id.is_some_and(|nid| !shared.by_id.contains_key(&nid)))
        {
            return Ok(req.call.error(ApiError::NotFound));
        }
        if account_exists {
            let aid = account_id_opt.unwrap();
            let rows = db::account_overrides(pool, cc.id, aid).await.map_err(db_err)?;
            if rows
                .iter()
                .any(|p| p.notification_id.is_some_and(|nid| !shared.by_id.contains_key(&nid)))
            {
                return Ok(req.call.error(ApiError::NotFound));
            }
        }
    }
    let mut errors: Vec<Value> = Vec::new();
    let mut channels = Vec::new();
    let mut chan_idx = 0usize;
    for cc in all_channels {
        let mut c = Map::new();
        c.insert("_id".into(), json!(cc.id.to_string()));
        c.insert("path".into(), json!(cc.path));
        c.insert("pathType".into(), json!(cc.path_type));
        let policies = find_all_for(req, &shared, cc.id).await?;
        if policies
            .iter()
            .any(|p| p.notification_id.is_some_and(|nid| !shared.by_id.contains_key(&nid)))
        {
            return Ok(req.call.error(ApiError::NotFound));
        }
        let mut list = Vec::with_capacity(policies.len());
        for (pidx, p) in policies.iter().enumerate() {
            let prefix = [
                json!("legacyNode"),
                json!("notificationPreferences"),
                json!("channels"),
                json!(chan_idx),
                json!("notificationPolicies"),
                json!(pidx),
            ];
            list.push(policy_json(req, &locale, p, &shared.by_id, true, &prefix, &mut errors));
        }
        c.insert("notificationPolicies".into(), Value::Array(list));
        let overrides = if matches!(prepared_aid, Prepared::InvalidInput) {
            let doc = req.incoming_query.as_deref().unwrap_or(&req.raw_query);
            let (line, column) = field_path_pos(
                doc,
                &["legacyNode", "notificationPreferences", "channels", "notificationPolicyOverrides"],
            )
            .unwrap_or((22, 11));
            let msg = invalid_input_message(&raw_aid)
                .unwrap_or_else(|| format!("Invalid input: {:?}", raw_aid));
            errors.push(json!({
                "message": msg,
                "locations": [{"line": line, "column": column}],
                "path": ["legacyNode", "notificationPreferences", "channels", chan_idx, "notificationPolicyOverrides"],
            }));
            Value::Null
        } else if account_exists {
            let aid = account_id_opt.unwrap();
            let rows = db::account_overrides(pool, cc.id, aid).await.map_err(db_err)?;
            if rows
                .iter()
                .any(|p| p.notification_id.is_some_and(|nid| !shared.by_id.contains_key(&nid)))
            {
                return Ok(req.call.error(ApiError::NotFound));
            }
            let mut ov_list = Vec::with_capacity(rows.len());
            for (oidx, p) in rows.iter().enumerate() {
                let prefix = [
                    json!("legacyNode"),
                    json!("notificationPreferences"),
                    json!("channels"),
                    json!(chan_idx),
                    json!("notificationPolicyOverrides"),
                    json!(oidx),
                ];
                ov_list.push(policy_json(req, &locale, p, &shared.by_id, true, &prefix, &mut errors));
            }
            Value::Array(ov_list)
        } else {
            Value::Null
        };
        c.insert("notificationPolicyOverrides".into(), overrides);
        c.insert("__typename".into(), json!("CommunicationChannel"));
        channels.push(Value::Object(c));
        chan_idx += 1;
    }
    np.insert("channels".into(), Value::Array(channels));
    np.insert("__typename".into(), json!("NotificationPreferences"));

    let mut user = Map::new();
    user.insert("_id".into(), json!(user_id.to_string()));
    user.insert("notificationPreferences".into(), Value::Object(np));
    user.insert("__typename".into(), json!("User"));
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user));
    let body = if errors.is_empty() {
        data_response(data)
    } else {
        json!({ "errors": errors, "data": data })
    };
    Ok(req.call.json(body))
}

/// `Mutations::UpdateNotificationPreferences` with `contextType: Account`.
async fn update(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let vars = &req.variables;
    let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;

    // `Boolean`s, already coerced
    let bool_var = |k: &str| vars.get(k).and_then(Value::as_bool);
    let send_scores = bool_var("sendScoresInEmails");
    let observed = bool_var("sendObservedNamesInNotifications");
    let privacy = bool_var("hasReadPrivacyNotice");
    // `find`s on the prepared ids, so a wrong-type id finds nothing
    let prepared = |k: &str, ty: &str| match var_id(vars, k) {
        None => Ok(None),
        Some(raw) => prepared_find_id(req, &raw, ty, "updateNotificationPreferences").map(Some),
    };
    let channel_id = match prepared("channelId", "CommunicationChannel") {
        Ok(id) => id,
        Err(out) => return out,
    };
    let category = match vars.get("category") {
        None | Some(Value::Null) => None,
        Some(Value::String(c)) if CONFIGURABLE.contains(&c.as_str()) => Some(c.replace('_', " ")),
        _ => return invalid(req),
    };
    // a `NotificationFrequencyType`, already coerced
    let frequency = var_str(vars, "frequency").map(str::to_string);
    // `validate_input`: an account id, and all or none of the policy trio
    let account_id = match prepared("accountId", "Account") {
        Ok(id) => id,
        Err(out) => return out,
    };
    let Some(account_id) = account_id else {
        let msg = crate::i18n::t_inferred(
            &locale,
            "Account level notification preferences require an account_id to update",
            &[],
        );
        return validation_error(req, &msg);
    };
    let trio = [channel_id.is_some(), category.is_some(), frequency.is_some()];
    if trio.iter().any(|b| *b) && !trio.iter().all(|b| *b) {
        let msg = crate::i18n::t_inferred(
            &locale,
            "Notification policies requires the communication channel id, the notification category, and the frequency to update",
            &[],
        );
        return validation_error(req, &msg);
    }
    // `get_context`: `Account.find`
    let Some(root_of) = db::account_root(pool, account_id).await.map_err(db_err)? else {
        return not_found(req);
    };
    let (mut prefs, shared) = load_for_user(req, req.user_id).await?;

    // Check the channel and category before any write. A channel that isn't
    // the user's, or a category with no notifications (or whose titleized name
    // isn't found by `BroadcastPolicy.notification_finder.by_name`), raises
    // "not found" inside the mutation's transaction, rolling back prior writes.
    let mut policy_plan = None;
    if let (Some(cc_id), Some(cat), Some(freq)) = (channel_id, category.as_deref(), frequency.as_deref()) {
        let notifs = db::notifications_in_category(pool, cat).await.map_err(db_err)?;
        if db::channel_owner(pool, cc_id).await.map_err(db_err)? != Some(req.user_id) || notifs.is_empty() {
            return not_found(req);
        }
        // `NotificationPolicy.find_or_update_for(cc, notif.name)` looks up by
        // `name.titleize` unless `name == "Confirm SMS Communication Channel"`.
        let mut resolved_ids = Vec::with_capacity(notifs.len());
        for n in &notifs {
            let Some(name) = n.name.as_deref() else {
                return not_found(req);
            };
            let lookup = if name == "Confirm SMS Communication Channel" {
                name.to_string()
            } else {
                active_support_titleize(name)
            };
            let Some(found) = shared
                .notifs
                .iter()
                .find(|cand| cand.name.as_deref() == Some(lookup.as_str()))
            else {
                return not_found(req);
            };
            resolved_ids.push(found.id);
        }
        policy_plan = Some((cc_id, resolved_ids, freq.to_string()));
    }

    let mut changed = false;
    if let Some(v) = send_scores {
        let root_id = root_of.unwrap_or(account_id);
        let (settings, _) = db::account_settings_and_locale(pool, root_id)
            .await
            .map_err(db_err)?
            .ok_or(db_err(()))?;
        let parsed = match settings.as_deref().filter(|s| !s.trim().is_empty()) {
            None => YVal::Nil,
            Some(s) => crate::api::raised::yaml(s)?,
        };
        // `context.root_account.settings[:allow_sending_scores_in_emails] != false`
        let allowed = !matches!(parsed.get("allow_sending_scores_in_emails"), Some(YVal::Bool(false)));
        if allowed {
            changed |= prefs.set("send_scores_in_emails", YVal::Bool(v));
        }
    }
    if privacy == Some(true) {
        let now = req.call.ctx.clock.now();
        changed |= prefs.set(
            "read_notification_privacy_info",
            YVal::Str(now.format("%Y-%m-%d %H:%M:%S UTC").to_string()),
        );
    }
    if let Some(v) = observed {
        changed |= prefs.set("send_observed_names_in_notifications", YVal::Bool(v));
    }
    // the answer's preference fields, read before anything is written
    let mut np = Map::new();
    pref_fields(req, req.user_id, &prefs, &mut np).await?;
    let privacy_date = match prefs.get("read_notification_privacy_info") {
        None | Some(YVal::Nil) => Value::Null,
        Some(v) => json!(yaml_to_s(v)),
    };
    let push = push_enabled(req).await?;
    let all_channels: Vec<_> = db::channels(pool, req.user_id)
        .await
        .map_err(db_err)?
        .into_iter()
        .filter(|cc| match channel_id {
            Some(id) => cc.id == id,
            None => push || cc.path_type != "push",
        })
        .collect();
    let now = req.call.ctx.clock.now_naive();
    if changed {
        let dumped = yaml::encode(&YVal::Hash(prefs.0.clone()));
        db::update_user_preferences(pool, req.user_id, &dumped, now)
            .await
            .map_err(db_err)?;
    }

    // `NotificationPolicy.find_or_update_for_category`
    if let Some((cc_id, notif_ids, freq)) = &policy_plan {
        for &nid in notif_ids {
            match db::policy_for(pool, *cc_id, nid).await.map_err(db_err)? {
                Some(p) if p.frequency.as_deref() == Some(freq.as_str()) => {}
                Some(p) => db::update_policy_frequency(pool, p.id, freq, now)
                    .await
                    .map_err(db_err)?,
                None => {
                    db::create_policy(pool, *cc_id, nid, freq, now)
                        .await
                        .map_err(db_err)?;
                }
            }
        }
    }

    // Check dangling `notification_id` after mutation writes (which Rails commits)
    // and before lazy `find_all_for` inserts (which Rails rolls back on 404).
    for cc in &all_channels {
        let existing = db::policies(pool, cc.id).await.map_err(db_err)?;
        if existing
            .iter()
            .any(|p| p.notification_id.is_some_and(|nid| !shared.by_id.contains_key(&nid)))
        {
            return Ok(req.call.error(ApiError::NotFound));
        }
    }

    np.insert("readPrivacyNoticeDate".into(), privacy_date);
    let mut errors: Vec<Value> = Vec::new();
    let mut channels = Vec::new();
    let mut chan_idx = 0usize;
    for cc in all_channels {
        let mut c = Map::new();
        c.insert("_id".into(), json!(cc.id.to_string()));
        c.insert("path".into(), json!(cc.path));
        c.insert("pathType".into(), json!(cc.path_type));
        let policies = find_all_for(req, &shared, cc.id).await?;
        if policies
            .iter()
            .any(|p| p.notification_id.is_some_and(|nid| !shared.by_id.contains_key(&nid)))
        {
            return Ok(req.call.error(ApiError::NotFound));
        }
        let mut list = Vec::with_capacity(policies.len());
        for (pidx, p) in policies.iter().enumerate() {
            let prefix = [
                json!("updateNotificationPreferences"),
                json!("user"),
                json!("notificationPreferences"),
                json!("channels"),
                json!(chan_idx),
                json!("notificationPolicies"),
                json!(pidx),
            ];
            list.push(policy_json(req, &locale, p, &shared.by_id, false, &prefix, &mut errors));
        }
        c.insert("notificationPolicies".into(), Value::Array(list));
        c.insert("__typename".into(), json!("CommunicationChannel"));
        channels.push(Value::Object(c));
        chan_idx += 1;
    }
    np.insert("channels".into(), Value::Array(channels));
    np.insert("__typename".into(), json!("NotificationPreferences"));

    let mut user = Map::new();
    user.insert("_id".into(), json!(req.user_id.to_string()));
    user.insert("notificationPreferences".into(), Value::Object(np));
    user.insert("__typename".into(), json!("User"));
    let mut payload = Map::new();
    payload.insert("user".into(), Value::Object(user));
    payload.insert("errors".into(), Value::Null);
    payload.insert("__typename".into(), json!("UpdateNotificationPreferencesPayload"));
    let mut data = Map::new();
    data.insert("updateNotificationPreferences".into(), Value::Object(payload));
    let body = if errors.is_empty() {
        data_response(data)
    } else {
        json!({ "errors": errors, "data": data })
    };
    Ok(req.call.json(body))
}

/// `Notification::COURSE_TYPES`: what `notificationPolicies(contextType: Course)` keeps.
const COURSE_TYPES: &[&str] = &[
    "Due Date", "Grading Policies", "Course Content", "Files", "Announcement",
    "Announcement Created By You", "Grading", "Invitation", "All Submissions", "Late Grading",
    "Submission Comment", "Blueprint", "Discussion", "DiscussionEntry", "DiscussionMention",
    "ReportedReply", "Student Appointment Signups", "Appointment Signups", "Appointment Cancelations",
    "Appointment Availability", "Calendar", "Recording Ready",
];

/// `User#send_scores_in_emails?(course)`.
async fn send_scores_for_course(req: &GqlRequest, user_id: i64, prefs: &Prefs, course_id: i64, root_id: i64) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let (settings, _) = db::account_settings_and_locale(pool, root_id).await.map_err(db_err)?.ok_or(Fallback::NOT_FOUND)?;
    let parsed = match settings.as_deref().filter(|s| !s.trim().is_empty()) {
        None => YVal::Nil,
        Some(s) => crate::api::raised::yaml(s)?,
    };
    if matches!(parsed.get("allow_sending_scores_in_emails"), Some(YVal::Bool(false))) {
        return Ok(false);
    }
    // `get_preference(:send_scores_in_emails_override, "course_#{course.global_id}")`
    let key = format!("course_{}", crate::routes::speedgrader::common::global_id(pool, course_id).await?);
    // `serialize :sub_key, coder: JSON`
    let sub_key = json!(key).to_string();
    let pref = match prefs.get("send_scores_in_emails_override") {
        Some(YVal::Symbol(s)) if s == "external" => {
            match canvas_db::graphql_w30::preference_value(pool, user_id, "send_scores_in_emails_override", &sub_key)
                .await.map_err(db_err)?
            {
                Some(raw) => crate::api::raised::yaml(&raw)?,
                None => YVal::Nil,
            }
        }
        Some(YVal::Hash(h)) => h.iter().find(|(k, _)| matches!(k, YVal::Str(x) if *x == key)).map_or(YVal::Nil, |(_, v)| v.clone()),
        _ => YVal::Nil,
    };
    let pref = if matches!(pref, YVal::Nil) { prefs.get("send_scores_in_emails").cloned().unwrap_or(YVal::Nil) } else { pref };
    Ok(!matches!(pref, YVal::Nil | YVal::Bool(false)))
}

/// `Course.find(prepared courseId)`: the course id and its root account.
async fn find_course(req: &GqlRequest, raw: &str) -> Result<Option<(i64, i64)>, Fallback> {
    let Prepared::Id(text) = prepare_relay_or_legacy_id(raw, "Course") else { return Ok(None) };
    let Some(id) = crate::api::find::where_id(&text) else { return Ok(None) };
    let pool = req.call.ctx.app.db.default_pool();
    Ok(canvas_db::graphql_w30::course_name_root(pool, id).await.map_err(db_err)?.map(|(_, root)| (id, root)))
}

/// One channel's `notificationPolicyOverrides(contextType: Course, courseId:)`.
#[allow(clippy::too_many_arguments)]
async fn course_overrides_json(
    req: &GqlRequest,
    locale: &str,
    shared: &Shared,
    cc_id: i64,
    course: Option<(i64, i64)>,
    description: bool,
    prefix: &[Value],
    errors: &mut Vec<Value>,
) -> Result<Value, Fallback> {
    let Some((course_id, _)) = course else { return Ok(Value::Null) };
    let pool = req.call.ctx.app.db.default_pool();
    let rows = canvas_db::graphql_w30::course_overrides(pool, cc_id, course_id).await.map_err(db_err)?;
    let mut out = Vec::with_capacity(rows.len());
    for (i, p) in rows.iter().enumerate() {
        let mut path = prefix.to_vec();
        path.push(json!(i));
        out.push(policy_json(req, locale, p, &shared.by_id, description, &path, errors));
    }
    Ok(Value::Array(out))
}

/// `GetNotificationPreferences` (course notification settings page).
pub(super) async fn get_course(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let Some(raw_uid) = var_id(&req.variables, "userId") else {
        return required_variable(req, "userId");
    };
    let Some(raw_cid) = var_id(&req.variables, "courseId") else {
        return required_variable(req, "courseId");
    };
    let mut data = Map::new();
    // `courseLegacyNode: legacyNode(_id: $courseId, type: Course) { ... on Course { name } }`
    let course_node = match super::helpers::loader_id(req, &raw_cid, "Course").await? {
        Some(id) => match canvas_db::graphql_w30::course_name_root(pool, id).await.map_err(db_err)? {
            Some((name, _)) if super::ops_reads::course_rights_pair(req, id, "read", "read").await?.0 => {
                json!({"name": name, "__typename": "Course"})
            }
            _ => Value::Null,
        },
        None => Value::Null,
    };
    data.insert("courseLegacyNode".into(), course_node);

    let user_id = match super::helpers::loader_id(req, &raw_uid, "User").await? {
        Some(id) if db::user_facts(pool, id).await.map_err(db_err)?.is_some() && user_node_visible(req, id).await? => id,
        _ => {
            data.insert("userLegacyNode".into(), Value::Null);
            return Ok(req.call.json(data_response(data)));
        }
    };
    let course = find_course(req, &raw_cid).await?;
    let mut errors: Vec<Value> = Vec::new();
    // `notificationPreferencesEnabled(contextType: Course, courseId:)`: null
    // (not found) on a non-null field nulls the user.
    let Some((course_id, root_id)) = course else {
        let doc = req.incoming_query.as_deref().unwrap_or(&req.raw_query);
        let (line, column) = field_path_pos(doc, &["userLegacyNode", "notificationPreferencesEnabled"]).unwrap_or((10, 9));
        errors.push(json!({
            "message": "Cannot return null for non-nullable field User.notificationPreferencesEnabled",
            "locations": [{"line": line, "column": column}],
            "path": ["userLegacyNode", "notificationPreferencesEnabled"],
        }));
        data.insert("userLegacyNode".into(), Value::Null);
        return Ok(req.call.json(json!({"errors": errors, "data": data})));
    };
    let enabled = canvas_db::graphql_w30::course_notifications_enabled(pool, user_id, course_id).await.map_err(db_err)?;
    let mut user = Map::new();
    user.insert("_id".into(), json!(user_id.to_string()));
    user.insert("notificationPreferencesEnabled".into(), json!(enabled));
    if !can_read_user_notif_prefs(req, user_id).await? {
        user.insert("notificationPreferences".into(), Value::Null);
        user.insert("__typename".into(), json!("User"));
        data.insert("userLegacyNode".into(), Value::Object(user));
        return Ok(req.call.json(data_response(data)));
    }
    let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
    let (prefs, shared) = load_for_user(req, user_id).await?;
    let mut np = Map::new();
    np.insert("sendScoresInEmails".into(), json!(send_scores_for_course(req, user_id, &prefs, course_id, root_id).await?));
    let push = push_enabled(req).await?;
    let all_channels: Vec<_> = db::channels(pool, user_id)
        .await
        .map_err(db_err)?
        .into_iter()
        .filter(|cc| push || cc.path_type != "push")
        .collect();
    // a dangling `notification_id` raises `RecordNotFound` before any lazy insert commits
    for cc in &all_channels {
        let mut rows = db::policies(pool, cc.id).await.map_err(db_err)?;
        rows.extend(canvas_db::graphql_w30::course_overrides(pool, cc.id, course_id).await.map_err(db_err)?);
        if rows.iter().any(|p| p.notification_id.is_some_and(|nid| !shared.by_id.contains_key(&nid))) {
            return Ok(req.call.error(ApiError::NotFound));
        }
    }
    let mut channels = Vec::new();
    for (ci, cc) in all_channels.into_iter().enumerate() {
        let mut c = Map::new();
        c.insert("_id".into(), json!(cc.id.to_string()));
        c.insert("path".into(), json!(cc.path));
        c.insert("pathType".into(), json!(cc.path_type));
        let policies = find_all_for(req, &shared, cc.id).await?;
        let mut list = Vec::new();
        for p in &policies {
            let category = p.notification_id.and_then(|id| shared.by_id.get(&id)).and_then(|n| n.category.as_deref());
            if !category.is_some_and(|c| COURSE_TYPES.contains(&c)) {
                continue;
            }
            let prefix = [json!("userLegacyNode"), json!("notificationPreferences"), json!("channels"), json!(ci),
                json!("notificationPolicies"), json!(list.len())];
            list.push(policy_json(req, &locale, p, &shared.by_id, true, &prefix, &mut errors));
        }
        c.insert("notificationPolicies".into(), Value::Array(list));
        let prefix = [json!("userLegacyNode"), json!("notificationPreferences"), json!("channels"), json!(ci),
            json!("notificationPolicyOverrides")];
        let overrides = course_overrides_json(req, &locale, &shared, cc.id, course, true, &prefix, &mut errors).await?;
        c.insert("notificationPolicyOverrides".into(), overrides);
        c.insert("__typename".into(), json!("CommunicationChannel"));
        channels.push(Value::Object(c));
    }
    np.insert("channels".into(), Value::Array(channels));
    np.insert("__typename".into(), json!("NotificationPreferences"));
    user.insert("notificationPreferences".into(), Value::Object(np));
    user.insert("__typename".into(), json!("User"));
    data.insert("userLegacyNode".into(), Value::Object(user));
    let body = if errors.is_empty() { data_response(data) } else { json!({"errors": errors, "data": data}) };
    Ok(req.call.json(body))
}

/// `Mutations::UpdateNotificationPreferences` with `contextType: Course`
/// and `isPolicyOverride: true` (`UpdateCourseNotificationPreferences`).
pub(super) async fn update_course(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let vars = &req.variables;
    let locale = crate::api::locale::infer(&req.call.ctx, crate::api::locale::Context::None).await?;
    let enabled = vars.get("enabled").and_then(Value::as_bool);
    let send_scores = vars.get("sendScoresInEmails").and_then(Value::as_bool);
    let prepared = |k: &str, ty: &str| match var_id(vars, k) {
        None => Ok(None),
        Some(raw) => prepared_find_id(req, &raw, ty, "updateNotificationPreferences").map(Some),
    };
    let channel_id = match prepared("channelId", "CommunicationChannel") {
        Ok(id) => id,
        Err(out) => return out,
    };
    let category = match vars.get("category") {
        None | Some(Value::Null) => None,
        Some(Value::String(c)) if CONFIGURABLE.contains(&c.as_str()) => Some(c.replace('_', " ")),
        _ => return invalid(req),
    };
    let frequency = var_str(vars, "frequency").map(str::to_string);
    let course_id = match prepared("courseId", "Course") {
        Ok(id) => id,
        Err(out) => return out,
    };
    let Some(course_id) = course_id else {
        let msg = crate::i18n::t_inferred(&locale, "Course level notification preferences require a course_id to update", &[]);
        return validation_error(req, &msg);
    };
    let trio = [channel_id.is_some(), category.is_some(), frequency.is_some()];
    if trio.iter().any(|b| *b) && !trio.iter().all(|b| *b) {
        let msg = crate::i18n::t_inferred(
            &locale,
            "Notification policies requires the communication channel id, the notification category, and the frequency to update",
            &[],
        );
        return validation_error(req, &msg);
    }
    // `get_context`: `Course.find`
    let Some((_, root_id)) = canvas_db::graphql_w30::course_name_root(pool, course_id).await.map_err(db_err)? else {
        return not_found(req);
    };
    let (mut prefs, shared) = load_for_user(req, req.user_id).await?;
    let now = req.call.ctx.clock.now_naive();
    if let Some(enable) = enabled {
        canvas_db::graphql_w30::enable_course_notifications(pool, req.user_id, course_id, enable, now)
            .await
            .map_err(db_err)?;
    }
    if let Some(v) = send_scores {
        let (settings, _) = db::account_settings_and_locale(pool, root_id)
            .await
            .map_err(Fallback::after_write)?
            .ok_or_else(|| Fallback::after_write("root account"))?;
        let parsed = match settings.as_deref().filter(|s| !s.trim().is_empty()) {
            None => YVal::Nil,
            Some(s) => crate::api::raised::yaml(s)?,
        };
        if !matches!(parsed.get("allow_sending_scores_in_emails"), Some(YVal::Bool(false))) {
            // `set_preference(:send_scores_in_emails_override, "course_#{global_id}", v)`
            // `serialize :sub_key, coder: JSON`
            let sub_key = json!(format!("course_{}", crate::routes::speedgrader::common::global_id(pool, course_id).await?)).to_string();
            canvas_db::dashboard_rows::upsert_pref_value(
                pool, req.user_id, "send_scores_in_emails_override", Some(&sub_key), &yaml::encode(&YVal::Bool(v)),
            )
            .await
            .map_err(Fallback::after_write)?;
            if prefs.set("send_scores_in_emails_override", YVal::Symbol("external".into())) {
                let dumped = yaml::encode(&YVal::Hash(prefs.0.clone()));
                db::update_user_preferences(pool, req.user_id, &dumped, now).await.map_err(Fallback::after_write)?;
            }
        }
    }
    if let (Some(cc_id), Some(cat), Some(freq)) = (channel_id, category.as_deref(), frequency.as_deref()) {
        if db::channel_owner(pool, cc_id).await.map_err(Fallback::after_write)? != Some(req.user_id) {
            return not_found(req);
        }
        // `Notification.all_cached.select { |n| n.category == category }`
        for n in shared.notifs.iter().filter(|n| n.category.as_deref() == Some(cat)) {
            canvas_db::graphql_w30::set_course_override(pool, cc_id, n.id, course_id, freq, now)
                .await
                .map_err(Fallback::after_write)?;
        }
    }

    // the payload: `user { ... }` read after the writes
    let course = Some((course_id, root_id));
    let enabled_now = canvas_db::graphql_w30::course_notifications_enabled(pool, req.user_id, course_id)
        .await
        .map_err(Fallback::after_write)?;
    let mut np = Map::new();
    np.insert("sendScoresInEmails".into(), json!(send_scores_for_course(req, req.user_id, &prefs, course_id, root_id).await?));
    // `channels(channelId:)`: `cc.id == channel_id.to_i`, push kept
    let channel_filter = var_id(vars, "channelId").map(|raw| crate::api::paginate::ruby_to_i(&raw));
    let push = push_enabled(req).await?;
    let all_channels: Vec<_> = db::channels(pool, req.user_id)
        .await
        .map_err(Fallback::after_write)?
        .into_iter()
        .filter(|cc| match channel_filter {
            Some(id) => cc.id == id,
            None => push || cc.path_type != "push",
        })
        .collect();
    let mut errors: Vec<Value> = Vec::new();
    let mut channels = Vec::new();
    for (ci, cc) in all_channels.into_iter().enumerate() {
        let mut c = Map::new();
        c.insert("_id".into(), json!(cc.id.to_string()));
        c.insert("path".into(), json!(cc.path));
        c.insert("pathType".into(), json!(cc.path_type));
        let prefix = [json!("updateNotificationPreferences"), json!("user"), json!("notificationPreferences"),
            json!("channels"), json!(ci), json!("notificationPolicyOverrides")];
        let overrides = course_overrides_json(req, &locale, &shared, cc.id, course, false, &prefix, &mut errors).await?;
        c.insert("notificationPolicyOverrides".into(), overrides);
        c.insert("__typename".into(), json!("CommunicationChannel"));
        channels.push(Value::Object(c));
    }
    np.insert("channels".into(), Value::Array(channels));
    np.insert("__typename".into(), json!("NotificationPreferences"));
    let user = json!({
        "_id": req.user_id.to_string(),
        "notificationPreferencesEnabled": enabled_now,
        "notificationPreferences": np,
        "__typename": "User",
    });
    let payload = json!({"user": user, "errors": null, "__typename": "UpdateNotificationPreferencesPayload"});
    let mut data = Map::new();
    data.insert("updateNotificationPreferences".into(), payload);
    let body = if errors.is_empty() { data_response(data) } else { json!({"errors": errors, "data": data}) };
    Ok(req.call.json(body))
}

/// `validation_error(message)`: the payload's `errors`, no user.
fn validation_error(req: &GqlRequest, message: &str) -> Outcome {
    let err = json!({"message": message, "__typename": "ValidationError"});
    let mut payload = Map::new();
    payload.insert("user".into(), Value::Null);
    payload.insert("errors".into(), json!([err]));
    payload.insert("__typename".into(), json!("UpdateNotificationPreferencesPayload"));
    let mut data = Map::new();
    data.insert("updateNotificationPreferences".into(), Value::Object(payload));
    Ok(req.call.json(data_response(data)))
}

/// `raise GraphQL::ExecutionError, "not found"`.
fn not_found(req: &GqlRequest) -> Outcome {
    root_field_error(req, "updateNotificationPreferences", "not found")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titleize_matches_active_support() {
        assert_eq!(active_support_titleize("Submission Comment1"), "Submission Comment1");
        assert_eq!(active_support_titleize("Grading Stuff"), "Grading Stuff");
        assert_eq!(active_support_titleize("GradingStuff1"), "Grading Stuff1");
        assert_eq!(active_support_titleize("DiscussionEntry"), "Discussion Entry");
        assert_eq!(active_support_titleize("Confirm SMS Communication Channel"), "Confirm Sms Communication Channel");
    }
}
