//! Wave 16: `GetAccountNotificationPreferences` and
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
use serde_json::{Map, Value, json};

use super::doc::doc_hash;
use super::helpers::{data_response, parse_relay_or_legacy_id, prepared_find_id, root_field_error, var_id, var_str};
use super::variables::required_variable;
use super::{GqlRequest, Outcome};
use crate::api::Fallback;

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

pub async fn dispatch(req: &GqlRequest) -> Option<Outcome> {
    let h = hashes();
    match req.op_name.as_str() {
        "GetAccountNotificationPreferences" if req.doc_hash == h.get => Some(get(req).await),
        "UpdateAccountNotificationPreferences" if req.doc_hash == h.update => Some(update(req).await),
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

/// `Notification#category_display_name` and `#category_description` in
/// English, captured from Rails (`rust/scripts/graphql/w16/notif_categories.rb`).
/// `None` is the `else` branch, `For %{category} notifications` for both.
fn category_text(category: &str) -> Option<(&'static str, &'static str)> {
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

/// `name.titleize == name`: every word is one capital then lowercase
/// letters or digits. Other names go to Rails.
fn titleize_keeps(name: &str) -> bool {
    !name.is_empty()
        && name.split(' ').all(|w| {
            let mut cs = w.chars();
            cs.next().is_some_and(|c| c.is_ascii_uppercase())
                && cs.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

/// The user's `preferences` hash, symbol keys only.
struct Prefs(Vec<(YVal, YVal)>);

impl Prefs {
    fn parse(raw: Option<&str>) -> Result<Self, Fallback> {
        let entries = match raw.filter(|s| !s.trim().is_empty()) {
            None => vec![],
            Some(s) => match crate::api::raised::yaml(s)? {
                YVal::Nil => vec![],
                YVal::Hash(e) => e,
                _ => return Err(Fallback("graphql: notification prefs yaml shape")),
            },
        };
        Ok(Prefs(entries))
    }

    fn get(&self, key: &str) -> Result<Option<&YVal>, Fallback> {
        let mut found = None;
        for (k, v) in &self.0 {
            match k {
                YVal::Symbol(s) if s == key => found = Some(v),
                YVal::Str(s) if s == key => return Err(Fallback("graphql: notification prefs string key")),
                _ => {}
            }
        }
        Ok(found)
    }

    fn is_true(&self, key: &str) -> Result<bool, Fallback> {
        Ok(matches!(self.get(key)?, Some(YVal::Bool(true))))
    }

    /// Sets the key; true when the hash changed.
    fn set(&mut self, key: &str, val: YVal) -> bool {
        if let Some((_, v)) = self.0.iter_mut().find(|(k, _)| matches!(k, YVal::Symbol(s) if s == key)) {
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

fn notification_json(n: Option<&db::Notif>, description: bool) -> Result<Value, Fallback> {
    let Some(n) = n else { return Ok(Value::Null) };
    let (Some(name), Some(category)) = (n.name.as_deref(), n.category.as_deref()) else {
        return Err(Fallback("graphql: notification without a name or category"));
    };
    let (display, desc) = match category_text(category) {
        Some((d, s)) => (d.to_string(), s.to_string()),
        None => {
            let t = format!("For {category} notifications");
            (t.clone(), t)
        }
    };
    let mut m = Map::new();
    m.insert("_id".into(), json!(n.id.to_string()));
    m.insert("category".into(), json!(category));
    if description {
        m.insert("categoryDescription".into(), json!(desc));
    }
    m.insert("categoryDisplayName".into(), json!(display));
    m.insert("name".into(), json!(name));
    m.insert("__typename".into(), json!("Notification"));
    Ok(Value::Object(m))
}

fn policy_json(p: &db::Policy, notifs: &HashMap<i64, db::Notif>, description: bool) -> Result<Value, Fallback> {
    let mut m = Map::new();
    m.insert("communicationChannelId".into(), json!(p.communication_channel_id.to_string()));
    m.insert("frequency".into(), p.frequency.clone().map_or(Value::Null, Value::String));
    let n = p.notification_id.and_then(|id| notifs.get(&id));
    m.insert("notification".into(), notification_json(n, description)?);
    m.insert("__typename".into(), json!("NotificationPolicy"));
    Ok(Value::Object(m))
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

/// The checks `legacyNode(User)` and `notification_preferences` make, plus
/// the facts both operations read. Only the current user's own preferences
/// are served; English only.
async fn load(req: &GqlRequest) -> Result<(Prefs, Shared), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let user = db::user_facts(pool, req.user_id).await.map_err(db_err)?.ok_or(Fallback("graphql: notification preferences user"))?;
    let root = req.call.ctx.domain_root_account.id;
    let (_, root_locale) = db::account_settings_and_locale(pool, root)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: notification preferences root account"))?;
    if user.locale.is_some() || root_locale.is_some() {
        return Err(Fallback("graphql: notification preferences locale"));
    }
    if db::has_dangling_notification(pool, req.user_id).await.map_err(db_err)? {
        return Err(Fallback("graphql: notification policy for a missing notification"));
    }
    let prefs = Prefs::parse(user.preferences.as_deref())?;
    let disabled_defaults = !matches!(prefs.get("default_notifications_disabled")?, None | Some(YVal::Nil) | Some(YVal::Bool(false)));
    let notifs = db::notifications(pool).await.map_err(db_err)?;
    let by_id = notifs.iter().map(|n| (n.id, n.clone())).collect();
    Ok((prefs, Shared { notifs, by_id, disabled_defaults }))
}

/// `context[:domain_root_account].enable_push_notifications?` (default true).
async fn push_enabled(req: &GqlRequest) -> Result<bool, Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    let (settings, _) = db::account_settings_and_locale(pool, req.call.ctx.domain_root_account.id)
        .await
        .map_err(db_err)?
        .ok_or(Fallback("graphql: notification preferences root account"))?;
    let parsed = match settings.as_deref().filter(|s| !s.trim().is_empty()) {
        None => YVal::Nil,
        Some(s) => crate::api::raised::yaml(s)?,
    };
    match parsed.get("enable_push_notifications") {
        None | Some(YVal::Nil) | Some(YVal::Bool(true)) => Ok(true),
        Some(YVal::Bool(false)) => Ok(false),
        _ => Err(Fallback("graphql: enable_push_notifications value")),
    }
}

/// `sendScoresInEmails` (no course) and `sendObservedNamesInNotifications`.
async fn pref_fields(req: &GqlRequest, prefs: &Prefs, m: &mut Map<String, Value>) -> Result<(), Fallback> {
    let pool = req.call.ctx.app.db.default_pool();
    m.insert("sendScoresInEmails".into(), json!(prefs.is_true("send_scores_in_emails")?));
    let observer = db::is_observer(pool, req.user_id).await.map_err(db_err)?;
    let names = if observer { json!(prefs.is_true("send_observed_names_in_notifications")?) } else { Value::Null };
    m.insert("sendObservedNamesInNotifications".into(), names);
    Ok(())
}

fn user_id_var(req: &GqlRequest, key: &str, ty: &str) -> Result<Option<i64>, Fallback> {
    match var_id(&req.variables, key) {
        None => Ok(None),
        Some(raw) => parse_relay_or_legacy_id(&raw, ty).map(Some).map_err(|_| Fallback("graphql: notification preferences id")),
    }
}

/// `GetAccountNotificationPreferences`.
async fn get(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let (Some(user_id), Some(account_id)) = (user_id_var(req, "userId", "User")?, user_id_var(req, "accountId", "Account")?) else {
        let missing = if var_id(&req.variables, "userId").is_none() { "userId" } else { "accountId" };
        return required_variable(req, missing);
    };
    if user_id != req.user_id {
        return Err(Fallback("graphql: notification preferences other user"));
    }
    let (prefs, shared) = load(req).await?;
    let account_exists = db::account_root(pool, account_id).await.map_err(db_err)?.is_some();

    let mut np = Map::new();
    pref_fields(req, &prefs, &mut np).await?;
    let push = push_enabled(req).await?;
    let mut channels = Vec::new();
    for cc in db::channels(pool, user_id).await.map_err(db_err)? {
        if !push && cc.path_type == "push" {
            continue;
        }
        let mut c = Map::new();
        c.insert("_id".into(), json!(cc.id.to_string()));
        c.insert("path".into(), json!(cc.path));
        c.insert("pathType".into(), json!(cc.path_type));
        let policies = find_all_for(req, &shared, cc.id).await?;
        let list = policies.iter().map(|p| policy_json(p, &shared.by_id, true)).collect::<Result<Vec<_>, _>>()?;
        c.insert("notificationPolicies".into(), Value::Array(list));
        let overrides = if account_exists {
            let rows = db::account_overrides(pool, cc.id, account_id).await.map_err(db_err)?;
            Value::Array(rows.iter().map(|p| policy_json(p, &shared.by_id, true)).collect::<Result<Vec<_>, _>>()?)
        } else {
            Value::Null
        };
        c.insert("notificationPolicyOverrides".into(), overrides);
        c.insert("__typename".into(), json!("CommunicationChannel"));
        channels.push(Value::Object(c));
    }
    np.insert("channels".into(), Value::Array(channels));
    np.insert("__typename".into(), json!("NotificationPreferences"));

    let mut user = Map::new();
    user.insert("_id".into(), json!(user_id.to_string()));
    user.insert("notificationPreferences".into(), Value::Object(np));
    user.insert("__typename".into(), json!("User"));
    let mut data = Map::new();
    data.insert("legacyNode".into(), Value::Object(user));
    Ok(req.call.json(data_response(data)))
}

/// `Mutations::UpdateNotificationPreferences` with `contextType: Account`.
async fn update(req: &GqlRequest) -> Outcome {
    let pool = req.call.ctx.app.db.default_pool();
    let vars = &req.variables;
    for k in vars.keys() {
        if !matches!(
            k.as_str(),
            "accountId" | "channelId" | "category" | "frequency" | "sendScoresInEmails"
                | "sendObservedNamesInNotifications" | "hasReadPrivacyNotice"
        ) {
            return Err(Fallback("graphql: notification preferences variable"));
        }
    }
    // `Boolean`s, already coerced
    let bool_var = |k: &str| -> Result<Option<bool>, Fallback> { Ok(vars.get(k).and_then(Value::as_bool)) };
    let send_scores = bool_var("sendScoresInEmails")?;
    let observed = bool_var("sendObservedNamesInNotifications")?;
    let privacy = bool_var("hasReadPrivacyNotice")?;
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
        _ => return Err(Fallback("graphql: notification preferences category")),
    };
    // a `NotificationFrequencyType`, already coerced
    let frequency = var_str(vars, "frequency").map(str::to_string);
    // `validate_input`: an account id, and all or none of the policy trio
    let account_id = match prepared("accountId", "Account") {
        Ok(id) => id,
        Err(out) => return out,
    };
    let Some(account_id) = account_id else {
        return validation_error(req, "Account level notification preferences require an account_id to update");
    };
    let trio = [channel_id.is_some(), category.is_some(), frequency.is_some()];
    if trio.iter().any(|b| *b) && !trio.iter().all(|b| *b) {
        return validation_error(
            req,
            "Notification policies requires the communication channel id, the notification category, and the frequency to update",
        );
    }
    // `get_context`: `Account.find`
    let Some(root_of) = db::account_root(pool, account_id).await.map_err(db_err)? else {
        return not_found(req);
    };
    let (mut prefs, shared) = load(req).await?;

    // Check the channel and category before any write. A channel that isn't
    // the user's, or a category with no notifications, raises "not found"
    // after the preference writes, but `PostgresTimeoutFieldExtension` runs
    // every mutation in a transaction, so those writes roll back.
    let mut policy_plan = None;
    if let (Some(cc_id), Some(cat), Some(freq)) = (channel_id, category.as_deref(), frequency.as_deref()) {
        let notifs = db::notifications_in_category(pool, cat).await.map_err(db_err)?;
        if db::channel_owner(pool, cc_id).await.map_err(db_err)? != Some(req.user_id) || notifs.is_empty() {
            return not_found(req);
        } else {
            // `find_or_update_for(cc, notif.name)` looks the notification up
            // by `name.titleize`
            for n in &notifs {
                if !n.name.as_deref().is_some_and(titleize_keeps) {
                    return Err(Fallback("graphql: notification preferences titleized name"));
                }
            }
            policy_plan = Some((cc_id, notifs, freq.to_string()));
        }
    }

    let mut changed = false;
    if let Some(v) = send_scores {
        let root_id = root_of.unwrap_or(account_id);
        let (settings, _) = db::account_settings_and_locale(pool, root_id).await.map_err(db_err)?.ok_or(db_err(()))?;
        let parsed = match settings.as_deref().filter(|s| !s.trim().is_empty()) {
            None => YVal::Nil,
            Some(s) => crate::api::raised::yaml(s)?,
        };
        let allowed = match parsed.get("allow_sending_scores_in_emails") {
            Some(YVal::Bool(false)) => false,
            None | Some(YVal::Nil) | Some(YVal::Bool(true)) => true,
            _ => return Err(Fallback("graphql: allow_sending_scores_in_emails value")),
        };
        if allowed {
            changed |= prefs.set("send_scores_in_emails", YVal::Bool(v));
        }
    }
    if privacy == Some(true) {
        let now = req.call.ctx.clock.now();
        changed |= prefs.set("read_notification_privacy_info", YVal::Str(now.format("%Y-%m-%d %H:%M:%S UTC").to_string()));
    }
    if let Some(v) = observed {
        changed |= prefs.set("send_observed_names_in_notifications", YVal::Bool(v));
    }
    // the answer's preference fields, read before anything is written
    let mut np = Map::new();
    pref_fields(req, &prefs, &mut np).await?;
    let privacy_date = match prefs.get("read_notification_privacy_info")? {
        None | Some(YVal::Nil) => Value::Null,
        Some(YVal::Str(s)) => json!(s),
        _ => return Err(Fallback("graphql: read_notification_privacy_info value")),
    };
    let now = req.call.ctx.clock.now_naive();
    if changed {
        let dumped = yaml::encode(&YVal::Hash(prefs.0.clone()));
        db::update_user_preferences(pool, req.user_id, &dumped, now).await.map_err(db_err)?;
    }

    // `NotificationPolicy.find_or_update_for_category`
    if let Some((cc_id, notifs, freq)) = &policy_plan {
        for n in notifs {
            match db::policy_for(pool, *cc_id, n.id).await.map_err(db_err)? {
                Some(p) if p.frequency.as_deref() == Some(freq.as_str()) => {}
                Some(p) => db::update_policy_frequency(pool, p.id, freq, now).await.map_err(db_err)?,
                None => {
                    db::create_policy(pool, *cc_id, n.id, freq, now).await.map_err(db_err)?;
                }
            }
        }
    }

    np.insert("readPrivacyNoticeDate".into(), privacy_date);
    let push = push_enabled(req)
        .await
        .map_err(crate::api::Fallback::after_write)?;
    let mut channels = Vec::new();
    for cc in db::channels(pool, req.user_id).await.map_err(db_err)? {
        match channel_id {
            Some(id) if cc.id != id => continue,
            None if !push && cc.path_type == "push" => continue,
            _ => {}
        }
        let mut c = Map::new();
        c.insert("_id".into(), json!(cc.id.to_string()));
        c.insert("path".into(), json!(cc.path));
        c.insert("pathType".into(), json!(cc.path_type));
        let policies = find_all_for(req, &shared, cc.id).await?;
        let list = policies.iter().map(|p| policy_json(p, &shared.by_id, false).map_err(Fallback::after_write)).collect::<Result<Vec<_>, _>>()?;
        c.insert("notificationPolicies".into(), Value::Array(list));
        c.insert("__typename".into(), json!("CommunicationChannel"));
        channels.push(Value::Object(c));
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
    Ok(req.call.json(data_response(data)))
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
    fn titleize_identity() {
        assert!(titleize_keeps("Submission Comment1"));
        assert!(titleize_keeps("Grading Stuff"));
        assert!(!titleize_keeps("GradingStuff1"));
        assert!(!titleize_keeps("DiscussionEntry"));
        assert!(!titleize_keeps("Confirm SMS Communication Channel"));
    }
}
